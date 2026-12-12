use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;
use tokio::sync::broadcast;

pub(crate) use crate::agent_interactive_pending::{
    InteractiveKind, PendingInteractiveSnapshot, PendingInteractiveStore, ResolvedInteractive,
    build_interactive_resolved_frame,
};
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

/// Session creation event observed on ACP stdout for a tracked `session/new` or `session/fork`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CreatedSessionEvent {
    User(String),
    InternalBg { req_id: String, session_id: String },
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
}

/// Tracks per-child-process loaded sessions, open background tool calls (`run_workflow`,
/// `invoke_subagent`, `schedule`), and unresolved agent->client interactive prompts
/// (`elicitation/create`, `session/request_permission`).
#[derive(Clone, Default)]
pub(crate) struct AgentInteractiveTracker {
    inner: Arc<Mutex<InteractiveState>>,
    pending: PendingInteractiveStore,
}

impl AgentInteractiveTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, InteractiveState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn set_agent_id(&self, agent_id: String) {
        self.pending.set_agent_id(agent_id);
    }

    pub(crate) fn set_phone_action_tx(&self, tx: broadcast::Sender<String>) {
        self.pending.set_phone_action_tx(tx);
    }

    pub(crate) fn set_push_dispatcher(&self, push: crate::push_dispatch::PushDispatcher) {
        self.pending.set_push_dispatcher(push);
    }

    pub(crate) fn emit_session_agent(&self, slot: &crate::indexer_queue::IndexerSlot, sid: &str) {
        if let Some(agent_id) = self.pending.agent_id() {
            crate::indexer_queue::emit_index(
                slot,
                crate::indexer_queue::IndexEvent::SessionAgent {
                    session_id: sid.to_owned(),
                    agent_id,
                },
            );
        }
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

        match (method, id, sid) {
            ("session/new" | "session/fork", Some(req_id), _) => {
                push_bounded_deque(
                    &mut self.lock().pending_new_ids,
                    (req_id, method == "session/new"),
                    MAX_PENDING_SESSION_RPCS,
                );
            }
            ("session/load" | "session/resume", Some(req_id), Some(s)) => {
                push_bounded_deque(
                    &mut self.lock().pending_load_ids,
                    (req_id, s),
                    MAX_PENDING_SESSION_RPCS,
                );
            }
            ("session/prompt", Some(req_id), Some(s)) => {
                push_bounded_deque(
                    &mut self.lock().pending_prompt_ids,
                    (req_id, s),
                    MAX_PENDING_SESSION_RPCS,
                );
            }
            ("session/cancel", _, Some(s)) => {
                self.lock().bg_tools.remove_session(&s);
                self.pending.clear_session(&s);
            }
            ("session/close", _, Some(s)) => {
                evict_session(&mut self.lock(), &s);
                self.pending.clear_session(&s);
            }
            _ => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_stdout_line(
        &self,
        line: &str,
        is_loading: bool,
    ) -> Option<CreatedSessionEvent> {
        self.observe_stdout_line_at_with(line, is_loading, Instant::now(), |_| {})
    }

    /// Processes a single ACP stdout frame, invoking `on_created` **before** marking a newly
    /// created session visible in `loaded_order` so `AutoCloseCoordinator` protection is
    /// recorded before any concurrent auto-close sweep can observe the session as loaded.
    pub(crate) fn observe_stdout_line_with(
        &self,
        line: &str,
        is_loading: bool,
        on_created: impl FnOnce(&CreatedSessionEvent),
    ) -> Option<CreatedSessionEvent> {
        self.observe_stdout_line_at_with(line, is_loading, Instant::now(), on_created)
    }

    #[cfg(test)]
    pub(crate) fn observe_stdout_line_at(
        &self,
        line: &str,
        is_loading: bool,
        now: Instant,
    ) -> Option<CreatedSessionEvent> {
        self.observe_stdout_line_at_with(line, is_loading, now, |_| {})
    }

    fn observe_stdout_line_at_with(
        &self,
        line: &str,
        is_loading: bool,
        now: Instant,
        on_created: impl FnOnce(&CreatedSessionEvent),
    ) -> Option<CreatedSessionEvent> {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        if let Some(method) = val.get("method").and_then(Value::as_str) {
            self.observe_stdout_method(method, &val, is_loading, now);
            return None;
        }
        let resp_id = val.get("id")?;
        self.observe_stdout_response(resp_id, &val, on_created)
    }

    fn observe_stdout_method(&self, method: &str, val: &Value, is_loading: bool, now: Instant) {
        match method {
            "elicitation/create" | "session/create_elicitation" => {
                self.pending.record(InteractiveKind::Elicitation, val);
            }
            "session/request_permission" => {
                self.pending.record(InteractiveKind::Permission, val);
            }
            "elicitation/complete" => {
                if let Some(eid) = val
                    .get("params")
                    .and_then(|p| p.get("elicitationId"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.pending.remove_by_elicitation_id(eid);
                }
            }
            "session/update" if !is_loading => {
                self.observe_background_tool_update(val, now);
            }
            _ => {}
        }
    }

    fn observe_stdout_response(
        &self,
        resp_id: &Value,
        val: &Value,
        on_created: impl FnOnce(&CreatedSessionEvent),
    ) -> Option<CreatedSessionEvent> {
        let has_err = val.get("error").is_some_and(|e| !e.is_null());
        let (created_pending, clear_sid) = {
            let mut st = self.lock();
            if let Some(pos) = st.pending_new_ids.iter().position(|(id, _)| id == resp_id)
                && let Some((_, is_native_new)) = st.pending_new_ids.remove(pos)
            {
                let pending = (!has_err)
                    .then(|| {
                        val.get("result")
                            .and_then(|r| r.get("sessionId"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)
                            .map(|sid| {
                                let ev = if let Some(req_id_str) = resp_id.as_str().filter(|s| {
                                    crate::agent_load_tracker::is_reserved_internal_rpc_id_str(s)
                                }) {
                                    CreatedSessionEvent::InternalBg {
                                        req_id: req_id_str.to_owned(),
                                        session_id: sid.to_owned(),
                                    }
                                } else {
                                    CreatedSessionEvent::User(sid.to_owned())
                                };
                                (ev, sid.to_owned(), is_native_new)
                            })
                    })
                    .flatten();
                (pending, None)
            } else if let Some(pos) = st.pending_load_ids.iter().position(|(id, _)| id == resp_id)
                && let Some((_, sid)) = st.pending_load_ids.remove(pos)
            {
                let cleared = handle_session_rpc_result(&mut st, &sid, val, has_err).then_some(sid);
                (None, cleared)
            } else if let Some(pos) = st
                .pending_prompt_ids
                .iter()
                .position(|(id, _)| id == resp_id)
                && let Some((_, sid)) = st.pending_prompt_ids.remove(pos)
            {
                let evicted = handle_session_rpc_result(&mut st, &sid, val, has_err);
                let finish_info = extract_turn_finish_info(val);
                let has_more_prompts = st.pending_prompt_ids.iter().any(|(_, s)| s == &sid);
                let is_cancelled_or_error = has_err
                    || finish_info.as_ref().is_some_and(|(reason, is_err)| {
                        *is_err
                            || reason.eq_ignore_ascii_case("cancelled")
                            || reason.eq_ignore_ascii_case("canceled")
                    });
                if is_cancelled_or_error && !has_more_prompts {
                    st.bg_tools.remove_session(&sid);
                }
                let finished = finish_info.is_some() && !has_more_prompts;
                (None, (evicted || finished).then_some(sid))
            } else {
                (None, None)
            }
        };
        if let Some((ev, sid, is_native_new)) = created_pending {
            on_created(&ev);
            mark_loaded(&mut self.lock(), &sid, is_native_new);
            return Some(ev);
        }
        if let Some(sid) = clear_sid {
            self.pending.clear_session(&sid);
        }
        None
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

    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
        self.pending.resolve_by_client_response(line)
    }

    #[must_use]
    pub(crate) fn peek_pending(
        &self,
        kind: InteractiveKind,
        session_id: &str,
        request_id_json: &str,
    ) -> Option<PendingInteractiveSnapshot> {
        self.pending.peek(kind, session_id, request_id_json)
    }

    #[must_use]
    pub(crate) fn resolve_by_key(
        &self,
        kind: InteractiveKind,
        session_id: &str,
        request_id_json: &str,
    ) -> Option<ResolvedInteractive> {
        self.pending
            .resolve_by_key(kind, session_id, request_id_json)
    }

    #[must_use]
    pub(crate) fn all_pending(&self) -> Vec<PendingInteractiveSnapshot> {
        self.pending.all_pending()
    }

    pub(crate) fn clear_session_pending(&self, session_id: &str) {
        self.pending.clear_session(session_id);
    }

    pub(crate) fn unregister_pending_prompt(&self, session_id: &str, id: &Value) {
        self.lock()
            .pending_prompt_ids
            .retain(|(req_id, sid)| !(sid == session_id && req_id == id));
    }

    pub(crate) fn unregister_pending_load(&self, session_id: &str, id: &Value) {
        self.lock()
            .pending_load_ids
            .retain(|(req_id, sid)| !(sid == session_id && req_id == id));
    }

    #[must_use]
    pub(crate) fn pending_for_session(&self, session_id: &str) -> (Vec<Value>, Vec<Value>) {
        self.pending.pending_for_session(session_id)
    }

    #[must_use]
    pub(crate) fn has_pending_interactive(&self, session_id: &str) -> bool {
        self.pending.has_for_session(session_id)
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

    /// Returns all currently loaded session IDs on the live child process except `keep_sid`.
    #[must_use]
    pub(crate) fn loaded_sessions_except(&self, keep_sid: &str) -> Vec<String> {
        self.lock()
            .loaded_order
            .iter()
            .filter(|s| s.as_str() != keep_sid)
            .cloned()
            .collect()
    }

    #[must_use]
    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.lock().loaded_set.contains(session_id)
    }

    /// Returns `true` if `session_id` is currently loaded and has no in-flight session RPCs
    /// (`session/load`, `session/resume`, `session/prompt`), open background tools, or pending
    /// interactive prompts.
    #[must_use]
    pub(crate) fn is_idle_closeable(&self, session_id: &str) -> bool {
        let now = Instant::now();
        let mut st = self.lock();
        st.loaded_set.contains(session_id)
            && !st.pending_load_ids.iter().any(|(_, s)| s == session_id)
            && !st.pending_prompt_ids.iter().any(|(_, s)| s == session_id)
            && !st.bg_tools.has_open_at(session_id, now)
            && !self.pending.has_for_session(session_id)
    }

    /// Returns `true` only if `session_id` was created from scratch via `session/new` on the
    /// current live child process (so Redstart has indexed every turn from Turn 1).
    #[must_use]
    pub(crate) fn is_native_session(&self, session_id: &str) -> bool {
        self.lock().native_new_set.contains(session_id)
    }

    pub(crate) fn reset(&self) {
        *self.lock() = InteractiveState::default();
        self.pending.reset();
    }
}

/// Returns `true` if the session was evicted due to `session_not_found`.
fn handle_session_rpc_result(
    st: &mut InteractiveState,
    sid: &str,
    val: &Value,
    has_err: bool,
) -> bool {
    if has_err {
        if let Some(err) = val.get("error")
            && is_session_not_found_error(&extract_error_detail(err))
        {
            evict_session(st, sid);
            return true;
        }
    } else {
        mark_loaded(st, sid, false);
    }
    false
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
    st.pending_load_ids.retain(|(_, s)| s != sid);
    st.pending_prompt_ids.retain(|(_, s)| s != sid);
    st.bg_tools.remove_session(sid);
}

fn push_bounded_deque<T>(deque: &mut VecDeque<T>, item: T, max: usize) {
    if deque.len() >= max {
        deque.pop_front();
    }
    deque.push_back(item);
}

#[cfg(test)]
#[path = "agent_interactive_tests.rs"]
mod tests;
