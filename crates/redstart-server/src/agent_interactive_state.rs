//! Pure, lock-free per-child session membership and background-tool state (`InteractiveState`)
//! shared by [`crate::agent_session_world::AgentSessionWorld`] and
//! [`crate::agent_interactive::AgentInteractiveTracker`].

use std::collections::{HashSet, VecDeque};
use std::time::Instant;

use serde_json::Value;

use crate::agent_frame_security::{canonicalize_id_value, rpc_ids_equal};
use crate::agent_interactive::CreatedSessionEvent;
use crate::agent_load_tracker::{MAX_RPC_ID_BYTES, MAX_RPC_SESSION_ID_BYTES, is_valid_rpc_id};
use crate::agent_prompt_wait::BgToolRegistry;
use crate::agent_rpc_waiter::{
    extract_error_detail, extract_param_session_id, extract_turn_finish_info,
    is_session_not_found_error,
};
use crate::agent_turn_coord::ActiveTurnInfo;

const MAX_LOADED_SESSIONS: usize = 256;
const MAX_PENDING_SESSION_RPCS: usize = 128;

/// Outcome of observing one ACP JSON-RPC response in [`InteractiveState`].
#[derive(Debug, Default)]
pub(crate) struct InteractiveStdoutOutcome {
    /// Newly created session event (if a tracked `session/new` or `session/fork` succeeded).
    pub(crate) created: Option<(CreatedSessionEvent, String, bool)>,
    /// Session ID whose pending interactive prompts should be cleared.
    pub(crate) clear_pending_sid: Option<String>,
    /// Whether `loaded_set` / `loaded_order` membership changed.
    pub(crate) membership_changed: bool,
    /// Session ID newly added to `loaded_set` by a `session/load` or `session/resume` reply.
    pub(crate) loaded_sid: Option<String>,
    /// Session ID evicted due to a `session not found` RPC error.
    pub(crate) evicted_sid: Option<String>,
}

#[derive(Default)]
pub(crate) struct InteractiveState {
    loaded_set: HashSet<String>,
    native_new_set: HashSet<String>,
    loaded_order: VecDeque<String>,
    pending_new_ids: VecDeque<(Value, bool)>,
    pending_load_ids: VecDeque<(Value, String)>,
    pending_prompt_ids: VecDeque<(Value, String)>,
    bg_tools: BgToolRegistry,
}

impl InteractiveState {
    /// Observes a parsed inbound ACP request; returns `Some(sid)` if pending interactive prompts
    /// for `sid` should be cleared (`session/cancel` or `session/close`), plus a `bool` indicating
    /// whether `loaded_set` / `loaded_order` changed.
    pub(crate) fn observe_stdin_value(&mut self, val: &Value) -> (Option<String>, bool) {
        let Some(method) = val.get("method").and_then(Value::as_str) else {
            return (None, false);
        };
        let id = val
            .get("id")
            .filter(|v| !v.is_null() && is_valid_rpc_id(v))
            .map(|v| canonicalize_id_value(v).unwrap_or_else(|| v.clone()));
        let sid = extract_param_session_id(val).map(str::to_owned);

        match (method, id, sid) {
            ("session/new" | "session/fork", Some(req_id), _) => {
                push_bounded_deque(
                    &mut self.pending_new_ids,
                    (req_id, method == "session/new"),
                    MAX_PENDING_SESSION_RPCS,
                );
                (None, false)
            }
            ("session/load" | "session/resume", Some(req_id), Some(s)) => {
                push_bounded_deque(
                    &mut self.pending_load_ids,
                    (req_id, s),
                    MAX_PENDING_SESSION_RPCS,
                );
                (None, false)
            }
            ("session/prompt", Some(req_id), Some(s)) => {
                push_bounded_deque(
                    &mut self.pending_prompt_ids,
                    (req_id, s),
                    MAX_PENDING_SESSION_RPCS,
                );
                (None, false)
            }
            ("session/cancel", _, Some(s)) => {
                let bg_changed = self.bg_tools.remove_session(&s);
                (Some(s), bg_changed)
            }
            ("session/close", _, Some(s)) => {
                let changed = self.evict_session(&s);
                (Some(s), changed)
            }
            _ => (None, false),
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_stdout_response(
        &mut self,
        resp_id: &Value,
        val: &Value,
    ) -> InteractiveStdoutOutcome {
        self.observe_stdout_response_with(resp_id, val, |_| false)
    }

    pub(crate) fn observe_stdout_response_with(
        &mut self,
        resp_id: &Value,
        val: &Value,
        still_unreplied: impl Fn(&str) -> bool,
    ) -> InteractiveStdoutOutcome {
        if resp_id.is_null() {
            return InteractiveStdoutOutcome::default();
        }
        let has_err = val.get("error").is_some_and(|e| !e.is_null());
        if val.get("result").is_none() && !has_err {
            return InteractiveStdoutOutcome::default();
        }
        if let Some(pos) = self
            .pending_new_ids
            .iter()
            .position(|(id, _)| rpc_ids_equal(id, resp_id))
            && let Some((_, is_native_new)) = self.pending_new_ids.remove(pos)
        {
            let created = (!has_err)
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
            return InteractiveStdoutOutcome {
                created,
                clear_pending_sid: None,
                membership_changed: false,
                loaded_sid: None,
                evicted_sid: None,
            };
        }
        if let Some(pos) = self
            .pending_load_ids
            .iter()
            .position(|(id, _)| rpc_ids_equal(id, resp_id))
            && let Some((_, sid)) = self.pending_load_ids.remove(pos)
        {
            let (cleared, changed) = self.handle_session_rpc_result(&sid, val, has_err);
            let loaded_sid = (!cleared && changed).then(|| sid.clone());
            let evicted_sid = cleared.then(|| sid.clone());
            return InteractiveStdoutOutcome {
                created: None,
                clear_pending_sid: cleared.then_some(sid),
                membership_changed: changed,
                loaded_sid,
                evicted_sid,
            };
        }
        if let Some(pos) = self
            .pending_prompt_ids
            .iter()
            .position(|(id, _)| rpc_ids_equal(id, resp_id))
            && let Some((_, sid)) = self.pending_prompt_ids.remove(pos)
        {
            let (evicted, changed) = self.handle_session_rpc_result(&sid, val, has_err);
            let finish_info = extract_turn_finish_info(val);
            let has_more_prompts =
                self.pending_prompt_ids.iter().any(|(_, s)| s == &sid) || still_unreplied(&sid);
            let is_cancelled_or_error = has_err
                || finish_info.as_ref().is_some_and(|(reason, is_err)| {
                    *is_err
                        || reason.eq_ignore_ascii_case("cancelled")
                        || reason.eq_ignore_ascii_case("canceled")
                });
            let bg_changed =
                if !has_more_prompts && (is_cancelled_or_error || finish_info.is_some()) {
                    self.bg_tools.finish_prompt(&sid, is_cancelled_or_error)
                } else {
                    false
                };
            let finished = finish_info.is_some() && !has_more_prompts;
            let evicted_sid = evicted.then(|| sid.clone());
            return InteractiveStdoutOutcome {
                created: None,
                clear_pending_sid: (evicted || finished).then_some(sid),
                membership_changed: changed || bg_changed,
                loaded_sid: None,
                evicted_sid,
            };
        }
        InteractiveStdoutOutcome::default()
    }

    pub(crate) fn observe_background_tool_update(
        &mut self,
        val: &Value,
        has_active_prompt: bool,
        now: Instant,
    ) -> bool {
        let Some(sid) = extract_param_session_id(val) else {
            return false;
        };
        let Some(upd) = val.get("params").and_then(|p| p.get("update")) else {
            return false;
        };
        let kind = upd
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        if kind != "tool_call" && kind != "tool_call_update" {
            return false;
        }
        let Some(tool_id) = upd
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_ID_BYTES)
        else {
            return false;
        };
        let retain_on_complete = has_active_prompt || self.has_pending_prompt(sid);
        self.bg_tools
            .observe_update(sid, tool_id, upd, retain_on_complete, now)
    }

    pub(crate) fn has_pending_prompt(&self, session_id: &str) -> bool {
        self.pending_prompt_ids.iter().any(|(_, s)| s == session_id)
    }

    pub(crate) fn finish_prompt_bg_tools(&mut self, session_id: &str, clear_all: bool) -> bool {
        self.bg_tools.finish_prompt(session_id, clear_all)
    }

    pub(crate) fn unregister_pending_prompt(&mut self, session_id: &str, id: &Value) {
        self.pending_prompt_ids
            .retain(|(req_id, sid)| !(sid == session_id && rpc_ids_equal(req_id, id)));
    }

    pub(crate) fn unregister_pending_load(&mut self, session_id: &str, id: &Value) {
        self.pending_load_ids
            .retain(|(req_id, sid)| !(sid == session_id && rpc_ids_equal(req_id, id)));
    }

    #[must_use]
    pub(crate) fn open_background_turns_at(&mut self, now: Instant) -> Vec<ActiveTurnInfo> {
        self.bg_tools.open_turns_at(now)
    }

    #[must_use]
    pub(crate) fn open_background_turns_readonly(&self, now: Instant) -> Vec<ActiveTurnInfo> {
        self.bg_tools.open_turns_unexpired_at(now)
    }

    #[must_use]
    pub(crate) fn has_open_background_tool_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.bg_tools.has_open_at(session_id, now)
    }

    #[must_use]
    pub(crate) fn is_loaded(&self, session_id: &str) -> bool {
        self.loaded_set.contains(session_id)
    }

    #[must_use]
    pub(crate) fn loaded_sessions_except(&self, keep_sid: &str) -> Vec<String> {
        self.loaded_order
            .iter()
            .filter(|s| s.as_str() != keep_sid)
            .cloned()
            .collect()
    }

    #[must_use]
    pub(crate) fn loaded_set_snapshot(&self) -> HashSet<String> {
        self.loaded_set.clone()
    }

    #[must_use]
    pub(crate) fn loaded_order_snapshot(&self) -> Vec<String> {
        self.loaded_order.iter().cloned().collect()
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.loaded_set.contains(session_id)
    }

    #[must_use]
    pub(crate) fn is_native_session(&self, session_id: &str) -> bool {
        self.native_new_set.contains(session_id)
    }

    #[must_use]
    pub(crate) fn is_idle_closeable_without_pending(
        &mut self,
        session_id: &str,
        now: Instant,
    ) -> bool {
        self.loaded_set.contains(session_id)
            && !self.pending_load_ids.iter().any(|(_, s)| s == session_id)
            && !self.pending_prompt_ids.iter().any(|(_, s)| s == session_id)
            && !self.bg_tools.has_open_at(session_id, now)
    }

    /// Marks `session_id` loaded; returns `true` if membership changed.
    pub(crate) fn mark_loaded(&mut self, session_id: &str, is_native_new: bool) -> bool {
        if is_native_new {
            self.native_new_set.insert(session_id.to_owned());
        }
        if self.loaded_set.contains(session_id) {
            return false;
        }
        if self.loaded_order.len() >= MAX_LOADED_SESSIONS
            && let Some(evicted) = self.loaded_order.pop_front()
        {
            self.loaded_set.remove(&evicted);
            self.native_new_set.remove(&evicted);
        }
        self.loaded_set.insert(session_id.to_owned());
        self.loaded_order.push_back(session_id.to_owned());
        true
    }

    /// Evicts `sid`; returns `true` if loaded or background-tool state changed.
    pub(crate) fn evict_session(&mut self, sid: &str) -> bool {
        let was_loaded = self.loaded_set.remove(sid);
        self.native_new_set.remove(sid);
        self.loaded_order.retain(|s| s != sid);
        self.pending_load_ids.retain(|(_, s)| s != sid);
        self.pending_prompt_ids.retain(|(_, s)| s != sid);
        let bg_removed = self.bg_tools.remove_session(sid);
        was_loaded || bg_removed
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Returns `(was_evicted, membership_changed)`.
    fn handle_session_rpc_result(&mut self, sid: &str, val: &Value, has_err: bool) -> (bool, bool) {
        if has_err {
            if let Some(err) = val.get("error")
                && is_session_not_found_error(&extract_error_detail(err))
            {
                let changed = self.evict_session(sid);
                return (true, changed);
            }
            (false, false)
        } else {
            let changed = self.mark_loaded(sid, false);
            (false, changed)
        }
    }
}

fn push_bounded_deque<T>(deque: &mut VecDeque<T>, item: T, max: usize) {
    if deque.len() >= max {
        deque.pop_front();
    }
    deque.push_back(item);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn integral_float_ids_match_canonical_int_responses_and_unregisters() {
        let mut state = InteractiveState::default();
        let now = Instant::now();

        // session/load with 43.0 matched by integer 43
        state.observe_stdin_value(&json!({
            "jsonrpc": "2.0",
            "id": 43.0,
            "method": "session/load",
            "params": { "sessionId": "s-1" }
        }));
        assert!(!state.is_idle_closeable_without_pending("s-1", now));
        let out = state.observe_stdout_response(
            &json!(43),
            &json!({ "jsonrpc": "2.0", "id": 43, "result": {} }),
        );
        assert!(out.membership_changed);
        assert!(state.is_idle_closeable_without_pending("s-1", now));

        // session/prompt with integer 44 matched by float 44.0
        state.observe_stdin_value(&json!({
            "jsonrpc": "2.0",
            "id": 44,
            "method": "session/prompt",
            "params": { "sessionId": "s-1", "prompt": [] }
        }));
        assert!(!state.is_idle_closeable_without_pending("s-1", now));
        let out = state.observe_stdout_response(
            &json!(44.0),
            &json!({ "jsonrpc": "2.0", "id": 44.0, "result": { "stopReason": "end_turn" } }),
        );
        assert_eq!(out.clear_pending_sid.as_deref(), Some("s-1"));
        assert!(state.is_idle_closeable_without_pending("s-1", now));

        // unregister_pending_load / unregister_pending_prompt match across float vs int
        state.observe_stdin_value(&json!({
            "jsonrpc": "2.0",
            "id": 45.0,
            "method": "session/load",
            "params": { "sessionId": "s-1" }
        }));
        state.observe_stdin_value(&json!({
            "jsonrpc": "2.0",
            "id": 46,
            "method": "session/prompt",
            "params": { "sessionId": "s-1", "prompt": [] }
        }));
        assert!(!state.is_idle_closeable_without_pending("s-1", now));
        state.unregister_pending_load("s-1", &json!(45));
        state.unregister_pending_prompt("s-1", &json!(46.0));
        assert!(state.is_idle_closeable_without_pending("s-1", now));
    }

    #[test]
    fn null_id_requests_are_ignored_in_pending_queues() {
        let mut state = InteractiveState::default();
        let now = Instant::now();
        state.mark_loaded("s-null", false);

        for req in [
            json!({ "jsonrpc": "2.0", "id": null, "method": "session/new", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": null, "method": "session/load", "params": { "sessionId": "s-null" } }),
            json!({ "jsonrpc": "2.0", "id": null, "method": "session/prompt", "params": { "sessionId": "s-null", "prompt": [] } }),
        ] {
            state.observe_stdin_value(&req);
        }
        assert!(state.is_idle_closeable_without_pending("s-null", now));

        let out = state.observe_stdout_response(
            &Value::Null,
            &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "session not found" } }),
        );
        assert!(!out.membership_changed);
        assert!(out.clear_pending_sid.is_none());
        assert!(state.is_session_loaded("s-null"));
    }
}
