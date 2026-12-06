use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use tracing::warn;

use crate::agent_frame_security::{frame_has_json_escapes, has_jsonrpc_method};
use crate::agent_load_tracker::MAX_RPC_SESSION_ID_BYTES;

const MAX_PREEMPT_ENTRIES: usize = 256;
const MAX_PENDING_RPCS: usize = 512;
pub(crate) const CANCEL_SWEEP_RETRY_WINDOW: Duration = Duration::from_millis(2500);
pub(crate) const BUSY_ERROR_RETRY_WINDOW: Duration = Duration::from_secs(5);

type PendingRpcEntry = (Instant, oneshot::Sender<Value>);

/// Lossless oneshot registry for internal host JSON-RPC calls (`qprompt-*`, `rs-prompt-*`,
/// `qinit-*`, `qload-*`, etc.) resolved directly inside `stdout_task` so broadcast lag can NEVER
/// drop an internal RPC reply.
#[derive(Clone, Default)]
pub(crate) struct PendingRpcMap {
    inner: Arc<Mutex<HashMap<String, PendingRpcEntry>>>,
}

impl PendingRpcMap {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, PendingRpcEntry>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn register(&self, req_id: &str) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        let mut guard = self.lock();
        if guard.len() >= MAX_PENDING_RPCS {
            guard.retain(|_, (_, sender)| !sender.is_closed());
            if guard.len() >= MAX_PENDING_RPCS
                && let Some(oldest) = guard
                    .iter()
                    .min_by_key(|(_, (inserted_at, _))| *inserted_at)
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(req_id.to_owned(), (Instant::now(), tx));
        rx
    }

    pub(crate) fn remove(&self, req_id: &str) {
        self.lock().remove(req_id);
    }

    pub(crate) fn try_resolve(&self, line: &str) {
        if self.lock().is_empty() || (!line.contains("\"id\"") && !frame_has_json_escapes(line)) {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if has_jsonrpc_method(&val) {
            return;
        }
        let Some(id_str) = val.get("id").and_then(Value::as_str) else {
            return;
        };
        if let Some((_, sender)) = self.lock().remove(id_str) {
            let _ = sender.send(val);
        }
    }

    pub(crate) fn reset(&self) {
        self.lock().clear();
    }
}

/// Per-session monotonic preemption tracker used to immediately interrupt sleeping retry/wait
/// loops when a newer steer or manual `session/cancel` arrives for the same session.
///
/// Uses a single globally monotonic counter so pruned entries can never reset to `0` or collide
/// with earlier generations.
#[derive(Clone)]
pub(crate) struct SessionPreemptTracker {
    inner: Arc<Mutex<HashMap<String, watch::Sender<u64>>>>,
    next_gen: Arc<AtomicU64>,
}

impl Default for SessionPreemptTracker {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            next_gen: Arc::new(AtomicU64::new(1)),
        }
    }
}

impl SessionPreemptTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, watch::Sender<u64>>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn alloc_gen(&self) -> u64 {
        let g = self.next_gen.fetch_add(1, Ordering::Relaxed);
        if g == 0 {
            self.next_gen.fetch_add(1, Ordering::Relaxed)
        } else {
            g
        }
    }

    pub(crate) fn preempt(&self, session_id: &str) -> u64 {
        let mut guard = self.lock();
        Self::prune_if_needed(&mut guard);
        let next = self.alloc_gen();
        let tx = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| watch::channel(next).0);
        let _ = tx.send(next);
        next
    }

    /// Atomically bumps the session preemption generation and subscribes under the same lock so
    /// `receiver_count() >= 1` immediately (preventing eviction before the spawned task runs).
    pub(crate) fn preempt_and_subscribe(&self, session_id: &str) -> (u64, watch::Receiver<u64>) {
        let mut guard = self.lock();
        Self::prune_if_needed(&mut guard);
        let next = self.alloc_gen();
        let tx = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| watch::channel(next).0);
        let _ = tx.send(next);
        (next, tx.subscribe())
    }

    pub(crate) fn current_gen(&self, session_id: &str) -> u64 {
        self.lock().get(session_id).map_or(0, |tx| *tx.borrow())
    }

    /// Runs `f` while holding the preemption lock if and only if `session_id`'s current
    /// generation equals `expected_gen`, serializing stdin commits against concurrent preemptions.
    pub(crate) fn run_if_gen(&self, session_id: &str, expected_gen: u64, f: impl FnOnce()) -> bool {
        let guard = self.lock();
        if guard.get(session_id).map_or(0, |tx| *tx.borrow()) != expected_gen {
            return false;
        }
        f();
        true
    }

    pub(crate) fn subscribe(&self, session_id: &str) -> (u64, watch::Receiver<u64>) {
        let mut guard = self.lock();
        Self::prune_if_needed(&mut guard);
        let tx = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| watch::channel(0u64).0);
        let current = *tx.borrow();
        (current, tx.subscribe())
    }

    fn prune_if_needed(map: &mut HashMap<String, watch::Sender<u64>>) {
        if map.len() >= MAX_PREEMPT_ENTRIES {
            map.retain(|_, tx| tx.receiver_count() > 0);
        }
    }
}

/// Builds a canonical server-initiated ACP `initialize` request advertising full host-supported
/// client capabilities (`terminal` + `elicitation`) so background initializations never poison
/// `InitCache` with empty `clientCapabilities: {}`.
#[must_use]
pub(crate) fn build_host_initialize_request(req_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "terminal": true,
                "elicitation": {
                    "form": {},
                    "url": {}
                }
            },
            "clientInfo": {
                "name": "redstart-server",
                "version": env!("CARGO_PKG_VERSION")
            },
            "_meta": {
                "redstart": {
                    "supportedCanonicalVersions": [1]
                }
            }
        }
    })
    .to_string()
}

/// Extracts combined human-readable text from a JSON-RPC `error` object (`message` + `data`).
#[must_use]
pub(crate) fn extract_error_detail(err: &Value) -> String {
    let msg = err.get("message").and_then(Value::as_str).unwrap_or("");
    let data = err
        .get("data")
        .and_then(|d| {
            d.as_str()
                .or_else(|| d.get("details").and_then(Value::as_str))
                .or_else(|| d.get("message").and_then(Value::as_str))
        })
        .unwrap_or("");
    if data.is_empty() {
        msg.to_owned()
    } else if msg.is_empty() {
        data.to_owned()
    } else {
        format!("{msg} ({data})")
    }
}

/// Unified busy/cancelling error classifier shared across `prompt_queue`, `agent_prompt_retry`,
/// and `indexer`.
#[must_use]
pub fn is_transient_busy_error(raw_message: &str) -> bool {
    let low = raw_message.to_ascii_lowercase();
    let trimmed = low.trim();
    trimmed == "busy"
        || low.contains("being cancelled")
        || low.contains("being canceled")
        || low.contains("during cancel")
        || low.contains("wait for it to finish")
        || low.contains("already running")
        || low.contains("prompt in progress")
        || low.contains("turn in progress")
        || low.contains("request in progress")
        || low.contains("session is busy")
        || low.contains("agent is busy")
        || low.contains("currently busy")
        || low.contains("active turn")
        || low.contains("turn is running")
        || low.contains("concurrent prompt")
        || low.contains("concurrent turn")
        || low.contains("concurrent session")
}

/// Checks whether an error detail qualifies for retry given how long the prompt has been running.
#[must_use]
pub(crate) fn is_retryable_busy_error(raw_message: &str, elapsed: Duration) -> bool {
    if !is_transient_busy_error(raw_message) {
        return false;
    }
    let low = raw_message.to_ascii_lowercase();
    if low.contains("cancel") || low.contains("aborted") {
        elapsed < CANCEL_SWEEP_RETRY_WINDOW
    } else {
        elapsed < BUSY_ERROR_RETRY_WINDOW
    }
}

/// Unified missing-session error classifier.
#[must_use]
pub fn is_session_not_found_error(raw_message: &str) -> bool {
    let low = raw_message.to_ascii_lowercase();
    low.contains("session not found")
        || low.contains("unknown session")
        || low.contains("not loaded")
}

/// Reads a single newline-delimited line from `reader` without exceeding `max_bytes` in memory.
pub(crate) async fn read_bounded_line_lossy<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>>
where
    R: AsyncBufRead + Unpin,
{
    buf.clear();
    let mut truncated = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !truncated {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            append_bounded_chunk(buf, &available[..nl_pos], max_bytes, &mut truncated);
            reader.consume(nl_pos + 1);
            break;
        }
        append_bounded_chunk(buf, available, max_bytes, &mut truncated);
        let len = available.len();
        reader.consume(len);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    if truncated {
        warn!(max_bytes, "Truncated oversized line from ACP child process");
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

fn append_bounded_chunk(buf: &mut Vec<u8>, chunk: &[u8], max_bytes: usize, truncated: &mut bool) {
    if *truncated {
        return;
    }
    let remaining = max_bytes.saturating_sub(buf.len());
    if chunk.len() <= remaining {
        buf.extend_from_slice(chunk);
    } else {
        buf.extend_from_slice(&chunk[..remaining]);
        *truncated = true;
    }
}

/// Extracts `(stop_reason, is_error)` from a terminal JSON-RPC prompt response, ignoring
/// non-terminal async queue/steer acknowledgements.
#[must_use]
pub(crate) fn extract_turn_finish_info(value: &Value) -> Option<(String, bool)> {
    let stop_reason = value
        .get("result")
        .and_then(|r| r.get("stopReason"))
        .and_then(Value::as_str);
    let is_error = value.get("error").is_some_and(|e| !e.is_null());
    let is_ack = stop_reason
        .is_some_and(|r| r.eq_ignore_ascii_case("queued") || r.eq_ignore_ascii_case("steered"));
    if !is_ack && (stop_reason.is_some() || is_error || value.get("result").is_some()) {
        let fallback = if is_error { "error" } else { "end_turn" };
        Some((stop_reason.unwrap_or(fallback).to_owned(), is_error))
    } else {
        None
    }
}

#[must_use]
pub(crate) fn extract_param_session_id(value: &Value) -> Option<&str> {
    value
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
}

#[must_use]
pub(crate) fn extract_cancel_session_id(line: &str) -> Option<String> {
    if !line.contains("\"session/cancel\"") {
        return None;
    }
    let v = serde_json::from_str::<Value>(line).ok()?;
    if v.get("method").and_then(Value::as_str) != Some("session/cancel") {
        return None;
    }
    extract_param_session_id(&v).map(str::to_owned)
}

pub(crate) fn sync_live_empty_from_direct_config_reply(
    agent: &crate::agent::AgentHandle,
    resp: &str,
) {
    if let Ok(v) = serde_json::from_str::<Value>(resp)
        && let Some(opts) = v.get("result").and_then(|r| r.get("configOptions"))
        && let Some(sid) = v
            .get("result")
            .and_then(|r| r.get("_meta"))
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
    {
        agent.update_live_empty_config_options(sid, opts);
    }
}

/// Computes an updated short live-activity status label from a `session/update` payload.
#[must_use]
pub(crate) fn compute_update_activity_label(update: &Value, current_label: &str) -> Option<String> {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    let has_text = || {
        update
            .get("content")
            .and_then(|c| c.get("text"))
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty())
    };
    match kind {
        "agent_thought_chunk" if has_text() => Some("Thinking…".to_owned()),
        "agent_message_chunk" if has_text() => Some("Responding…".to_owned()),
        "tool_call" | "tool_call_update" => {
            let raw_status = update.get("status").and_then(Value::as_str);
            let raw_title = update
                .get("title")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty());
            if kind == "tool_call_update" && raw_status.is_none() && raw_title.is_none() {
                return None;
            }
            let status = raw_status.unwrap_or("in_progress");
            if matches!(status, "completed" | "failed" | "error") {
                Some("Working…".to_owned())
            } else if let Some(title) = raw_title {
                let short: String = title.chars().take(32).collect();
                Some(format!("Running {short}…"))
            } else if !current_label.starts_with("Running ") {
                Some("Running tool…".to_owned())
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preempt_tracker_is_monotonic_across_pruning_and_pins_subscribers() {
        let tracker = SessionPreemptTracker::default();
        let (hot_gen, hot_rx) = tracker.preempt_and_subscribe("s-hot");
        assert!(hot_gen >= 1);

        // Exceed MAX_PREEMPT_ENTRIES with unsubscribed sessions to force pruning.
        for i in 0..300 {
            let _ = tracker.preempt(&format!("s-cold-{i}"));
        }
        // Active subscriber must NEVER be evicted, and its generation stays intact.
        assert_eq!(*hot_rx.borrow(), hot_gen);
        assert_eq!(tracker.current_gen("s-hot"), hot_gen);

        // Even after a session is dropped and pruned, recreating it must NEVER reuse its old gen.
        drop(hot_rx);
        for i in 300..600 {
            let _ = tracker.preempt(&format!("s-cold-{i}"));
        }
        let next_gen = tracker.preempt("s-hot");
        assert!(next_gen > hot_gen);
        let mut ran = false;
        assert!(!tracker.run_if_gen("s-hot", hot_gen, || ran = true));
        assert!(!ran);
        assert!(tracker.run_if_gen("s-hot", next_gen, || ran = true));
        assert!(ran);
        let big_sid = "s".repeat(MAX_RPC_SESSION_ID_BYTES + 1);
        let cancel =
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":big_sid}})
                .to_string();
        assert!(extract_cancel_session_id(&cancel).is_none());
    }

    #[test]
    fn pending_rpc_map_prunes_closed_waiters_and_enforces_bound() {
        let map = PendingRpcMap::default();
        for i in 0..600 {
            let rx = map.register(&format!("closed-{i}"));
            drop(rx);
        }
        let mut live_rx = map.register("live-1");
        let len = map
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        assert!(len <= MAX_PENDING_RPCS);

        map.try_resolve(r#"{"jsonrpc":"2.0","id":"live-1","result":{"ok":true}}"#);
        let resolved = live_rx.try_recv().expect("live waiter should resolve");
        assert_eq!(resolved["result"]["ok"], true);
    }

    #[test]
    fn retryable_busy_classifier_respects_elapsed_window() {
        assert!(is_retryable_busy_error(
            "Turn is being cancelled",
            Duration::from_millis(100)
        ));
        assert!(!is_retryable_busy_error(
            "Turn is being cancelled",
            Duration::from_secs(4)
        ));
        assert!(is_retryable_busy_error(
            "Session is busy",
            Duration::from_secs(1)
        ));
        assert!(!is_retryable_busy_error(
            "Session is busy",
            Duration::from_secs(10)
        ));
    }
}
