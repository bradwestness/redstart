use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::agent_load_tracker::MAX_RPC_SESSION_ID_BYTES;
use crate::agent_rpc_waiter::{extract_error_detail, is_session_not_found_error};

const MAX_LOADED_SESSIONS: usize = 256;
const MAX_PENDING_SESSION_RPCS: usize = 128;
const MAX_BG_TOOL_SESSIONS: usize = 128;
const MAX_BG_TOOLS_PER_SESSION: usize = 32;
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
    loaded_order: VecDeque<String>,
    pending_new_ids: VecDeque<Value>,
    pending_load_ids: VecDeque<(Value, String)>,
    pending_prompt_ids: VecDeque<(Value, String)>,
    bg_tools: HashMap<String, HashSet<String>>,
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
        let id = val
            .get("id")
            .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
            .cloned();
        let sid = val
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
            .map(str::to_owned);

        let mut st = self.lock();
        match method {
            "session/new" | "session/fork" => {
                if let Some(req_id) = id {
                    push_bounded_deque(&mut st.pending_new_ids, req_id, MAX_PENDING_SESSION_RPCS);
                }
            }
            "session/load" | "session/resume" => {
                if let (Some(req_id), Some(s)) = (id, sid) {
                    push_bounded_deque(
                        &mut st.pending_load_ids,
                        (req_id, s),
                        MAX_PENDING_SESSION_RPCS,
                    );
                }
            }
            "session/prompt" => {
                if let (Some(req_id), Some(s)) = (id, sid) {
                    push_bounded_deque(
                        &mut st.pending_prompt_ids,
                        (req_id, s),
                        MAX_PENDING_SESSION_RPCS,
                    );
                }
            }
            _ => {}
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str, is_loading: bool) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if let Some(method) = val.get("method").and_then(Value::as_str) {
            self.observe_stdout_method(method, &val, is_loading);
            return;
        }
        let Some(resp_id) = val.get("id") else {
            return;
        };
        self.observe_stdout_response(resp_id, &val);
    }

    fn observe_stdout_method(&self, method: &str, val: &Value, is_loading: bool) {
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
                self.observe_background_tool_update(val);
            }
            _ => {}
        }
    }

    fn observe_stdout_response(&self, resp_id: &Value, val: &Value) {
        let has_err = val.get("error").is_some_and(|e| !e.is_null());
        let mut st = self.lock();
        if let Some(pos) = st.pending_new_ids.iter().position(|id| id == resp_id) {
            st.pending_new_ids.remove(pos);
            if !has_err
                && let Some(sid) = val
                    .get("result")
                    .and_then(|r| r.get("sessionId"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
            {
                mark_loaded(&mut st, sid);
            }
            return;
        }
        if let Some(pos) = st.pending_load_ids.iter().position(|(id, _)| id == resp_id)
            && let Some((_, sid)) = st.pending_load_ids.remove(pos)
        {
            if !has_err {
                mark_loaded(&mut st, &sid);
            }
            return;
        }
        if let Some(pos) = st
            .pending_prompt_ids
            .iter()
            .position(|(id, _)| id == resp_id)
            && let Some((_, sid)) = st.pending_prompt_ids.remove(pos)
        {
            if has_err {
                if let Some(err) = val.get("error")
                    && is_session_not_found_error(&extract_error_detail(err))
                {
                    st.loaded_set.remove(&sid);
                }
            } else {
                mark_loaded(&mut st, &sid);
            }
        }
    }

    fn record_pending_interactive(&self, kind: InteractiveKind, val: &Value) {
        let Some(req_id) = val
            .get("id")
            .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
            .cloned()
        else {
            return;
        };
        let Ok(req_id_json) = serde_json::to_string(&req_id) else {
            return;
        };
        let Some(params) = val.get("params") else {
            return;
        };
        let Some(sid) = params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
            .map(str::to_owned)
        else {
            return;
        };
        let elicitation_id = params
            .get("elicitationId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut st = self.lock();
        if st
            .pending_interactive
            .iter()
            .any(|e| e.request_id_json == req_id_json)
        {
            return;
        }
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

    fn observe_background_tool_update(&self, val: &Value) {
        let Some(params) = val.get("params") else {
            return;
        };
        let Some(sid) = params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
        else {
            return;
        };
        let Some(upd) = params.get("update") else {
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
            .filter(|s| !s.is_empty())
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

        let mut st = self.lock();
        if is_terminal {
            if let Some(tools) = st.bg_tools.get_mut(sid) {
                tools.remove(tool_id);
                if tools.is_empty() {
                    st.bg_tools.remove(sid);
                }
            }
            return;
        }
        if is_background_capable_tool(name, title) {
            if st.bg_tools.len() >= MAX_BG_TOOL_SESSIONS && !st.bg_tools.contains_key(sid) {
                return;
            }
            let tools = st.bg_tools.entry(sid.to_owned()).or_default();
            if tools.len() < MAX_BG_TOOLS_PER_SESSION {
                tools.insert(tool_id.to_owned());
            }
        }
    }

    /// Resolves a tracked pending elicitation/permission when any client sends a JSON-RPC response
    /// matching its request ID.
    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
        if line.contains("\"method\"") || !line.contains("\"id\"") {
            return None;
        }
        let val = serde_json::from_str::<Value>(line).ok()?;
        if val.get("method").is_some() {
            return None;
        }
        let resp_id = val
            .get("id")
            .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))?;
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
    pub(crate) fn has_open_background_tool(&self, session_id: &str) -> bool {
        self.lock()
            .bg_tools
            .get(session_id)
            .is_some_and(|tools| !tools.is_empty())
    }

    #[must_use]
    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.lock().loaded_set.contains(session_id)
    }

    pub(crate) fn reset(&self) {
        let mut st = self.lock();
        st.loaded_set.clear();
        st.loaded_order.clear();
        st.pending_new_ids.clear();
        st.pending_load_ids.clear();
        st.pending_prompt_ids.clear();
        st.bg_tools.clear();
        st.pending_interactive.clear();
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

fn is_background_capable_tool(name: &str, title: &str) -> bool {
    let norm_name = name.trim().to_ascii_lowercase();
    if matches!(
        norm_name.as_str(),
        "run_workflow" | "invoke_subagent" | "schedule"
    ) {
        return true;
    }
    let norm_title = title.trim().to_ascii_lowercase();
    norm_title == "run run_workflow"
        || norm_title == "run_workflow"
        || norm_title == "run invoke_subagent"
        || norm_title == "invoke_subagent"
        || norm_title == "run schedule"
        || norm_title == "schedule"
}

fn mark_loaded(st: &mut InteractiveState, session_id: &str) {
    if st.loaded_set.contains(session_id) {
        return;
    }
    if st.loaded_order.len() >= MAX_LOADED_SESSIONS
        && let Some(evicted) = st.loaded_order.pop_front()
    {
        st.loaded_set.remove(&evicted);
    }
    st.loaded_set.insert(session_id.to_owned());
    st.loaded_order.push_back(session_id.to_owned());
}

fn push_bounded_deque<T>(deque: &mut VecDeque<T>, item: T, max: usize) {
    if deque.len() >= max {
        deque.pop_front();
    }
    deque.push_back(item);
}
