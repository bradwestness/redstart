use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tracing::{debug, info, warn};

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
            let mut stamped = result.clone();
            let versions = crate::agent_dialect::extract_client_canonical_versions(line);
            let negotiated = crate::agent_dialect::negotiate_canonical_version(&versions);
            crate::agent_dialect::stamp_canonical_init_meta(&mut stamped, negotiated);
            debug!(?id, negotiated, "Serving cached ACP initialize response");
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": stamped,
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
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.pending_new_ids.is_empty() && guard.pending_config_ids.is_empty() {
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
        let mut cached = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.empty_sessions.get(sid)?.clone()
        };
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

    pub(crate) fn reset(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.pending_new_ids.clear();
        guard.pending_config_ids.clear();
        guard.empty_sessions.clear();
        guard.insertion_order.clear();
    }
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
            let chunk = &available[..nl_pos];
            if !truncated {
                let remaining = max_bytes.saturating_sub(buf.len());
                if chunk.len() <= remaining {
                    buf.extend_from_slice(chunk);
                } else {
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                }
            }
            reader.consume(nl_pos + 1);
            break;
        }
        if !truncated {
            let remaining = max_bytes.saturating_sub(buf.len());
            if available.len() <= remaining {
                buf.extend_from_slice(available);
            } else {
                buf.extend_from_slice(&available[..remaining]);
                truncated = true;
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_empty_session_cache_short_circuits_until_first_prompt_and_tracks_config_updates() {
        let cache = LiveEmptySessionCache::default();
        let new_req = r#"{"jsonrpc":"2.0","id":10,"method":"session/new","params":{"cwd":"/tmp"}}"#;
        cache.observe_stdin_line(new_req);
        let new_resp = r#"{"jsonrpc":"2.0","id":10,"result":{"sessionId":"qwen-empty-1","configOptions":[{"id":"mode","name":"Mode","currentValue":"auto","options":[{"value":"auto","name":"Auto"},{"value":"plan","name":"Plan"}]}]}}"#;
        cache.observe_stdout_line(new_resp);

        // session/load and session/resume short-circuit cleanly with cached configOptions.
        let load_req = r#"{"jsonrpc":"2.0","id":11,"method":"session/load","params":{"sessionId":"qwen-empty-1","cwd":"/tmp"}}"#;
        let load_resp = cache
            .try_handle_load_or_resume(load_req)
            .expect("empty session load should short-circuit");
        let parsed: Value = serde_json::from_str(&load_resp).expect("valid json");
        assert_eq!(parsed["id"], 11);
        assert_eq!(parsed["result"]["_redstartLiveEmpty"], true);
        assert_eq!(parsed["result"]["configOptions"][0]["currentValue"], "auto");

        // Config option change updates cached configOptions for subsequent reloads.
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":12,"method":"session/set_config_option","params":{"sessionId":"qwen-empty-1","configId":"mode","value":"plan"}}"#,
        );
        cache.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":12,"result":{"configOptions":[{"id":"mode","name":"Mode","currentValue":"plan","options":[{"value":"auto","name":"Auto"},{"value":"plan","name":"Plan"}]}]}}"#,
        );
        let resume_req = r#"{"jsonrpc":"2.0","id":13,"method":"session/resume","params":{"sessionId":"qwen-empty-1","cwd":"/tmp"}}"#;
        let resume_resp = cache
            .try_handle_load_or_resume(resume_req)
            .expect("empty session resume should short-circuit");
        let parsed_resume: Value = serde_json::from_str(&resume_resp).expect("valid json");
        assert_eq!(
            parsed_resume["result"]["configOptions"][0]["currentValue"],
            "plan"
        );

        // Once the first prompt runs, session is evicted so real session/load replays history.
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":14,"method":"session/prompt","params":{"sessionId":"qwen-empty-1","prompt":[]}}"#,
        );
        assert!(cache.try_handle_load_or_resume(load_req).is_none());
    }
}
