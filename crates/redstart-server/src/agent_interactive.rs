use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::agent_load_tracker::{MAX_RPC_ID_BYTES, MAX_RPC_SESSION_ID_BYTES, is_valid_rpc_id};
use crate::agent_prompt_wait::BgToolRegistry;
#[cfg(test)]
pub(crate) use crate::agent_prompt_wait::{BG_TOOL_TTL, MAX_BG_TOOL_SESSIONS};
use crate::agent_rpc_waiter::{
    extract_error_detail, extract_param_session_id, extract_turn_finish_info,
    is_session_not_found_error,
};
use crate::agent_turn_coord::ActiveTurnInfo;

const MAX_LOADED_SESSIONS: usize = 256;
const MAX_PENDING_SESSION_RPCS: usize = 128;
const MAX_PENDING_INTERACTIVE: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InteractiveKind {
    Elicitation,
    Permission,
}

impl InteractiveKind {
    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Elicitation => "elicitation",
            Self::Permission => "permission",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedInteractive {
    pub(crate) session_id: String,
    pub(crate) kind: InteractiveKind,
    pub(crate) request_id: Value,
    pub(crate) elicitation_id: Option<String>,
}

#[derive(Debug, Clone)]
struct PendingInteractiveEntry {
    kind: InteractiveKind,
    session_id: String,
    request_id_json: String,
    request_id: Value,
    elicitation_id: Option<String>,
    frame: Value,
}

#[derive(Default)]
struct InteractiveState {
    loaded_set: HashSet<String>,
    native_new_set: HashSet<String>,
    loaded_order: VecDeque<String>,
    pending_new_ids: VecDeque<(Value, bool)>,
    pending_load_ids: VecDeque<(Value, String)>,
    pending_prompt_ids: VecDeque<(Value, String)>,
    bg_tools: BgToolRegistry,
    pending_interactive: VecDeque<PendingInteractiveEntry>,
}

/// Tracks per-child-process loaded sessions, open background tool calls (`run_workflow`,
/// `invoke_subagent`, `schedule`), and unresolved agent->client interactive prompts
/// (`elicitation/create`, `session/request_permission`).
#[derive(Clone, Default)]
pub(crate) struct AgentInteractiveTracker {
    inner: Arc<Mutex<InteractiveState>>,
}

impl AgentInteractiveTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, InteractiveState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn observe_stdin_line(&self, line: &str) {
        if !line.contains("\"method\"") {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(method) = val.get("method").and_then(Value::as_str) else {
            return;
        };
        let id = val.get("id").filter(|v| is_valid_rpc_id(v)).cloned();
        let sid = extract_param_session_id(&val).map(str::to_owned);

        let mut st = self.lock();
        match (method, id, sid) {
            ("session/new" | "session/fork", Some(req_id), _) => push_bounded_deque(
                &mut st.pending_new_ids,
                (req_id, method == "session/new"),
                MAX_PENDING_SESSION_RPCS,
            ),
            ("session/load" | "session/resume", Some(req_id), Some(s)) => {
                push_bounded_deque(
                    &mut st.pending_load_ids,
                    (req_id, s),
                    MAX_PENDING_SESSION_RPCS,
                );
            }
            ("session/prompt", Some(req_id), Some(s)) => {
                push_bounded_deque(
                    &mut st.pending_prompt_ids,
                    (req_id, s),
                    MAX_PENDING_SESSION_RPCS,
                );
            }
            ("session/cancel", _, Some(s)) => st.pending_interactive.retain(|e| e.session_id != s),
            _ => {}
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str, is_loading: bool) {
        self.observe_stdout_line_at(line, is_loading, Instant::now());
    }

    pub(crate) fn observe_stdout_line_at(&self, line: &str, is_loading: bool, now: Instant) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if let Some(method) = val.get("method").and_then(Value::as_str) {
            self.observe_stdout_method(method, &val, is_loading, now);
            return;
        }
        let Some(resp_id) = val.get("id") else {
            return;
        };
        self.observe_stdout_response(resp_id, &val);
    }

    fn observe_stdout_method(&self, method: &str, val: &Value, is_loading: bool, now: Instant) {
        match method {
            "elicitation/create" | "session/create_elicitation" => {
                self.record_pending_interactive(InteractiveKind::Elicitation, val);
            }
            "session/request_permission" => {
                self.record_pending_interactive(InteractiveKind::Permission, val);
            }
            "elicitation/complete" => {
                if let Some(eid) = val
                    .get("params")
                    .and_then(|p| p.get("elicitationId"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let mut st = self.lock();
                    st.pending_interactive
                        .retain(|e| e.elicitation_id.as_deref() != Some(eid));
                }
            }
            "session/update" if !is_loading => {
                self.observe_background_tool_update(val, now);
            }
            _ => {}
        }
    }

    fn observe_stdout_response(&self, resp_id: &Value, val: &Value) {
        let has_err = val.get("error").is_some_and(|e| !e.is_null());
        let mut st = self.lock();
        if let Some(pos) = st.pending_new_ids.iter().position(|(id, _)| id == resp_id)
            && let Some((_, is_native_new)) = st.pending_new_ids.remove(pos)
        {
            if !has_err
                && let Some(sid) = val
                    .get("result")
                    .and_then(|r| r.get("sessionId"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
            {
                mark_loaded(&mut st, sid, is_native_new);
            }
            return;
        }
        if let Some(pos) = st.pending_load_ids.iter().position(|(id, _)| id == resp_id)
            && let Some((_, sid)) = st.pending_load_ids.remove(pos)
        {
            handle_session_rpc_result(&mut st, &sid, val, has_err);
            return;
        }
        if let Some(pos) = st
            .pending_prompt_ids
            .iter()
            .position(|(id, _)| id == resp_id)
            && let Some((_, sid)) = st.pending_prompt_ids.remove(pos)
        {
            handle_session_rpc_result(&mut st, &sid, val, has_err);
            if extract_turn_finish_info(val).is_some()
                && !st.pending_prompt_ids.iter().any(|(_, s)| s == &sid)
            {
                st.pending_interactive.retain(|e| e.session_id != sid);
            }
        }
    }

    fn record_pending_interactive(&self, kind: InteractiveKind, val: &Value) {
        let Some(req_id) = val.get("id").filter(|v| is_valid_rpc_id(v)).cloned() else {
            return;
        };
        let Ok(req_id_json) = serde_json::to_string(&req_id) else {
            return;
        };
        let Some(sid) = extract_param_session_id(val).map(str::to_owned) else {
            return;
        };
        let elicitation_id = val
            .get("params")
            .and_then(|p| p.get("elicitationId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut st = self.lock();
        st.pending_interactive
            .retain(|e| e.request_id_json != req_id_json);
        push_bounded_deque(
            &mut st.pending_interactive,
            PendingInteractiveEntry {
                kind,
                session_id: sid,
                request_id_json: req_id_json,
                request_id: req_id,
                elicitation_id,
                frame: val.clone(),
            },
            MAX_PENDING_INTERACTIVE,
        );
    }

    fn observe_background_tool_update(&self, val: &Value, now: Instant) {
        let Some(sid) = extract_param_session_id(val) else {
            return;
        };
        let Some(upd) = val.get("params").and_then(|p| p.get("update")) else {
            return;
        };
        let kind = upd
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        if kind != "tool_call" && kind != "tool_call_update" {
            return;
        }
        let Some(tool_id) = upd
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_ID_BYTES)
        else {
            return;
        };
        let status = upd
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let is_terminal = matches!(
            status.as_str(),
            "completed" | "failed" | "error" | "cancelled" | "canceled"
        );
        let name = upd.get("name").and_then(Value::as_str).unwrap_or("");
        let title = upd.get("title").and_then(Value::as_str).unwrap_or("");
        self.lock()
            .bg_tools
            .observe(sid, tool_id, name, title, is_terminal, now);
    }

    /// Resolves a tracked pending elicitation/permission when any client sends a JSON-RPC response
    /// matching its request ID.
    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
        if self.lock().pending_interactive.is_empty() || !line.contains("\"id\"") {
            return None;
        }
        let val = serde_json::from_str::<Value>(line).ok()?;
        if val.get("method").is_some()
            || (val.get("result").is_none() && val.get("error").is_none_or(Value::is_null))
        {
            return None;
        }
        let resp_id = val.get("id").filter(|v| is_valid_rpc_id(v))?;
        let resp_id_json = serde_json::to_string(resp_id).ok()?;
        let mut st = self.lock();
        let pos = st
            .pending_interactive
            .iter()
            .position(|e| e.request_id_json == resp_id_json)?;
        let entry = st.pending_interactive.remove(pos)?;
        Some(ResolvedInteractive {
            session_id: entry.session_id,
            kind: entry.kind,
            request_id: entry.request_id,
            elicitation_id: entry.elicitation_id,
        })
    }

    pub(crate) fn clear_session_pending(&self, session_id: &str) {
        self.lock()
            .pending_interactive
            .retain(|e| e.session_id != session_id);
    }

    #[must_use]
    pub(crate) fn pending_for_session(&self, session_id: &str) -> (Vec<Value>, Vec<Value>) {
        let st = self.lock();
        let mut elicitations = Vec::new();
        let mut permissions = Vec::new();
        for entry in &st.pending_interactive {
            if entry.session_id == session_id {
                match entry.kind {
                    InteractiveKind::Elicitation => elicitations.push(entry.frame.clone()),
                    InteractiveKind::Permission => permissions.push(entry.frame.clone()),
                }
            }
        }
        (elicitations, permissions)
    }

    #[must_use]
    pub(crate) fn has_pending_interactive(&self, session_id: &str) -> bool {
        self.lock()
            .pending_interactive
            .iter()
            .any(|e| e.session_id == session_id)
    }

    #[must_use]
    pub(crate) fn open_background_turns(&self) -> Vec<ActiveTurnInfo> {
        self.open_background_turns_at(Instant::now())
    }

    #[must_use]
    pub(crate) fn open_background_turns_at(&self, now: Instant) -> Vec<ActiveTurnInfo> {
        self.lock().bg_tools.open_turns_at(now)
    }

    pub(crate) fn extend_background_session_ids(&self, out: &mut Vec<String>) {
        for turn in self.open_background_turns() {
            if !out.contains(&turn.session_id) {
                out.push(turn.session_id);
            }
        }
    }

    #[must_use]
    pub(crate) fn has_open_background_tool(&self, session_id: &str) -> bool {
        self.has_open_background_tool_at(session_id, Instant::now())
    }

    #[must_use]
    pub(crate) fn has_open_background_tool_at(&self, session_id: &str, now: Instant) -> bool {
        self.lock().bg_tools.has_open_at(session_id, now)
    }

    #[must_use]
    #[cfg(test)]
    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.lock().loaded_set.contains(session_id)
    }

    /// Returns `true` only if `session_id` was created from scratch via `session/new` on the
    /// current live child process (so Redstart has indexed every turn from Turn 1).
    #[must_use]
    pub(crate) fn is_native_session(&self, session_id: &str) -> bool {
        self.lock().native_new_set.contains(session_id)
    }

    pub(crate) fn reset(&self) {
        *self.lock() = InteractiveState::default();
    }
}

/// Builds a canonical `_redstart_interactive_resolved` broadcast notification so other connected
/// clients immediately dismiss an elicitation or permission card answered on another device.
#[must_use]
pub(crate) fn build_interactive_resolved_frame(resolved: &ResolvedInteractive) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": resolved.session_id,
            "update": {
                "sessionUpdate": "_redstart_interactive_resolved",
                "kind": resolved.kind.as_str(),
                "requestId": resolved.request_id,
                "elicitationId": resolved.elicitation_id,
            }
        }
    })
    .to_string()
}

fn handle_session_rpc_result(st: &mut InteractiveState, sid: &str, val: &Value, has_err: bool) {
    if has_err {
        if let Some(err) = val.get("error")
            && is_session_not_found_error(&extract_error_detail(err))
        {
            evict_session(st, sid);
        }
    } else {
        mark_loaded(st, sid, false);
    }
}

fn mark_loaded(st: &mut InteractiveState, session_id: &str, is_native_new: bool) {
    if is_native_new {
        st.native_new_set.insert(session_id.to_owned());
    }
    if st.loaded_set.contains(session_id) {
        return;
    }
    if st.loaded_order.len() >= MAX_LOADED_SESSIONS
        && let Some(evicted) = st.loaded_order.pop_front()
    {
        st.loaded_set.remove(&evicted);
        st.native_new_set.remove(&evicted);
    }
    st.loaded_set.insert(session_id.to_owned());
    st.loaded_order.push_back(session_id.to_owned());
}

fn evict_session(st: &mut InteractiveState, sid: &str) {
    st.loaded_set.remove(sid);
    st.native_new_set.remove(sid);
    st.loaded_order.retain(|s| s != sid);
    st.bg_tools.remove_session(sid);
    st.pending_interactive.retain(|e| e.session_id != sid);
}

fn push_bounded_deque<T>(deque: &mut VecDeque<T>, item: T, max: usize) {
    if deque.len() >= max {
        deque.pop_front();
    }
    deque.push_back(item);
}
