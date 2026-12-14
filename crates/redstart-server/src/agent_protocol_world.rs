//! Pure, lock-free per-agent protocol cache state (`AgentProtocolWorld`) embedded inside
//! [`crate::agent_session_world::AgentSessionWorld`].
//!
//! Unifies `initialize` single-flight caching, lossless internal RPC waiters, the monotonic
//! `session/update` replay ring buffer, and per-generation auto-auth claiming under the same
//! single leaf lock as `child_gen`, turns, loads, and interactive session membership so child
//! restarts reset every per-child cache in one atomic transaction.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::time::Instant as TokioInstant;
use tracing::{debug, info};

use crate::agent_frame_security::{frame_has_json_escapes, has_jsonrpc_method, rpc_ids_equal};

const REPLAY_RING_CAPACITY: usize = 512;
const REPLAY_RING_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_INIT_PENDING_IDS: usize = 32;
pub(crate) const MAX_PENDING_RPCS: usize = 512;

type PendingRpcEntry = (TokioInstant, oneshot::Sender<Value>);

/// Outcome of probing [`InitWorldState`] for an inbound ACP `initialize` request.
pub(crate) enum InitAttempt {
    Cached(String),
    WaitInFlight,
    SendToAgent,
}

/// Deferred side effects returned by [`AgentProtocolWorld::reset_for_child`] so callers drop
/// drained `oneshot::Sender` waiters and notify `init_settled` strictly outside the world lock.
pub(crate) struct ProtocolResetOutcome {
    pub(crate) dropped_rpc_waiters: Vec<oneshot::Sender<Value>>,
    pub(crate) notify_init: bool,
}

/// Pure lock-free ACP `initialize` cache with single-flight coalescing.
#[derive(Default)]
pub(crate) struct InitWorldState {
    cached_result: Option<Value>,
    pending_ids: Vec<Value>,
}

impl InitWorldState {
    #[must_use]
    pub(crate) fn cached_result_value(&self) -> Option<Value> {
        self.cached_result.clone()
    }

    #[must_use]
    pub(crate) const fn is_settled(&self) -> bool {
        self.cached_result.is_some() || self.pending_ids.is_empty()
    }

    pub(crate) fn try_handle_initialize(&mut self, line: &str) -> Option<String> {
        match self.step_coalesced_initialize(line, false) {
            InitAttempt::Cached(resp) => Some(resp),
            InitAttempt::WaitInFlight | InitAttempt::SendToAgent => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn begin_initialize(&mut self, line: &str) -> InitAttempt {
        self.step_coalesced_initialize(line, false)
    }

    /// Single-flight `initialize` transition: returns `Cached` if already cached, `SendToAgent`
    /// (recording `id` without clearing existing in-flight IDs) when no request is in flight or
    /// the caller's coalescing deadline expired, and `WaitInFlight` otherwise.
    pub(crate) fn step_coalesced_initialize(
        &mut self,
        req_line: &str,
        timed_out: bool,
    ) -> InitAttempt {
        let Some(id) = Self::extract_init_id(req_line) else {
            return InitAttempt::SendToAgent;
        };
        if let Some(result) = &self.cached_result {
            return InitAttempt::Cached(Self::format_cached_reply(&id, req_line, result));
        }
        if self.pending_ids.is_empty() || timed_out {
            Self::push_pending_id(&mut self.pending_ids, id);
            return InitAttempt::SendToAgent;
        }
        InitAttempt::WaitInFlight
    }

    /// Removes a failed or timed-out `initialize` ID from `pending_ids`; returns `true` iff no
    /// in-flight `initialize` requests remain (or a result is cached), signalling callers to wake
    /// coalesced waiters outside the lock without causing premature stampedes.
    pub(crate) fn cancel_pending(&mut self, id: &Value) -> bool {
        let before = self.pending_ids.len();
        self.pending_ids.retain(|p| !rpc_ids_equal(p, id));
        self.pending_ids.len() != before && self.is_settled()
    }

    /// Observes a parsed outbound ACP JSON-RPC frame; returns `true` when coalesced waiters
    /// must be notified outside the lock (`cached_result` populated or last pending ID cleared).
    pub(crate) fn observe_stdout_value(&mut self, value: &Value) -> bool {
        if self.cached_result.is_some() || self.pending_ids.is_empty() {
            return false;
        }
        if has_jsonrpc_method(value) {
            return false;
        }
        let Some(id) = value.get("id") else {
            return false;
        };
        let Some(pos) = self.pending_ids.iter().position(|p| rpc_ids_equal(p, id)) else {
            return false;
        };
        if let Some(result) = value.get("result") {
            let looks_like_init = result.as_object().is_some_and(|obj| {
                obj.contains_key("protocolVersion")
                    || obj.contains_key("agentInfo")
                    || obj.contains_key("agentCapabilities")
                    || obj.contains_key("authMethods")
            });
            if looks_like_init {
                self.cached_result = Some(result.clone());
                self.pending_ids.clear();
                info!("Cached ACP initialize result for current agent process");
                return true;
            }
            self.pending_ids.remove(pos);
            self.is_settled()
        } else if value.get("error").is_some_and(|e| !e.is_null()) {
            self.pending_ids.remove(pos);
            self.is_settled()
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_stdout_line(&mut self, line: &str) -> bool {
        if self.cached_result.is_some() || self.pending_ids.is_empty() {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        self.observe_stdout_value(&value)
    }

    pub(crate) fn reset(&mut self) {
        self.cached_result = None;
        self.pending_ids.clear();
    }

    fn extract_init_id(line: &str) -> Option<Value> {
        if !frame_has_json_escapes(line) && !line.contains("\"initialize\"") {
            return None;
        }
        let value = serde_json::from_str::<Value>(line).ok()?;
        if value.get("method").and_then(Value::as_str) != Some("initialize") {
            return None;
        }
        value
            .get("id")
            .filter(|v| !v.is_null() && crate::agent_load_tracker::is_valid_rpc_id(v))
            .cloned()
    }

    fn push_pending_id(pending: &mut Vec<Value>, id: Value) {
        if !pending.iter().any(|p| rpc_ids_equal(p, &id)) {
            if pending.len() >= MAX_INIT_PENDING_IDS {
                pending.remove(0);
            }
            pending.push(id);
        }
    }

    fn format_cached_reply(id: &Value, req_line: &str, result: &Value) -> String {
        let mut stamped = result.clone();
        let versions = crate::agent_dialect::extract_client_canonical_versions(req_line);
        let negotiated = crate::agent_dialect::negotiate_canonical_version(&versions);
        crate::agent_dialect::stamp_canonical_init_meta(&mut stamped, negotiated);
        debug!(?id, negotiated, "Serving cached ACP initialize response");
        json!({ "jsonrpc": "2.0", "id": id, "result": stamped }).to_string()
    }
}

/// Returns `true` when `val` is a JSON-RPC response frame (no `method`, non-null `id`).
#[must_use]
pub(crate) fn is_jsonrpc_response_value(val: &Value) -> bool {
    !has_jsonrpc_method(val) && val.get("id").is_some_and(|id| !id.is_null())
}

/// Pure lock-free registry for lossless internal host JSON-RPC oneshot waiters.
#[derive(Default)]
pub(crate) struct PendingRpcWorldState {
    entries: HashMap<String, PendingRpcEntry>,
}

impl PendingRpcWorldState {
    #[cfg(test)]
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Registers a oneshot waiter for `req_id`, returning `(receiver, evicted_senders)` so any
    /// evicted or replaced senders can be dropped strictly outside the world lock.
    pub(crate) fn register(
        &mut self,
        req_id: &str,
        now: TokioInstant,
    ) -> (oneshot::Receiver<Value>, Vec<oneshot::Sender<Value>>) {
        let (tx, rx) = oneshot::channel();
        let mut evicted = Vec::new();
        if self.entries.len() >= MAX_PENDING_RPCS {
            self.entries.retain(|_, (_, sender)| !sender.is_closed());
            if self.entries.len() >= MAX_PENDING_RPCS
                && let Some(oldest) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, (inserted_at, _))| *inserted_at)
                    .map(|(k, _)| k.clone())
                && let Some((_, old_tx)) = self.entries.remove(&oldest)
            {
                evicted.push(old_tx);
            }
        }
        if let Some((_, replaced_tx)) = self.entries.insert(req_id.to_owned(), (now, tx)) {
            evicted.push(replaced_tx);
        }
        (rx, evicted)
    }

    pub(crate) fn remove(&mut self, req_id: &str) -> Option<oneshot::Sender<Value>> {
        self.entries.remove(req_id).map(|(_, tx)| tx)
    }

    /// Removes and returns a matching waiter for a pre-parsed outbound JSON-RPC response so the
    /// caller delivers `sender.send(val)` strictly outside the world lock.
    pub(crate) fn take_matching_value(
        &mut self,
        val: &Value,
    ) -> Option<(oneshot::Sender<Value>, Value)> {
        if self.entries.is_empty() || has_jsonrpc_method(val) {
            return None;
        }
        let id_str = val.get("id").and_then(Value::as_str)?;
        self.entries
            .remove(id_str)
            .map(|(_, sender)| (sender, val.clone()))
    }

    pub(crate) fn take_matching_line(
        &mut self,
        line: &str,
    ) -> Option<(oneshot::Sender<Value>, Value)> {
        if self.entries.is_empty() || (!line.contains("\"id\"") && !frame_has_json_escapes(line)) {
            return None;
        }
        let val = serde_json::from_str::<Value>(line).ok()?;
        if has_jsonrpc_method(&val) {
            return None;
        }
        let id_str = val.get("id").and_then(Value::as_str)?;
        self.entries.remove(id_str).map(|(_, sender)| (sender, val))
    }

    pub(crate) fn drain_all(&mut self) -> Vec<oneshot::Sender<Value>> {
        self.entries.drain().map(|(_, (_, tx))| tx).collect()
    }
}

/// Pure lock-free bounded ring buffer storing recent `session/update` notifications keyed by a
/// strictly monotonic sequence ID across reconnects and child restarts.
#[derive(Default)]
pub(crate) struct ReplayRingWorldState {
    next_seq: u64,
    total_bytes: usize,
    events: VecDeque<(u64, String)>,
}

impl ReplayRingWorldState {
    pub(crate) fn record_if_session_update_value(
        &mut self,
        line: &str,
        val: &Value,
    ) -> Option<u64> {
        if val.get("method").and_then(Value::as_str) != Some("session/update") {
            return None;
        }
        if val
            .get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str)
            == Some("_redstart_auth_required")
        {
            return None;
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        // Skip storing individual frames larger than the ring byte cap, but keep monotonic seq.
        if line.len() <= REPLAY_RING_MAX_BYTES {
            while self.events.len() >= REPLAY_RING_CAPACITY
                || self.total_bytes.saturating_add(line.len()) > REPLAY_RING_MAX_BYTES
            {
                let Some((_, evicted)) = self.events.pop_front() else {
                    break;
                };
                self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
            }
            self.total_bytes = self.total_bytes.saturating_add(line.len());
            self.events.push_back((seq, line.to_owned()));
        }
        Some(seq)
    }

    pub(crate) fn record_if_session_update_line(&mut self, line: &str) -> Option<u64> {
        if !frame_has_json_escapes(line) && !line.contains("\"session/update\"") {
            return None;
        }
        let val = serde_json::from_str::<Value>(line).ok()?;
        self.record_if_session_update_value(line, &val)
    }

    #[must_use]
    pub(crate) fn replay_since(&self, after_seq: u64) -> Vec<(u64, String)> {
        self.events
            .iter()
            .filter(|(seq, _)| *seq > after_seq)
            .cloned()
            .collect()
    }

    #[must_use]
    pub(crate) const fn latest_seq(&self) -> u64 {
        self.next_seq
    }

    /// Clears buffered events from the exited child while keeping `next_seq` strictly monotonic so
    /// reconnecting clients never see sequence regression or stale dead-child `session/update`s.
    pub(crate) fn clear_events_preserve_seq(&mut self) {
        self.events.clear();
        self.total_bytes = 0;
    }
}

/// Unified per-agent protocol cache world owned exclusively by
/// [`crate::agent_session_world::AgentSessionWorld`].
#[derive(Default)]
pub(crate) struct AgentProtocolWorld {
    pub(crate) init: InitWorldState,
    pub(crate) pending_rpcs: PendingRpcWorldState,
    pub(crate) replay_ring: ReplayRingWorldState,
    auto_auth_done_gen: Option<u64>,
}

impl AgentProtocolWorld {
    /// Atomically resets all per-child protocol caches: clears `init`, drains `pending_rpcs` for
    /// out-of-lock drop, drops stale `replay_ring` events while preserving monotonic `next_seq`,
    /// and clears `auto_auth_done_gen`.
    pub(crate) fn reset_for_child(&mut self) -> ProtocolResetOutcome {
        self.init.reset();
        let dropped_rpc_waiters = self.pending_rpcs.drain_all();
        self.replay_ring.clear_events_preserve_seq();
        self.auto_auth_done_gen = None;
        ProtocolResetOutcome {
            dropped_rpc_waiters,
            notify_init: true,
        }
    }

    /// Claims the one-shot auto-authentication slot for `child_gen`, returning `true` only once
    /// per child generation.
    pub(crate) fn try_claim_auto_auth(&mut self, child_gen: u64) -> bool {
        if self.auto_auth_done_gen == Some(child_gen) {
            return false;
        }
        self.auto_auth_done_gen = Some(child_gen);
        true
    }
}

#[cfg(test)]
#[path = "agent_protocol_world_tests.rs"]
mod tests;
