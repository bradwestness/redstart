//! Per-session MCP correlation tokens (`/mcp/ctx/<token>`) binding MCP tool calls
//! unambiguously to their originating durable run, session, agent, and workspace `cwd`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) use crate::mcp_context_binding::{
    RpcPrefixCtxTokenGuard, SessionCtxTokenBinding, StagedCtxToken,
};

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
    staged: bool,
    world_seq: Option<u64>,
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

    fn issue_inner(&self, ctx: McpCorrelationContext, staged: bool) -> String {
        let now = Instant::now();
        let token = Self::generate_token();
        let mut guard = self.lock();
        Self::prune_locked(&mut guard.entries, now);
        if !staged {
            // Replace any existing committed token for the same run_id (or interactive session_id)
            // to keep cardinality bounded while never clobbering an in-flight staged load token.
            if !ctx.run_id.is_empty() {
                guard
                    .entries
                    .retain(|_, entry| entry.ctx.run_id != ctx.run_id);
            } else if !ctx.session_id.is_empty() {
                guard.entries.retain(|_, entry| {
                    !(entry.ctx.run_id.is_empty()
                        && !entry.staged
                        && entry.ctx.session_id == ctx.session_id)
                });
            }
        }
        if guard.entries.len() >= MAX_CONTEXT_TOKENS
            && let Some(oldest_key) = guard
                .entries
                .iter()
                .filter(|(_, entry)| !entry.staged)
                .min_by_key(|(_, entry)| entry.expires_at)
                .or_else(|| {
                    guard
                        .entries
                        .iter()
                        .min_by_key(|(_, entry)| entry.expires_at)
                })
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
                staged,
                world_seq: None,
            },
        );
        token
    }

    /// Issues a fresh opaque correlation token bound to `ctx`.
    #[must_use]
    pub fn issue(&self, ctx: McpCorrelationContext) -> String {
        self.issue_inner(ctx, false)
    }

    /// Issues a staged correlation token that resolves immediately without evicting prior
    /// session tokens or participating in concurrent `session/close` revocation until committed
    /// with its authoritative [`crate::agent_session_world::AgentSessionWorld`] sequence.
    #[must_use]
    pub(crate) fn issue_staged(&self, ctx: McpCorrelationContext) -> String {
        self.issue_inner(ctx, true)
    }

    /// Marks an existing token (e.g. a durable-run prefix token) as staged while its
    /// `session/load` or `session/new` RPC is in flight before `AgentSessionWorld` commit.
    pub(crate) fn mark_staged(&self, token: &str) {
        if let Some(entry) = self.lock().entries.get_mut(token) {
            entry.staged = true;
        }
    }

    /// Clears the staged flag on a prefix token that was never committed to stdin.
    pub(crate) fn clear_staged_if_uncommitted(&self, token: &str) {
        if let Some(entry) = self.lock().entries.get_mut(token)
            && entry.world_seq.is_none()
        {
            entry.staged = false;
        }
    }

    /// Finalizes a staged token once `AgentSessionWorld` commits its RPC at `world_seq`:
    /// - If a `session/close` with `closed_world_seq >= world_seq` already committed, revokes `token`.
    /// - If a newer interactive `session/load` (`w > world_seq`) already committed, revokes `token`.
    /// - Otherwise clears `staged`, records `world_seq`, and (for interactive loads) evicts older
    ///   committed interactive tokens for the same `(agent_id, session_id)`.
    pub(crate) fn commit_staged(
        &self,
        token: &str,
        world_seq: u64,
        evict_older_interactive: bool,
        closed_world_seq: Option<u64>,
        agent_id: Option<&str>,
    ) {
        let mut guard = self.lock();
        let Some((sid, entry_seq, is_interactive)) = guard
            .entries
            .get(token)
            .map(|e| (e.ctx.session_id.clone(), e.seq, e.ctx.run_id.is_empty()))
        else {
            return;
        };
        if !sid.is_empty() && closed_world_seq.is_some_and(|c| world_seq <= c) {
            guard.entries.remove(token);
            return;
        }
        if evict_older_interactive
            && is_interactive
            && !sid.is_empty()
            && guard.entries.iter().any(|(k, e)| {
                k != token
                    && !e.staged
                    && e.ctx.run_id.is_empty()
                    && e.ctx.session_id == sid
                    && agent_id.is_none_or(|aid| e.ctx.agent_id == aid)
                    && e.world_seq.is_some_and(|w| w > world_seq)
            })
        {
            guard.entries.remove(token);
            return;
        }
        if let Some(entry) = guard.entries.get_mut(token) {
            entry.staged = false;
            entry.world_seq = Some(world_seq);
        }
        if evict_older_interactive && is_interactive && !sid.is_empty() {
            guard.entries.retain(|k, e| {
                k == token
                    || !(e.ctx.run_id.is_empty()
                        && !e.staged
                        && e.ctx.session_id == sid
                        && agent_id.is_none_or(|aid| e.ctx.agent_id == aid)
                        && e.world_seq.map_or(e.seq < entry_seq, |w| w < world_seq))
            });
        }
    }

    /// Resolves an active correlation token if present, well-formed, and unexpired.
    #[must_use]
    pub fn resolve(&self, token: &str) -> Option<McpCorrelationContext> {
        let trimmed = token.trim();
        if trimmed.len() != TOKEN_BYTES * 2 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let now = Instant::now();
        let mut guard = self.lock();
        Self::prune_locked(&mut guard.entries, now);
        guard.entries.get(trimmed).map(|entry| entry.ctx.clone())
    }

    /// Updates the `session_id` bound to a correlation token after `session/new` assigns a real ID.
    pub fn update_session_id(&self, run_id: &str, session_id: &str) {
        let mut guard = self.lock();
        for entry in guard.entries.values_mut() {
            if entry.ctx.run_id == run_id {
                session_id.clone_into(&mut entry.ctx.session_id);
            }
        }
    }

    /// Updates the `session_id` bound to a specific correlation token (used when interactive
    /// `session/new` or `session/fork` resolves its assigned `sessionId`).
    pub fn update_session_id_by_token(&self, token: &str, session_id: &str) {
        let mut guard = self.lock();
        if let Some(entry) = guard.entries.get_mut(token) {
            session_id.clone_into(&mut entry.ctx.session_id);
            if entry.world_seq.is_none() {
                entry.staged = false;
            }
        }
    }

    /// Revokes a single correlation token directly (e.g. if `session/new` fails).
    pub fn revoke_token(&self, token: &str) {
        let mut guard = self.lock();
        guard.entries.remove(token);
    }

    /// Revokes any correlation token bound to `run_id` unconditionally.
    pub fn revoke_for_run(&self, run_id: &str) {
        if run_id.is_empty() {
            return;
        }
        let mut guard = self.lock();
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
        let mut guard = self.lock();
        let matches: Vec<(String, String, u64, Option<u64>)> = guard
            .entries
            .iter()
            .filter(|(_, entry)| entry.ctx.run_id == run_id)
            .map(|(k, entry)| {
                (
                    k.clone(),
                    entry.ctx.session_id.clone(),
                    entry.seq,
                    entry.world_seq,
                )
            })
            .collect();
        for (tok, sid, seq, run_world_seq) in matches {
            let has_real_session = !sid.is_empty() && !sid.starts_with("pending-");
            let superseded = has_real_session
                && guard.entries.iter().any(|(k, e)| {
                    k != &tok
                        && !e.staged
                        && e.ctx.session_id == sid
                        && e.world_seq
                            .zip(run_world_seq)
                            .map_or(e.seq > seq, |(ew, rw)| ew > rw)
                });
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
                        && !entry.staged
                        && entry.ctx.session_id == sid
                        && entry
                            .world_seq
                            .zip(run_world_seq)
                            .map_or(entry.seq < seq, |(ew, rw)| ew < rw))
            });
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TokenStoreState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Returns the latest monotonically increasing token issuance sequence number.
    #[must_use]
    pub fn current_seq(&self) -> u64 {
        self.lock().next_seq
    }

    /// Revokes all correlation tokens bound to `session_id` (e.g. when `session/close` evicts
    /// the session from ACP child memory).
    pub fn revoke_for_session(&self, session_id: &str) {
        self.revoke_for_session_up_to(session_id, u64::MAX);
    }

    /// Revokes correlation tokens bound to `session_id` issued at or before `max_seq`,
    /// preserving any fresh token issued for a concurrent reopen after an idle close.
    pub fn revoke_for_session_up_to(&self, session_id: &str, max_seq: u64) {
        if session_id.is_empty() {
            return;
        }
        self.lock()
            .entries
            .retain(|_, entry| !(entry.ctx.session_id == session_id && entry.seq <= max_seq));
    }

    /// Revokes non-staged tokens for `(agent_id, session_id)` ordered at or before
    /// `close_world_seq` (falling back to `max_store_seq` for tokens with `world_seq == None`).
    pub(crate) fn revoke_for_session_at_world_seq(
        &self,
        session_id: &str,
        agent_id: Option<&str>,
        close_world_seq: u64,
        max_store_seq: u64,
    ) {
        if session_id.is_empty() {
            return;
        }
        self.lock().entries.retain(|_, entry| {
            if entry.ctx.session_id != session_id
                || agent_id.is_some_and(|aid| entry.ctx.agent_id != aid)
                || entry.staged
            {
                return true;
            }
            match entry.world_seq {
                Some(w) => w > close_world_seq,
                None => entry.seq > max_store_seq,
            }
        });
    }

    /// Returns the number of currently registered tokens (for diagnostics/tests).
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
#[path = "mcp_context_tokens_tests.rs"]
mod tests;
