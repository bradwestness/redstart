//! Per-session MCP correlation tokens (`/mcp/ctx/<token>`) binding MCP tool calls
//! unambiguously to their originating durable run, session, agent, and workspace `cwd`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::agent_frame_security::rpc_ids_equal;
use crate::agent_mcp_inject::{local_mcp_ctx_url, local_mcp_url};

const MAX_CONTEXT_TOKENS: usize = 256;
const CONTEXT_TOKEN_TTL: Duration = Duration::from_hours(24);
const TOKEN_BYTES: usize = 24;

/// Correlation metadata attached to an authenticated `/mcp/ctx/<token>` endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCorrelationContext {
    pub run_id: String,
    pub session_id: String,
    pub agent_id: String,
    pub cwd: String,
}

struct TokenEntry {
    ctx: McpCorrelationContext,
    expires_at: Instant,
    seq: u64,
}

#[derive(Default)]
struct TokenStoreState {
    next_seq: u64,
    entries: HashMap<String, TokenEntry>,
}

/// Thread-safe, bounded registry of short-lived per-session MCP correlation tokens.
#[derive(Clone, Default)]
pub struct McpContextTokenStore {
    inner: Arc<Mutex<TokenStoreState>>,
}

impl McpContextTokenStore {
    fn generate_token() -> String {
        let mut bytes = [0u8; TOKEN_BYTES];
        if getrandom::fill(&mut bytes).is_err() {
            // Fallback combining high-res timestamp + stack address if OS RNG fails.
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_le_bytes();
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = nanos[i % nanos.len()].wrapping_add(u8::try_from(i).unwrap_or(0));
            }
        }
        let mut hex = String::with_capacity(TOKEN_BYTES * 2);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    fn prune_locked(map: &mut HashMap<String, TokenEntry>, now: Instant) {
        map.retain(|_, entry| entry.expires_at > now);
    }

    /// Issues a fresh opaque correlation token bound to `ctx`.
    #[must_use]
    pub fn issue(&self, ctx: McpCorrelationContext) -> String {
        let now = Instant::now();
        let token = Self::generate_token();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune_locked(&mut guard.entries, now);
        // Replace any existing token for the same run_id (or interactive session_id) to keep cardinality bounded.
        if !ctx.run_id.is_empty() {
            guard
                .entries
                .retain(|_, entry| entry.ctx.run_id != ctx.run_id);
        } else if !ctx.session_id.is_empty() {
            guard.entries.retain(|_, entry| {
                !(entry.ctx.run_id.is_empty() && entry.ctx.session_id == ctx.session_id)
            });
        }
        if guard.entries.len() >= MAX_CONTEXT_TOKENS
            && let Some(oldest_key) = guard
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(k, _)| k.clone())
        {
            guard.entries.remove(&oldest_key);
        }
        guard.next_seq = guard.next_seq.wrapping_add(1);
        let seq = guard.next_seq;
        guard.entries.insert(
            token.clone(),
            TokenEntry {
                ctx,
                expires_at: now + CONTEXT_TOKEN_TTL,
                seq,
            },
        );
        token
    }

    /// Resolves an active correlation token if present, well-formed, and unexpired.
    #[must_use]
    pub fn resolve(&self, token: &str) -> Option<McpCorrelationContext> {
        let trimmed = token.trim();
        if trimmed.len() != TOKEN_BYTES * 2 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let now = Instant::now();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune_locked(&mut guard.entries, now);
        guard.entries.get(trimmed).map(|entry| entry.ctx.clone())
    }

    /// Updates the `session_id` bound to a correlation token after `session/new` assigns a real ID.
    pub fn update_session_id(&self, run_id: &str, session_id: &str) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in guard.entries.values_mut() {
            if entry.ctx.run_id == run_id {
                session_id.clone_into(&mut entry.ctx.session_id);
            }
        }
    }

    /// Updates the `session_id` bound to a specific correlation token (used when interactive
    /// `session/new` or `session/fork` resolves its assigned `sessionId`).
    pub fn update_session_id_by_token(&self, token: &str, session_id: &str) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.entries.get_mut(token) {
            session_id.clone_into(&mut entry.ctx.session_id);
        }
    }

    /// Revokes a single correlation token directly (e.g. if `session/new` fails).
    pub fn revoke_token(&self, token: &str) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.entries.remove(token);
    }

    /// Revokes any correlation token bound to `run_id` unconditionally.
    pub fn revoke_for_run(&self, run_id: &str) {
        if run_id.is_empty() {
            return;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.entries.retain(|_, entry| entry.ctx.run_id != run_id);
    }

    /// Releases a durable run's correlation binding when the run finishes, cancels, or is
    /// interrupted. Tokens attached to a live ACP session (`!session_id.is_empty()` and not
    /// `pending-*`) seamlessly demote to session-scoped correlation so follow-up turns on the
    /// open session continue working; unbound or superseded tokens are revoked.
    pub fn release_run_binding(&self, run_id: &str) {
        if run_id.is_empty() {
            return;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let matches: Vec<(String, String, u64)> = guard
            .entries
            .iter()
            .filter(|(_, entry)| entry.ctx.run_id == run_id)
            .map(|(k, entry)| (k.clone(), entry.ctx.session_id.clone(), entry.seq))
            .collect();
        for (tok, sid, seq) in matches {
            let has_real_session = !sid.is_empty() && !sid.starts_with("pending-");
            let superseded = has_real_session
                && guard
                    .entries
                    .iter()
                    .any(|(k, e)| k != &tok && e.ctx.session_id == sid && e.seq > seq);
            if !has_real_session || superseded {
                guard.entries.remove(&tok);
                continue;
            }
            if let Some(entry) = guard.entries.get_mut(&tok) {
                entry.ctx.run_id.clear();
            }
            guard.entries.retain(|k, entry| {
                k == &tok
                    || !(entry.ctx.run_id.is_empty()
                        && entry.ctx.session_id == sid
                        && entry.seq < seq)
            });
        }
    }

    /// Revokes all correlation tokens bound to `session_id` (e.g. when `session/close` evicts
    /// the session from ACP child memory).
    pub fn revoke_for_session(&self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .entries
            .retain(|_, entry| entry.ctx.session_id != session_id);
    }

    /// Returns the number of currently registered tokens (for diagnostics/tests).
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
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
    }
}

impl SessionCtxTokenBinding {
    pub(crate) fn attach(&self, agent_id: String, store: McpContextTokenStore) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.agent_id = Some(agent_id);
        guard.store = Some(store);
    }

    #[must_use]
    pub(crate) fn bind_rpc_prefix(&self, prefix: &str, token: &str) -> RpcPrefixCtxTokenGuard {
        let used = Arc::new(AtomicBool::new(false));
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

    #[must_use]
    pub(crate) fn resolve_mcp_url(
        &self,
        line: &str,
        default_cwd: Option<&str>,
        max_pending: usize,
    ) -> Option<String> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let SessionCtxTokenInner {
            agent_id,
            store,
            rpc_prefix_tokens,
            pending_new_tokens,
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

    pub(crate) fn complete_new_session(&self, resp_id: &Value, session_id: Option<&str>) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

    pub(crate) fn revoke_for_session(&self, session_id: &str) {
        let store = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.store.clone()
        };
        if let Some(store) = store {
            store.revoke_for_session(session_id);
        }
    }

    pub(crate) fn reset_pending(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

#[must_use]
fn resolve_session_mcp_url(
    line: &str,
    default_cwd: Option<&str>,
    agent_id: Option<&str>,
    ctx_tokens: Option<&McpContextTokenStore>,
    rpc_prefix_tokens: &[(String, String, Arc<AtomicBool>)],
    pending_ctx_tokens: &mut Vec<(Value, String)>,
    max_pending: usize,
) -> Option<String> {
    let base_url = local_mcp_url()?;
    if !line.contains("\"session/new\"")
        && !line.contains("\"session/load\"")
        && !line.contains("\"session/fork\"")
    {
        return Some(base_url);
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return Some(base_url);
    };
    let Some(method) = val.get("method").and_then(Value::as_str) else {
        return Some(base_url);
    };
    if !matches!(method, "session/new" | "session/load" | "session/fork") {
        return Some(base_url);
    }
    if let Some(id_str) = val.get("id").and_then(Value::as_str)
        && let Some((_, tok, used)) = rpc_prefix_tokens
            .iter()
            .rev()
            .find(|(prefix, _, _)| id_str.starts_with(prefix.as_str()))
        && let Some(url) = local_mcp_ctx_url(tok)
    {
        used.store(true, Ordering::Release);
        return Some(url);
    }
    let Some(store) = ctx_tokens else {
        return Some(base_url);
    };
    let params = val.get("params").and_then(Value::as_object);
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
        let sid = params
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let tok = store.issue(McpCorrelationContext {
            run_id: String::new(),
            session_id: sid.to_owned(),
            agent_id: aid,
            cwd,
        });
        return local_mcp_ctx_url(&tok).or(Some(base_url));
    }
    if let Some(req_id) = val
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
        .cloned()
    {
        let tok = store.issue(McpCorrelationContext {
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
        return local_mcp_ctx_url(&tok).or(Some(base_url));
    }
    Some(base_url)
}

#[cfg(test)]
#[path = "mcp_context_tokens_tests.rs"]
mod tests;
