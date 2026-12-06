use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::Notify;
use tracing::{debug, info};

use crate::agent_frame_security::{frame_has_json_escapes, has_jsonrpc_method, rpc_ids_equal};
pub(crate) use crate::agent_rpc_waiter::read_bounded_line_lossy;

const REPLAY_RING_CAPACITY: usize = 512;
const REPLAY_RING_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_INIT_PENDING_IDS: usize = 32;
const MAX_LIVE_EMPTY_SESSIONS: usize = 64;
const MAX_PENDING_NEW_IDS: usize = 32;

#[derive(Default)]
struct RingState {
    next_seq: u64,
    total_bytes: usize,
    events: VecDeque<(u64, String)>,
}

/// Bounded ring buffer storing recent `session/update` notifications keyed by monotonic sequence ID
/// so reconnecting mobile clients can catch up without losing streamed output.
#[derive(Clone, Default)]
pub(crate) struct EventRingBuffer {
    inner: Arc<Mutex<RingState>>,
}

impl EventRingBuffer {
    pub(crate) fn record_if_session_update(&self, line: &str) -> Option<u64> {
        if !frame_has_json_escapes(line) && !line.contains("\"session/update\"") {
            return None;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return None;
        };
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
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.next_seq += 1;
        let seq = guard.next_seq;
        // Skip storing individual frames larger than the ring byte cap, but keep monotonic seq.
        if line.len() <= REPLAY_RING_MAX_BYTES {
            while guard.events.len() >= REPLAY_RING_CAPACITY
                || guard.total_bytes.saturating_add(line.len()) > REPLAY_RING_MAX_BYTES
            {
                let Some((_, evicted)) = guard.events.pop_front() else {
                    break;
                };
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.len());
            }
            guard.total_bytes = guard.total_bytes.saturating_add(line.len());
            guard.events.push_back((seq, line.to_owned()));
        }
        Some(seq)
    }

    pub(crate) fn replay_since(&self, after_seq: u64) -> Vec<(u64, String)> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .events
            .iter()
            .filter(|(seq, _)| *seq > after_seq)
            .cloned()
            .collect()
    }

    pub(crate) fn latest_seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_seq
    }
}

#[derive(Default)]
struct InitState {
    cached_result: Option<Value>,
    pending_ids: Vec<Value>,
}

/// Caches the ACP `initialize` result for the lifetime of a single agent child process
/// so stricter ACP agents that only accept `initialize` once per process still work
/// seamlessly across client reconnects and multiple clients.
#[derive(Clone, Default)]
pub(crate) struct InitCache {
    inner: Arc<Mutex<InitState>>,
    settled: Arc<Notify>,
}

pub(crate) enum InitAttempt {
    Cached(String),
    WaitInFlight,
    SendToAgent,
}

impl InitCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, InitState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn try_handle_initialize(&self, line: &str) -> Option<String> {
        match self.begin_initialize(line) {
            InitAttempt::Cached(resp) => Some(resp),
            InitAttempt::WaitInFlight | InitAttempt::SendToAgent => None,
        }
    }

    pub(crate) fn begin_initialize(&self, line: &str) -> InitAttempt {
        let Some(id) = Self::extract_init_id(line) else {
            return InitAttempt::SendToAgent;
        };
        let mut guard = self.lock();
        if let Some(result) = &guard.cached_result {
            return InitAttempt::Cached(Self::format_cached_reply(&id, line, result));
        }
        if !guard.pending_ids.is_empty() {
            return InitAttempt::WaitInFlight;
        }
        Self::push_pending_id(&mut guard.pending_ids, id);
        InitAttempt::SendToAgent
    }

    fn extract_init_id(line: &str) -> Option<Value> {
        if !line.contains("\"initialize\"") {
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
        if !pending.contains(&id) {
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

    /// Waits until an in-flight `initialize` settles or `timeout` elapses, returning `true` if
    /// settled before timeout and `false` on timeout.
    pub(crate) async fn wait_in_flight(&self, timeout: std::time::Duration) -> bool {
        let notified = self.settled.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let guard = self.lock();
            if guard.cached_result.is_some() || guard.pending_ids.is_empty() {
                return true;
            }
        }
        tokio::time::timeout(timeout, notified).await.is_ok()
    }

    /// Completes a `WaitInFlight` attempt: returns the cached reply if `initialize` succeeded,
    /// otherwise clears stale `pending_ids` on timeout and registers this caller's `id` so its
    /// fallback `initialize` reply will be cached.
    pub(crate) fn finish_wait_in_flight(&self, req_line: &str, timed_out: bool) -> Option<String> {
        let id = Self::extract_init_id(req_line)?;
        let mut guard = self.lock();
        if let Some(result) = &guard.cached_result {
            return Some(Self::format_cached_reply(&id, req_line, result));
        }
        if timed_out {
            guard.pending_ids.clear();
        }
        Self::push_pending_id(&mut guard.pending_ids, id);
        None
    }

    /// Removes a failed or timed-out `initialize` ID from `pending_ids` and wakes any coalesced
    /// waiters so they never stall behind an abandoned request.
    pub(crate) fn cancel_pending(&self, id: &Value) {
        let removed = {
            let mut guard = self.lock();
            let before = guard.pending_ids.len();
            guard.pending_ids.retain(|p| !rpc_ids_equal(p, id));
            guard.pending_ids.len() != before
        };
        if removed {
            self.settled.notify_waiters();
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) {
        {
            let guard = self.lock();
            if guard.cached_result.is_some() || guard.pending_ids.is_empty() {
                return;
            }
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if has_jsonrpc_method(&value) {
            return;
        }
        let Some(id) = value.get("id") else {
            return;
        };
        let mut should_notify = false;
        {
            let mut guard = self.lock();
            if guard.cached_result.is_some() {
                return;
            }
            let Some(pos) = guard.pending_ids.iter().position(|p| rpc_ids_equal(p, id)) else {
                return;
            };
            if let Some(result) = value.get("result") {
                let looks_like_init = result.as_object().is_some_and(|obj| {
                    obj.contains_key("protocolVersion")
                        || obj.contains_key("agentInfo")
                        || obj.contains_key("agentCapabilities")
                        || obj.contains_key("authMethods")
                });
                if looks_like_init {
                    guard.cached_result = Some(result.clone());
                    guard.pending_ids.clear();
                    info!("Cached ACP initialize result for current agent process");
                } else {
                    guard.pending_ids.remove(pos);
                }
                should_notify = true;
            } else if value.get("error").is_some_and(|e| !e.is_null()) {
                guard.pending_ids.remove(pos);
                should_notify = true;
            }
        }
        if should_notify {
            self.settled.notify_waiters();
        }
    }

    pub(crate) fn reset(&self) {
        {
            let mut guard = self.lock();
            guard.cached_result = None;
            guard.pending_ids.clear();
        }
        self.settled.notify_waiters();
    }
}

#[derive(Default)]
struct LiveEmptyState {
    pending_new_ids: Vec<Value>,
    pending_config_ids: Vec<(Value, String)>,
    empty_sessions: HashMap<String, Value>,
    insertion_order: VecDeque<String>,
}

/// Tracks newly created `session/new` sessions that have not yet run a prompt on the current
/// ACP child process.
///
/// Agents like `qwen --acp` (`0.28.0`) hold fresh sessions only in memory until the first prompt
/// persists a transcript file, causing `session/load` or `session/resume` on an empty session to
/// fail with `-32023` (`session_writer_unavailable`). Short-circuiting those calls locally with
/// the cached `session/new` metadata (`models`, `modes`, `configOptions`) keeps reconnects,
/// refreshes, and agent switches error-free.
#[derive(Clone, Default)]
pub(crate) struct LiveEmptySessionCache {
    inner: Arc<Mutex<LiveEmptyState>>,
}

impl LiveEmptySessionCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, LiveEmptyState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn observe_stdin_line(&self, line: &str) {
        if !line.contains("\"session/new\"")
            && !line.contains("\"session/prompt\"")
            && !line.contains("\"session/set_config_option\"")
        {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return;
        };
        let mut guard = self.lock();
        match method {
            "session/new" => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() {
                    if guard.pending_new_ids.len() >= MAX_PENDING_NEW_IDS {
                        guard.pending_new_ids.remove(0);
                    }
                    guard.pending_new_ids.push(id);
                }
            }
            "session/prompt" => {
                if let Some(sid) = value
                    .get("params")
                    .and_then(|p| p.get("sessionId"))
                    .and_then(Value::as_str)
                {
                    guard.empty_sessions.remove(sid);
                    guard.insertion_order.retain(|s| s != sid);
                }
            }
            "session/set_config_option" => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned()
                    && let Some(sid) = value
                        .get("params")
                        .and_then(|p| p.get("sessionId"))
                        .and_then(Value::as_str)
                    && guard.empty_sessions.contains_key(sid)
                {
                    if guard.pending_config_ids.len() >= MAX_PENDING_NEW_IDS {
                        guard.pending_config_ids.remove(0);
                    }
                    guard.pending_config_ids.push((id, sid.to_owned()));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) {
        {
            let guard = self.lock();
            if guard.pending_new_ids.is_empty() && guard.pending_config_ids.is_empty() {
                return;
            }
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if has_jsonrpc_method(&value) {
            return;
        }
        let Some(id) = value.get("id") else {
            return;
        };
        let mut guard = self.lock();

        if let Some(pos) = guard.pending_new_ids.iter().position(|p| p == id) {
            guard.pending_new_ids.remove(pos);
            if let Some(result) = value.get("result").filter(|r| r.is_object())
                && let Some(sid) = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                let sid_owned = sid.to_owned();
                if !guard.empty_sessions.contains_key(&sid_owned) {
                    while guard.empty_sessions.len() >= MAX_LIVE_EMPTY_SESSIONS {
                        if let Some(evicted) = guard.insertion_order.pop_front() {
                            guard.empty_sessions.remove(&evicted);
                        } else {
                            break;
                        }
                    }
                    guard.insertion_order.push_back(sid_owned.clone());
                }
                guard.empty_sessions.insert(sid_owned, result.clone());
            }
            return;
        }

        if let Some(pos) = guard.pending_config_ids.iter().position(|(p, _)| p == id) {
            let (_, sid) = guard.pending_config_ids.remove(pos);
            if let Some(new_opts) = value
                .get("result")
                .and_then(|r| r.get("configOptions"))
                .filter(|v| v.is_array())
                && let Some(cached) = guard.empty_sessions.get_mut(&sid)
                && let Some(obj) = cached.as_object_mut()
            {
                obj.insert("configOptions".to_owned(), new_opts.clone());
            }
        }
    }

    pub(crate) fn try_handle_load_or_resume(&self, line: &str) -> Option<String> {
        if !line.contains("\"session/load\"") && !line.contains("\"session/resume\"") {
            return None;
        }
        let value = serde_json::from_str::<Value>(line).ok()?;
        let method = value.get("method").and_then(Value::as_str)?;
        if method != "session/load" && method != "session/resume" {
            return None;
        }
        let id = value.get("id").filter(|v| !v.is_null())?.clone();
        let sid = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        let mut cached = self.lock().empty_sessions.get(sid)?.clone();
        if let Some(obj) = cached.as_object_mut() {
            obj.insert("_redstartLiveEmpty".to_owned(), Value::Bool(true));
        }
        debug!(
            session_id = sid,
            method, "Short-circuited empty live session restore"
        );
        serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": cached,
        }))
        .ok()
    }

    pub(crate) fn update_config_options(&self, session_id: &str, config_options: &Value) {
        if !config_options.is_array() {
            return;
        }
        let mut guard = self.lock();
        if let Some(cached) = guard.empty_sessions.get_mut(session_id)
            && let Some(obj) = cached.as_object_mut()
        {
            obj.insert("configOptions".to_owned(), config_options.clone());
        }
    }

    pub(crate) fn reset(&self) {
        let mut guard = self.lock();
        guard.pending_new_ids.clear();
        guard.pending_config_ids.clear();
        guard.empty_sessions.clear();
        guard.insertion_order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_not_cache_initialize_error_response() {
        let cache = InitCache::default();
        let req1 = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        assert!(cache.try_handle_initialize(req1).is_none());
        let err_resp = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad params"}}"#;
        cache.observe_stdout_line(err_resp);
        let req2 =
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":1}}"#;
        assert!(cache.try_handle_initialize(req2).is_none());
    }

    #[test]
    fn ring_buffer_records_session_updates_and_replays_after_seq() {
        let ring = EventRingBuffer::default();
        ring.record_if_session_update(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
        assert_eq!(ring.latest_seq(), 0);
        let u1 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":1}}"#;
        let u2 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":2}}"#;
        let u3 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":3}}"#;
        ring.record_if_session_update(u1);
        ring.record_if_session_update(u2);
        ring.record_if_session_update(u3);
        assert_eq!(ring.latest_seq(), 3);
        let replayed = ring.replay_since(1);
        assert_eq!(replayed, vec![(2, u2.to_owned()), (3, u3.to_owned())]);
    }
}
