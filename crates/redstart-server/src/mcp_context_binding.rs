//! Per-agent ACP RPC binding for MCP correlation tokens (`/mcp/ctx/<token>`),
//! supporting durable-run RPC prefix overrides and staged `session/load` / `session/new` /
//! `session/fork` token commits ordered by authoritative [`crate::agent_session_world::AgentSessionWorld`]
//! stdin sequence numbers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::agent_frame_security::rpc_ids_equal;
use crate::agent_mcp_inject::{local_mcp_ctx_url, local_mcp_url};
use crate::mcp::McpContext;
use crate::mcp_context_tokens::{McpContextTokenStore, McpCorrelationContext};

const MAX_TRACKED_CLOSED_SESSIONS: usize = 256;

/// Returns the trimmed caller session ID bound via `/mcp/ctx/<token>`, if present.
#[must_use]
pub(crate) fn correlated_session_id<'a>(ctx: &'a McpContext<'_>) -> Option<&'a str> {
    ctx.correlation
        .as_ref()
        .map(|c| c.session_id.trim())
        .filter(|s| !s.is_empty())
}

/// Broadcasts a `redstart/phone_action` event stamped with the calling session's correlation
/// metadata (`sessionId`, and optionally `agentId`) when available.
pub(crate) fn send_correlated_phone_action(
    ctx: &McpContext<'_>,
    mut params: Value,
    include_agent_id: bool,
) -> usize {
    if let (Some(corr), Some(obj)) = (ctx.correlation.as_ref(), params.as_object_mut()) {
        let sid = corr.session_id.trim();
        if !sid.is_empty() {
            obj.insert("sessionId".to_owned(), Value::String(sid.to_owned()));
        }
        if include_agent_id {
            let aid = corr.agent_id.trim();
            if !aid.is_empty() {
                obj.insert("agentId".to_owned(), Value::String(aid.to_owned()));
            }
        }
    }
    let frame = json!({ "jsonrpc": "2.0", "method": "redstart/phone_action", "params": params })
        .to_string();
    ctx.phone_action_tx.send(frame).unwrap_or(0)
}

/// Staged correlation token produced during Phase 2 inbound rewriting for `session/load`,
/// `session/new`, or `session/fork`, awaiting authoritative `AgentSessionWorld` commit order.
#[derive(Debug, Clone)]
pub(crate) struct StagedCtxToken {
    pub(crate) token: String,
    pub(crate) session_id: String,
    pub(crate) evict_older_interactive: bool,
}

/// Per-agent MCP correlation token binding state for durable-run prefix overrides and
/// interactive `session/new` / `session/load` / `session/fork` token issuance.
#[derive(Clone, Default)]
pub(crate) struct SessionCtxTokenBinding {
    inner: Arc<Mutex<SessionCtxTokenInner>>,
}

#[derive(Default)]
struct SessionCtxTokenInner {
    agent_id: Option<String>,
    store: Option<McpContextTokenStore>,
    rpc_prefix_tokens: Vec<(String, String, Arc<AtomicBool>)>,
    pending_new_tokens: Vec<(Value, String)>,
    closed_world_seq: HashMap<String, u64>,
}

/// RAII guard unregistering a durable-run RPC prefix -> MCP correlation token override on drop.
pub(crate) struct RpcPrefixCtxTokenGuard {
    inner: Arc<Mutex<SessionCtxTokenInner>>,
    prefix: String,
    token: String,
    used: Arc<AtomicBool>,
}

impl RpcPrefixCtxTokenGuard {
    #[must_use]
    pub(crate) fn was_used(&self) -> bool {
        self.used.load(Ordering::Acquire)
    }
}

impl Drop for RpcPrefixCtxTokenGuard {
    fn drop(&mut self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pos) = guard
            .rpc_prefix_tokens
            .iter()
            .rposition(|(p, t, _)| p == &self.prefix && t == &self.token)
        {
            guard.rpc_prefix_tokens.remove(pos);
        }
        if !self.used.load(Ordering::Acquire)
            && let Some(ref store) = guard.store
        {
            store.clear_staged_if_uncommitted(&self.token);
        }
    }
}

impl SessionCtxTokenBinding {
    pub(crate) fn attach(&self, agent_id: String, store: McpContextTokenStore) {
        let mut guard = self.lock();
        guard.agent_id = Some(agent_id);
        guard.store = Some(store);
    }

    #[must_use]
    pub(crate) fn bind_rpc_prefix(&self, prefix: &str, token: &str) -> RpcPrefixCtxTokenGuard {
        let used = Arc::new(AtomicBool::new(false));
        let mut guard = self.lock();
        if let Some(ref store) = guard.store {
            store.mark_staged(token);
        }
        guard
            .rpc_prefix_tokens
            .push((prefix.to_owned(), token.to_owned(), Arc::clone(&used)));
        RpcPrefixCtxTokenGuard {
            inner: Arc::clone(&self.inner),
            prefix: prefix.to_owned(),
            token: token.to_owned(),
            used,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn resolve_mcp_url(
        &self,
        line: &str,
        default_cwd: Option<&str>,
        max_pending: usize,
    ) -> Option<String> {
        self.resolve_mcp_url_staged(line, default_cwd, max_pending)
            .0
    }

    #[must_use]
    pub(crate) fn resolve_mcp_url_staged(
        &self,
        line: &str,
        default_cwd: Option<&str>,
        max_pending: usize,
    ) -> (Option<String>, Option<StagedCtxToken>) {
        let mut guard = self.lock();
        let SessionCtxTokenInner {
            agent_id,
            store,
            rpc_prefix_tokens,
            pending_new_tokens,
            ..
        } = &mut *guard;
        resolve_session_mcp_url(
            line,
            default_cwd,
            agent_id.as_deref(),
            store.as_ref(),
            rpc_prefix_tokens,
            pending_new_tokens,
            max_pending,
        )
    }

    /// Commits a previously staged token with its authoritative `AgentSessionWorld` stdin
    /// sequence number, evicting older interactive tokens or self-revoking if a newer
    /// `session/close` or `session/load` already committed ahead of it.
    pub(crate) fn commit_staged(&self, staged: &StagedCtxToken, commit_seq: u64) {
        let guard = self.lock();
        let Some(ref store) = guard.store else {
            return;
        };
        let closed_seq = (!staged.session_id.is_empty())
            .then(|| guard.closed_world_seq.get(&staged.session_id).copied())
            .flatten();
        store.commit_staged(
            &staged.token,
            commit_seq,
            staged.evict_older_interactive,
            closed_seq,
            guard.agent_id.as_deref(),
        );
    }

    /// Aborts a staged token whose `session/load` was rejected before committing to stdin.
    pub(crate) fn abort_staged(&self, staged: &StagedCtxToken) {
        let guard = self.lock();
        let Some(ref store) = guard.store else {
            return;
        };
        if staged.evict_older_interactive {
            store.revoke_token(&staged.token);
        } else {
            store.clear_staged_if_uncommitted(&staged.token);
        }
    }

    pub(crate) fn complete_new_session(&self, resp_id: &Value, session_id: Option<&str>) {
        let mut guard = self.lock();
        let Some(pos) = guard
            .pending_new_tokens
            .iter()
            .position(|(p, _)| rpc_ids_equal(p, resp_id))
        else {
            return;
        };
        let (_, tok) = guard.pending_new_tokens.remove(pos);
        if let Some(ref store) = guard.store {
            match session_id {
                Some(sid) => store.update_session_id_by_token(&tok, sid),
                None => store.revoke_token(&tok),
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SessionCtxTokenInner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn current_seq(&self) -> u64 {
        let store = self.lock().store.clone();
        store.map_or(0, |s| s.current_seq())
    }

    pub(crate) fn revoke_for_session(&self, session_id: &str) {
        let store = self.lock().store.clone();
        if let Some(store) = store {
            store.revoke_for_session(session_id);
        }
    }

    /// Revokes non-staged tokens for `session_id` ordered at or before `close_world_seq`
    /// (falling back to `max_store_seq` for externally issued tokens without a `world_seq`),
    /// and records `close_world_seq` so delayed `commit_staged` calls for earlier loads self-revoke.
    pub(crate) fn revoke_for_session_at(
        &self,
        session_id: &str,
        close_world_seq: u64,
        max_store_seq: u64,
    ) {
        if session_id.is_empty() {
            return;
        }
        let mut guard = self.lock();
        if close_world_seq > 0 {
            record_closed_world_seq(&mut guard.closed_world_seq, session_id, close_world_seq);
        }
        let agent_id = guard.agent_id.clone();
        if let Some(ref store) = guard.store {
            store.revoke_for_session_at_world_seq(
                session_id,
                agent_id.as_deref(),
                close_world_seq,
                max_store_seq,
            );
        }
    }

    pub(crate) fn reset_pending(&self) {
        let mut guard = self.lock();
        let drained: Vec<String> = guard
            .pending_new_tokens
            .drain(..)
            .map(|(_, tok)| tok)
            .collect();
        if let Some(ref store) = guard.store {
            for tok in drained {
                store.revoke_token(&tok);
            }
        }
    }
}

fn record_closed_world_seq(map: &mut HashMap<String, u64>, session_id: &str, close_seq: u64) {
    if let Some(existing) = map.get_mut(session_id) {
        if close_seq > *existing {
            *existing = close_seq;
        }
        return;
    }
    if map.len() >= MAX_TRACKED_CLOSED_SESSIONS
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, seq)| **seq)
            .map(|(sid, _)| sid.clone())
    {
        map.remove(&oldest);
    }
    map.insert(session_id.to_owned(), close_seq);
}

#[must_use]
fn resolve_session_mcp_url(
    line: &str,
    default_cwd: Option<&str>,
    agent_id: Option<&str>,
    ctx_tokens: Option<&McpContextTokenStore>,
    rpc_prefix_tokens: &[(String, String, Arc<AtomicBool>)],
    pending_ctx_tokens: &mut Vec<(Value, String)>,
    max_pending: usize,
) -> (Option<String>, Option<StagedCtxToken>) {
    let Some(base_url) = local_mcp_url() else {
        return (None, None);
    };
    if !line.contains("\"session/new\"")
        && !line.contains("\"session/load\"")
        && !line.contains("\"session/fork\"")
    {
        return (Some(base_url), None);
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return (Some(base_url), None);
    };
    let Some(method) = val.get("method").and_then(Value::as_str) else {
        return (Some(base_url), None);
    };
    if !matches!(method, "session/new" | "session/load" | "session/fork") {
        return (Some(base_url), None);
    }
    let params = val.get("params").and_then(Value::as_object);
    let sid_opt = params
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(id_str) = val.get("id").and_then(Value::as_str)
        && let Some((_, tok, used)) = rpc_prefix_tokens
            .iter()
            .rev()
            .find(|(prefix, _, _)| id_str.starts_with(prefix.as_str()))
        && let Some(url) = local_mcp_ctx_url(tok)
    {
        used.store(true, Ordering::Release);
        if let Some(store) = ctx_tokens {
            store.mark_staged(tok);
        }
        let staged = StagedCtxToken {
            token: tok.clone(),
            session_id: sid_opt.unwrap_or("").to_owned(),
            evict_older_interactive: false,
        };
        return (Some(url), Some(staged));
    }
    let Some(store) = ctx_tokens else {
        return (Some(base_url), None);
    };
    let cwd = params
        .and_then(|p| p.get("cwd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(default_cwd)
        .unwrap_or("")
        .to_owned();
    let aid = agent_id.unwrap_or("").to_owned();
    if method == "session/load" {
        let Some(sid) = sid_opt else {
            return (None, None);
        };
        let tok = store.issue_staged(McpCorrelationContext {
            run_id: String::new(),
            session_id: sid.to_owned(),
            agent_id: aid,
            cwd,
        });
        let staged = StagedCtxToken {
            token: tok.clone(),
            session_id: sid.to_owned(),
            evict_older_interactive: true,
        };
        return (local_mcp_ctx_url(&tok).or(Some(base_url)), Some(staged));
    }
    if let Some(req_id) = val
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
        .cloned()
    {
        let tok = store.issue_staged(McpCorrelationContext {
            run_id: String::new(),
            session_id: String::new(),
            agent_id: aid,
            cwd,
        });
        if pending_ctx_tokens.len() >= max_pending {
            let (_, evicted) = pending_ctx_tokens.remove(0);
            store.revoke_token(&evicted);
        }
        pending_ctx_tokens.push((req_id, tok.clone()));
        let staged = StagedCtxToken {
            token: tok.clone(),
            session_id: String::new(),
            evict_older_interactive: false,
        };
        return (local_mcp_ctx_url(&tok).or(Some(base_url)), Some(staged));
    }
    (Some(base_url), None)
}

#[cfg(test)]
#[path = "mcp_context_binding_tests.rs"]
mod tests;
