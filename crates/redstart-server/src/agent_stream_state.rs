//! Stateful per-agent ACP stream trackers owned by `CanonicalState`:
//! - `ToolOutputAccumulator`: merges streamed Codex `_meta.terminal_output_delta`/`_meta.terminal_exit`
//!   and Goose `_meta.toolNotification` (`live_output`) chunks into cumulative ACP `content` snapshots.
//! - `AsyncSteerTracker`: parks Codex `_session/steering` `"startedNewTurn"` turns until
//!   `session_info_update` reports `_meta.codex.threadStatus.type == "idle"`, keeping
//!   `SteerTransitionGuard` alive for the full Turn 2 lifecycle without lock-order inversion.

use std::collections::{HashMap, VecDeque};

use serde_json::{Map, Value, json};

use crate::agent_canonical_dispatch::CanonicalStdoutAction;
use crate::agent_rpc_waiter::PendingRpcMap;
use crate::agent_tool_norm::{
    MAX_SYNTHESIZED_TEXT_BYTES, has_streamable_tool_meta, has_text_or_diff_content,
    make_text_content_item, push_content_item, truncate_utf8_bytes,
};
use crate::agent_turn_coord::{SteerFinishHandle, SteerTransitionGuard};

const MAX_LIVE_OUTPUT_CHUNKS: usize = 64;
const MAX_SIGNAL_BYTES: usize = 64;
const MAX_TRACKED_TOOL_OUTPUTS: usize = 32;
const MAX_PARKED_ASYNC_TURNS: usize = 32;

/// Outcome of applying stateful streamed tool-output accumulation to a `tool_call` /
/// `tool_call_update` frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamToolOutcome {
    Unchanged,
    Modified,
    Drop,
}

/// Bounded per-`(sessionId, toolCallId)` accumulator for vendor streamed shell output deltas.
#[derive(Default)]
pub(crate) struct ToolOutputAccumulator {
    buffers: HashMap<(String, String), String>,
    order: VecDeque<(String, String)>,
}

impl ToolOutputAccumulator {
    pub(crate) fn clear(&mut self) {
        self.buffers.clear();
        self.order.clear();
    }

    pub(crate) fn apply(
        &mut self,
        session_id: &str,
        kind: &str,
        update: &mut Map<String, Value>,
    ) -> StreamToolOutcome {
        let tool_call_id = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let is_terminal = is_terminal_tool_status(update);
        if !has_streamable_tool_meta(update) {
            if is_terminal && let Some(tcid) = tool_call_id {
                self.remove_key(&(session_id.to_owned(), tcid));
            }
            return StreamToolOutcome::Unchanged;
        }
        let Some(tcid) = tool_call_id else {
            return StreamToolOutcome::Unchanged;
        };
        let key = (session_id.to_owned(), tcid);
        if has_text_or_diff_content(update) {
            if is_terminal {
                self.remove_key(&key);
            }
            return StreamToolOutcome::Unchanged;
        }

        let delta = extract_streamed_delta(update);
        let exit_note = extract_codex_exit_note(update);
        let has_raw_output = has_non_empty_raw_output(update);
        let mut combined: Option<String> = None;

        if let Some(chunk) = delta {
            let buf = self.get_or_insert_buf(&key);
            append_bounded(buf, &chunk, MAX_SYNTHESIZED_TEXT_BYTES);
            combined = Some(buf.clone());
        } else if let Some(existing) = self.buffers.get(&key) {
            combined = Some(existing.clone());
        }

        if let Some(note) = exit_note {
            match &mut combined {
                Some(out) => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&note);
                }
                None if !has_raw_output => {
                    combined = Some(note);
                }
                None => {}
            }
        }

        if is_terminal {
            self.remove_key(&key);
        }

        if let Some(text) = combined {
            push_content_item(update, make_text_content_item(&text));
            return StreamToolOutcome::Modified;
        }
        if kind == "tool_call_update" && is_empty_after_meta_check(update) {
            return StreamToolOutcome::Drop;
        }
        StreamToolOutcome::Unchanged
    }

    fn get_or_insert_buf(&mut self, key: &(String, String)) -> &mut String {
        if !self.buffers.contains_key(key) {
            while self.buffers.len() >= MAX_TRACKED_TOOL_OUTPUTS {
                if let Some(evicted) = self.order.pop_front() {
                    self.buffers.remove(&evicted);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
            self.buffers.insert(key.clone(), String::new());
        }
        self.buffers
            .get_mut(key)
            .expect("inserted tool output buffer")
    }

    fn remove_key(&mut self, key: &(String, String)) {
        if self.buffers.remove(key).is_some() {
            self.order.retain(|k| k != key);
        }
    }
}

/// Parked asynchronous turn started via `_session/steering` (`outcome: "startedNewTurn"`).
pub(crate) struct ParkedAsyncSteer {
    pub(crate) req_id: Value,
    pub(crate) steer_guard: Option<SteerTransitionGuard>,
}

/// Evicted or cancelled steer removed while holding `canonical.inner`, settled outside the lock.
pub(crate) struct CancelledAsyncSteer {
    pub(crate) req_id: Value,
    pub(crate) steer_guard: Option<SteerTransitionGuard>,
    pub(crate) mark_cancelled: bool,
}

impl CancelledAsyncSteer {
    pub(crate) fn cancelled(parked: ParkedAsyncSteer) -> Self {
        Self {
            req_id: parked.req_id,
            steer_guard: parked.steer_guard,
            mark_cancelled: true,
        }
    }

    pub(crate) fn superseded(parked: ParkedAsyncSteer) -> Self {
        Self {
            req_id: parked.req_id,
            steer_guard: parked.steer_guard,
            mark_cancelled: false,
        }
    }

    pub(crate) fn settle(self, pending_rpcs: &PendingRpcMap, broadcast: impl FnOnce(String)) {
        if let Some(reply) = build_cancelled_steer_reply(&self.req_id) {
            pending_rpcs.try_resolve(&reply);
            broadcast(reply);
        }
        if let Some(guard) = self.steer_guard {
            if self.mark_cancelled {
                guard.set_suppressed_finish("cancelled", false);
            }
            drop(guard);
        }
    }
}

/// Deferred `ActiveTurnTracker` cleanup executed after releasing `canonical.inner`.
#[derive(Default)]
pub(crate) struct ResponseGuardCleanup {
    pub(crate) dropped_guard: Option<SteerTransitionGuard>,
    pub(crate) cancelled_guard: Option<SteerTransitionGuard>,
    pub(crate) clear_suppressed_for: Option<SteerFinishHandle>,
}

impl ResponseGuardCleanup {
    pub(crate) fn drop_only(dropped_guard: Option<SteerTransitionGuard>) -> Self {
        Self {
            dropped_guard,
            ..Self::default()
        }
    }

    pub(crate) fn finish(self) {
        if let Some(g) = self.cancelled_guard {
            g.set_suppressed_finish("cancelled", false);
            drop(g);
        }
        if let Some(h) = self.clear_suppressed_for {
            h.clear_suppressed_finish();
        }
        drop(self.dropped_guard);
    }
}

#[must_use]
pub(crate) fn build_cancelled_steer_reply(req_id: &Value) -> Option<String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "result": { "stopReason": "cancelled" }
    }))
    .ok()
}

pub(crate) fn park_started_new_turn(
    tracker: &mut AsyncSteerTracker,
    sid: String,
    req_id: Value,
    steer_guard: Option<SteerTransitionGuard>,
) -> (CanonicalStdoutAction, ResponseGuardCleanup) {
    let clear_suppressed_for = steer_guard
        .as_ref()
        .map(SteerTransitionGuard::finish_handle);
    let (action, cancelled_guard) = match tracker.park(sid, req_id, steer_guard) {
        Some(old) => (
            build_cancelled_steer_reply(&old.req_id)
                .map_or(CanonicalStdoutAction::Drop, CanonicalStdoutAction::Forward),
            old.steer_guard,
        ),
        None => (CanonicalStdoutAction::Drop, None),
    };
    (
        action,
        ResponseGuardCleanup {
            dropped_guard: None,
            cancelled_guard,
            clear_suppressed_for,
        },
    )
}

/// Tracks parked Codex `startedNewTurn` turns so `SteerTransitionGuard` stays alive until
/// Codex reports `threadStatus.type == "idle"` (or the session restarts/cancels).
#[derive(Default)]
pub(crate) struct AsyncSteerTracker {
    turns: HashMap<String, ParkedAsyncSteer>,
    order: VecDeque<String>,
}

impl AsyncSteerTracker {
    pub(crate) fn park(
        &mut self,
        session_id: String,
        req_id: Value,
        steer_guard: Option<SteerTransitionGuard>,
    ) -> Option<ParkedAsyncSteer> {
        let mut evicted = None;
        if let Some(old) = self.turns.remove(&session_id) {
            self.order.retain(|s| s != &session_id);
            evicted = Some(old);
        } else if self.turns.len() >= MAX_PARKED_ASYNC_TURNS
            && let Some(oldest) = self.order.pop_front()
            && let Some(old) = self.turns.remove(&oldest)
        {
            evicted = Some(old);
        }
        self.order.push_back(session_id.clone());
        self.turns.insert(
            session_id,
            ParkedAsyncSteer {
                req_id,
                steer_guard,
            },
        );
        evicted
    }

    /// Completes a parked async turn when a `session_info_update` reports Codex `threadStatus: idle`.
    pub(crate) fn complete_on_idle(
        &mut self,
        session_id: &str,
        value: &Value,
    ) -> Option<(String, Option<SteerTransitionGuard>)> {
        if !is_codex_thread_idle(value) {
            return None;
        }
        let parked = self.turns.remove(session_id)?;
        self.order.retain(|s| s != session_id);
        let sidecar = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": parked.req_id,
            "result": { "stopReason": "end_turn" }
        }))
        .ok()?;
        Some((sidecar, parked.steer_guard))
    }

    pub(crate) fn remove(&mut self, session_id: &str) -> Option<ParkedAsyncSteer> {
        let parked = self.turns.remove(session_id)?;
        self.order.retain(|s| s != session_id);
        Some(parked)
    }

    /// Removes a parked async steer for `session_id` only if it has no `SteerTransitionGuard`.
    /// Used by delayed post-unlock idle-close cleanup so a newly started guarded turn cannot be
    /// cancelled by a prior idle close.
    pub(crate) fn remove_unguarded(&mut self, session_id: &str) -> Option<ParkedAsyncSteer> {
        if self.turns.get(session_id)?.steer_guard.is_some() {
            return None;
        }
        self.remove(session_id)
    }

    pub(crate) fn drain_all(&mut self) -> Vec<ParkedAsyncSteer> {
        self.order.clear();
        self.turns.drain().map(|(_, v)| v).collect()
    }
}

#[must_use]
pub(crate) fn is_started_new_turn_outcome(value: &Value) -> bool {
    value.get("error").is_none_or(Value::is_null)
        && value
            .get("result")
            .and_then(|r| r.get("outcome"))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|o| {
                o.eq_ignore_ascii_case("startedNewTurn")
                    || o.eq_ignore_ascii_case("started_new_turn")
            })
}

fn is_codex_thread_idle(value: &Value) -> bool {
    value
        .get("params")
        .and_then(|p| p.get("update"))
        .and_then(|u| u.get("_meta"))
        .and_then(|m| m.get("codex"))
        .and_then(|c| c.get("threadStatus"))
        .and_then(|ts| ts.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("idle"))
}

fn is_terminal_tool_status(update: &Map<String, Value>) -> bool {
    update
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| {
            s.eq_ignore_ascii_case("completed")
                || s.eq_ignore_ascii_case("failed")
                || s.eq_ignore_ascii_case("error")
                || s.eq_ignore_ascii_case("cancelled")
                || s.eq_ignore_ascii_case("canceled")
        })
}

fn has_non_empty_raw_output(update: &Map<String, Value>) -> bool {
    match update.get("rawOutput") {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        Some(Value::Number(_) | Value::Bool(_)) => true,
        _ => false,
    }
}

fn is_empty_after_meta_check(update: &Map<String, Value>) -> bool {
    let has_title = update
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_kind = update
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_status = update
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_payload = update.contains_key("content")
        || update.contains_key("rawOutput")
        || update.contains_key("rawInput");
    !has_title && !has_kind && !has_status && !has_payload
}

fn append_bounded(buf: &mut String, piece: &str, max_bytes: usize) {
    if buf.len() >= max_bytes {
        return;
    }
    let remaining = max_bytes - buf.len();
    if piece.len() <= remaining {
        buf.push_str(piece);
    } else {
        buf.push_str(&truncate_utf8_bytes(piece, remaining));
    }
}

fn extract_streamed_delta(update: &Map<String, Value>) -> Option<String> {
    let meta = update.get("_meta").and_then(Value::as_object)?;
    if let Some(data) = meta
        .get("terminal_output_delta")
        .and_then(Value::as_object)
        .and_then(|d| d.get("data"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(truncate_utf8_bytes(data, MAX_SYNTHESIZED_TEXT_BYTES));
    }
    let notif = meta.get("toolNotification").and_then(Value::as_object)?;
    if notif.get("type").and_then(Value::as_str) != Some("live_output") {
        return None;
    }
    let chunks = notif
        .get("params")
        .and_then(|p| p.get("chunks"))
        .and_then(Value::as_array)?;
    let mut joined = String::new();
    for chunk in chunks.iter().take(MAX_LIVE_OUTPUT_CHUNKS) {
        if let Some(piece) = chunk.get("output").and_then(Value::as_str)
            && !piece.is_empty()
        {
            append_bounded(&mut joined, piece, MAX_SYNTHESIZED_TEXT_BYTES);
            if joined.len() >= MAX_SYNTHESIZED_TEXT_BYTES {
                break;
            }
        }
    }
    (!joined.is_empty()).then_some(joined)
}

fn extract_codex_exit_note(update: &Map<String, Value>) -> Option<String> {
    let ex = update
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|m| m.get("terminal_exit"))
        .and_then(Value::as_object)?;
    let code = ex.get("exit_code").and_then(Value::as_i64);
    let signal = ex
        .get("signal")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let mut end = s.len().min(MAX_SIGNAL_BYTES);
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            &s[..end]
        });
    match (code, signal) {
        (_, Some(sig)) => Some(format!("[terminated by signal {sig}]")),
        (Some(c), None) if c != 0 => Some(format!("[exit code {c}]")),
        _ => None,
    }
}

pub(crate) fn apply_tool_stream_update(
    outputs: &mut ToolOutputAccumulator,
    sid: &str,
    kind: &str,
    line: &mut String,
    value: &mut Value,
) -> bool {
    if let Some(update) = value
        .get_mut("params")
        .and_then(|p| p.get_mut("update"))
        .and_then(Value::as_object_mut)
    {
        match outputs.apply(sid, kind, update) {
            StreamToolOutcome::Drop => return true,
            StreamToolOutcome::Modified => {
                if let Ok(rewritten) = serde_json::to_string(value) {
                    *line = rewritten;
                }
            }
            StreamToolOutcome::Unchanged => {}
        }
    }
    false
}
