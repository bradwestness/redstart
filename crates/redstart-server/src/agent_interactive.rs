//! Thin wrapper for per-child interactive prompts and standalone unit tests over
//! [`crate::agent_interactive_state::InteractiveState`].

#[cfg(test)]
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::time::Instant;

#[cfg(test)]
use serde_json::Value;

#[cfg(test)]
pub(crate) use crate::agent_interactive_pending::PendingInteractiveStore;
pub(crate) use crate::agent_interactive_pending::{
    HostAttentionSink, InteractiveKind, PendingInteractiveSnapshot, PendingInteractiveState,
    ResolvedInteractive, build_interactive_resolved_frame, extract_client_response_id_json,
};
#[cfg(test)]
use crate::agent_interactive_state::InteractiveState;
#[cfg(test)]
pub(crate) use crate::agent_prompt_wait::{BG_TOOL_TTL, MAX_BG_TOOL_SESSIONS};
#[cfg(test)]
use crate::agent_turn_coord::ActiveTurnInfo;

/// Session creation event observed on ACP stdout for a tracked `session/new` or `session/fork`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CreatedSessionEvent {
    User(String),
    InternalBg { req_id: String, session_id: String },
}

/// Standalone interactive tracker retained for existing unit tests; production code routes
/// session membership through [`crate::agent_session_actor::AgentSessionActor`].
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct AgentInteractiveTracker {
    inner: Arc<Mutex<InteractiveState>>,
    pending: PendingInteractiveStore,
}

#[cfg(test)]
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
        let (clear_sid, _) = self.lock().observe_stdin_value(&val);
        if let Some(sid) = clear_sid {
            self.pending.clear_session(&sid);
        }
    }

    pub(crate) fn observe_stdout_line(
        &self,
        line: &str,
        is_loading: bool,
    ) -> Option<CreatedSessionEvent> {
        self.observe_stdout_line_at_with(line, is_loading, Instant::now(), |_| {})
    }

    pub(crate) fn observe_stdout_line_with(
        &self,
        line: &str,
        is_loading: bool,
        on_created: impl FnOnce(&CreatedSessionEvent),
    ) -> Option<CreatedSessionEvent> {
        self.observe_stdout_line_at_with(line, is_loading, Instant::now(), on_created)
    }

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
            match method {
                "elicitation/create" | "session/create_elicitation" => {
                    self.pending.record(InteractiveKind::Elicitation, &val);
                }
                "session/request_permission" => {
                    self.pending.record(InteractiveKind::Permission, &val);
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
                    self.lock().observe_background_tool_update(&val, false, now);
                }
                _ => {}
            }
            return None;
        }
        let resp_id = val.get("id")?;
        let outcome = self.lock().observe_stdout_response(resp_id, &val);
        if let Some((ev, sid, is_native_new)) = outcome.created {
            on_created(&ev);
            self.lock().mark_loaded(&sid, is_native_new);
            return Some(ev);
        }
        if let Some(sid) = outcome.clear_pending_sid {
            self.pending.clear_session(&sid);
        }
        None
    }

    #[must_use]
    pub(crate) fn has_pending_interactive(&self, session_id: &str) -> bool {
        self.pending.has_for_session(session_id)
    }

    #[must_use]
    pub(crate) fn resolve_by_client_response(&self, line: &str) -> Option<ResolvedInteractive> {
        self.pending.resolve_by_client_response(line)
    }

    #[must_use]
    pub(crate) fn pending_for_session(&self, session_id: &str) -> (Vec<Value>, Vec<Value>) {
        self.pending.pending_for_session(session_id)
    }

    #[must_use]
    pub(crate) fn open_background_turns_at(&self, now: Instant) -> Vec<ActiveTurnInfo> {
        self.lock().open_background_turns_at(now)
    }

    #[must_use]
    pub(crate) fn has_open_background_tool(&self, session_id: &str) -> bool {
        self.has_open_background_tool_at(session_id, Instant::now())
    }

    #[must_use]
    pub(crate) fn has_open_background_tool_at(&self, session_id: &str, now: Instant) -> bool {
        self.lock().has_open_background_tool_at(session_id, now)
    }

    #[must_use]
    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.lock().is_session_loaded(session_id)
    }

    #[must_use]
    pub(crate) fn is_native_session(&self, session_id: &str) -> bool {
        self.lock().is_native_session(session_id)
    }

    pub(crate) fn reset(&self) {
        self.lock().reset();
        self.pending.reset();
    }
}

#[cfg(test)]
#[path = "agent_interactive_tests.rs"]
mod tests;
