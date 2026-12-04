use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tracing::{debug, info};

const REPLAY_RING_CAPACITY: usize = 512;
const REPLAY_RING_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_INIT_PENDING_IDS: usize = 32;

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
        if !line.contains("\"session/update\"") {
            return None;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        if val.get("method").and_then(Value::as_str) != Some("session/update") {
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
}

impl InitCache {
    pub(crate) fn try_handle_initialize(&self, line: &str) -> Option<String> {
        if !line.contains("\"initialize\"") {
            return None;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        if value.get("method").and_then(Value::as_str) != Some("initialize") {
            return None;
        }
        let id = value.get("id")?.clone();
        if id.is_null() {
            return None;
        }

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(result) = &guard.cached_result {
            debug!(?id, "Serving cached ACP initialize response");
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result,
                })
                .to_string(),
            );
        }

        if guard.pending_ids.len() >= MAX_INIT_PENDING_IDS {
            guard.pending_ids.remove(0);
        }
        guard.pending_ids.push(id);
        None
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) {
        {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.cached_result.is_some() || guard.pending_ids.is_empty() {
                return;
            }
        }

        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if value.get("method").is_some() {
            return;
        }
        let Some(id) = value.get("id") else {
            return;
        };

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.cached_result.is_some() {
            return;
        }
        let Some(pos) = guard.pending_ids.iter().position(|pending| pending == id) else {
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
            }
        } else if value.get("error").is_some_and(|e| !e.is_null()) {
            guard.pending_ids.remove(pos);
        }
    }

    pub(crate) fn reset(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_result = None;
        guard.pending_ids.clear();
    }
}
