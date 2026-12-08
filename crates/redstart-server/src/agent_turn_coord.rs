use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use crate::agent_interactive::AgentInteractiveTracker;
use crate::agent_load_tracker::{STALE_LOAD_IDLE_THRESHOLD, SessionLoadTracker};
pub use crate::agent_prompt_wait::ActiveTurnInfo;
use crate::agent_rpc_waiter::{
    compute_update_activity_label, extract_param_session_id, extract_turn_finish_info,
};
use crate::agent_turn_state::ActiveTurnState;
use crate::indexer::IndexEvent;
use crate::indexer_queue::{IndexerSlot, emit_index};

/// Tracks active turns, `session/load` replays, and in-progress steer/retry lifecycles for an ACP
/// agent.
#[derive(Clone, Default)]
pub(crate) struct ActiveTurnTracker {
    inner: Arc<Mutex<ActiveTurnState>>,
    loads: SessionLoadTracker,
    idle_notify: Arc<Notify>,
    indexer_tx: IndexerSlot,
    interactive: AgentInteractiveTracker,
}

/// Result of probing whether a session can accept a native `_session/steering` RPC.
pub(crate) enum ActiveSteerAttempt {
    /// Session has an in-flight prompt on the child; steer guard acquired atomically.
    InFlight(SteerTransitionGuard),
    /// Session has a reservation/transition guard active, but no prompt is currently in flight.
    Transitioning,
    /// Session is idle (no active turn or reservation).
    Idle,
}

/// RAII guard keeping `has_active_turn(session_id) == true` across the full cancel -> settle ->
/// dispatch -> retry lifecycle, deferring `turn_finished` until the last guard drops idle.
pub struct SteerTransitionGuard {
    tracker: ActiveTurnTracker,
    session_id: String,
    reset_gen: u64,
}

impl SteerTransitionGuard {
    pub(crate) fn clear_suppressed_finish(&self) {
        self.tracker
            .set_suppressed_finish(&self.session_id, self.reset_gen, None);
    }

    pub(crate) fn set_suppressed_finish(&self, reason: &str, is_error: bool) {
        self.tracker.set_suppressed_finish(
            &self.session_id,
            self.reset_gen,
            Some((reason.to_owned(), is_error)),
        );
    }
}

impl Drop for SteerTransitionGuard {
    fn drop(&mut self) {
        self.tracker
            .end_steer_transition(&self.session_id, self.reset_gen);
    }
}

impl ActiveTurnTracker {
    pub(crate) fn with_deps(indexer_tx: IndexerSlot, interactive: AgentInteractiveTracker) -> Self {
        Self {
            indexer_tx,
            interactive,
            ..Self::default()
        }
    }

    fn emit_turn_finished(&self, session_id: String, stop_reason: String, is_error: bool) {
        self.interactive
            .emit_session_agent(&self.indexer_tx, &session_id);
        emit_index(
            &self.indexer_tx,
            IndexEvent::TurnFinished {
                session_id,
                stop_reason,
                is_error,
            },
        );
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, ActiveTurnState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn make_guard(&self, session_id: &str, reset_gen: u64) -> SteerTransitionGuard {
        SteerTransitionGuard {
            tracker: self.clone(),
            session_id: session_id.to_owned(),
            reset_gen,
        }
    }

    pub(crate) fn begin_transition(&self, sid: &str, is_steer: bool) -> SteerTransitionGuard {
        let mut state = self.lock_inner();
        let label = if is_steer {
            "Steering…"
        } else {
            "Thinking…"
        };
        let entry = state.upsert_entry(sid, label);
        entry.steer_pending = entry.steer_pending.saturating_add(1);
        self.make_guard(sid, state.reset_gen)
    }

    /// Atomically acquires a steer guard iff `sid` currently has an in-flight prompt on the child,
    /// distinguishing a reservation-only transition from a truly idle session under the same lock.
    pub(crate) fn try_begin_active_steer(&self, sid: &str) -> ActiveSteerAttempt {
        let mut state = self.lock_inner();
        let Some(entry) = state.entries.get_mut(sid) else {
            return ActiveSteerAttempt::Idle;
        };
        if entry.prompt_ids.is_empty() {
            return ActiveSteerAttempt::Transitioning;
        }
        entry.touch("Steering…");
        entry.steer_pending = entry.steer_pending.saturating_add(1);
        ActiveSteerAttempt::InFlight(self.make_guard(sid, state.reset_gen))
    }

    /// Atomically reserves `sid` if and only if no turn or reservation is active on it.
    pub(crate) fn try_begin_dispatch_reservation(&self, sid: &str) -> Option<SteerTransitionGuard> {
        let mut state = self.lock_inner();
        if state.entries.contains_key(sid) {
            return None;
        }
        state.upsert_entry(sid, "Thinking…").steer_pending = 1;
        Some(self.make_guard(sid, state.reset_gen))
    }

    fn set_suppressed_finish(&self, sid: &str, guard_gen: u64, finish: Option<(String, bool)>) {
        let mut state = self.lock_inner();
        if state.reset_gen == guard_gen
            && let Some(entry) = state.entries.get_mut(sid)
        {
            entry.suppressed_finish = finish;
        }
    }

    fn end_steer_transition(&self, sid: &str, guard_gen: u64) {
        let removed = {
            let mut state = self.lock_inner();
            if state.reset_gen != guard_gen {
                return;
            }
            let remove = state.entries.get_mut(sid).is_some_and(|e| {
                e.steer_pending = e.steer_pending.saturating_sub(1);
                e.prompt_ids.is_empty() && e.steer_pending == 0
            });
            if remove
                && let Some((reason, is_error)) =
                    state.entries.remove(sid).and_then(|e| e.suppressed_finish)
            {
                self.emit_turn_finished(sid.to_owned(), reason, is_error);
            }
            remove
        };
        if removed {
            self.interactive.clear_session_pending(sid);
        }
        self.idle_notify.notify_waiters();
    }

    pub(crate) fn unregister_pending_prompt(&self, session_id: &str, id: &Value) {
        let became_idle = {
            let mut state = self.lock_inner();
            let (empty, remove) = state
                .entries
                .get_mut(session_id)
                .map_or((false, false), |e| {
                    e.prompt_ids.retain(|p| p != id);
                    let empty = e.prompt_ids.is_empty();
                    (empty, empty && e.steer_pending == 0)
                });
            if remove {
                state.entries.remove(session_id);
            }
            empty
        };
        if became_idle {
            self.interactive.clear_session_pending(session_id);
            self.idle_notify.notify_waiters();
        }
    }

    pub(crate) fn unregister_loading_session(&self, session_id: &str, id: &Value) {
        self.loads.unregister(session_id, id);
    }

    pub(crate) fn has_in_flight_prompts(&self, session_id: &str) -> bool {
        self.lock_inner()
            .entries
            .get(session_id)
            .is_some_and(|e| !e.prompt_ids.is_empty())
    }

    pub(crate) async fn wait_for_prompts_idle(
        &self,
        session_id: &str,
        gen_rx: &mut watch::Receiver<u64>,
        start_gen: u64,
        preempt_rx: &mut watch::Receiver<u64>,
        my_preempt_gen: u64,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if *gen_rx.borrow() != start_gen || *preempt_rx.borrow() != my_preempt_gen {
                return false;
            }
            let notified = self.idle_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.has_in_flight_prompts(session_id) {
                return true;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep(rem) => return !self.has_in_flight_prompts(session_id),
                _ = gen_rx.changed() => if *gen_rx.borrow() != start_gen { return false; },
                _ = preempt_rx.changed() => if *preempt_rx.borrow() != my_preempt_gen { return false; },
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_stdin_line(&self, line: &str) {
        self.observe_stdin_and_commit(line.to_owned(), |_| {});
    }

    pub(crate) fn observe_stdin_and_commit(&self, line: String, commit: impl FnOnce(String)) {
        let _ = self.observe_stdin_commit_inner(None, line, commit);
    }

    pub(crate) fn observe_stdin_if_gen_and_commit(
        &self,
        expected_gen: u64,
        line: String,
        commit: impl FnOnce(String),
    ) -> bool {
        self.observe_stdin_commit_inner(Some(expected_gen), line, commit)
    }

    fn observe_stdin_commit_inner(
        &self,
        expected_gen: Option<u64>,
        line: String,
        commit: impl FnOnce(String),
    ) -> bool {
        if let Some(value) = (line.contains("\"session/") || line.contains("\"_session/steering\""))
            .then(|| serde_json::from_str::<Value>(&line).ok())
            .flatten()
            && let (Some(method), Some(sid)) = (
                value.get("method").and_then(Value::as_str),
                extract_param_session_id(&value),
            )
        {
            let mut state = self.lock_inner();
            if expected_gen.is_some_and(|g| state.reset_gen != g) {
                return false;
            }
            let req_id = value.get("id").filter(|v| !v.is_null()).cloned();
            match (method, req_id) {
                ("session/load", Some(id)) => self.loads.record_load(sid, id),
                ("session/prompt" | "session/compact", req_id) => {
                    self.loads
                        .clear_stale_session(sid, STALE_LOAD_IDLE_THRESHOLD);
                    if let Some(id) = req_id {
                        let label = match method {
                            "session/compact" => "Compacting context…",
                            _ => "Thinking…",
                        };
                        let entry = state.upsert_entry(sid, label);
                        entry.push_id(id);
                        entry.suppressed_finish = None;
                    }
                }
                ("_session/steering", _) => {
                    if let Some(e) = state.entries.get_mut(sid) {
                        "Steering…".clone_into(&mut e.label);
                    }
                }
                ("session/cancel", _) => {
                    if let Some(e) = state.entries.get_mut(sid)
                        && e.label != "Steering…"
                    {
                        "Stopping…".clone_into(&mut e.label);
                    }
                }
                _ => {}
            }
            commit(line);
            return true;
        }
        if let Some(g) = expected_gen {
            let state = self.lock_inner();
            if state.reset_gen != g {
                return false;
            }
            commit(line);
            return true;
        }
        commit(line);
        true
    }

    fn observe_stdout_notification(&self, method: &str, value: &Value) {
        let Some(sid) = extract_param_session_id(value) else {
            return;
        };
        let mut state = self.lock_inner();
        let Some(entry) = state.entries.get_mut(sid) else {
            return;
        };
        entry.last_activity = Instant::now();
        match method {
            "session/update" => {
                if let Some(update) = value.get("params").and_then(|p| p.get("update"))
                    && let Some(next_label) = compute_update_activity_label(update, &entry.label)
                {
                    entry.label = next_label;
                }
            }
            "session/request_permission" | "elicitation/create" | "session/create_elicitation" => {
                "Waiting for input…".clone_into(&mut entry.label);
            }
            _ => {}
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) -> (Option<String>, Option<String>) {
        let has_active = !self.lock_inner().entries.is_empty();
        let has_loading = self.loads.has_any();
        if !has_active && !has_loading {
            return (None, None);
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return (None, None);
        };
        let method = value.get("method").and_then(Value::as_str);
        let loading_sid = (has_loading && method == Some("session/update"))
            .then(|| extract_param_session_id(&value))
            .flatten()
            .filter(|sid| self.loads.note_replay_update(sid))
            .map(str::to_owned);
        if has_loading
            && value.get("method").is_none()
            && let Some(resp_id) = value.get("id")
        {
            self.loads.complete_by_response_id(resp_id);
        }
        if !has_active {
            return (None, loading_sid);
        }
        if let Some(m) = method {
            self.observe_stdout_notification(m, &value);
            return (None, loading_sid);
        }
        let Some(resp_id) = value.get("id").filter(|_| {
            value.get("result").is_some() || value.get("error").is_some_and(|e| !e.is_null())
        }) else {
            return (None, loading_sid);
        };
        let finished_sid = self.complete_prompt_response(resp_id, &value);
        (finished_sid, loading_sid)
    }

    fn complete_prompt_response(&self, resp_id: &Value, value: &Value) -> Option<String> {
        let finish_info = extract_turn_finish_info(value);
        let mut finished_sid = None;
        let mut clear_sids = Vec::new();
        let mut notify_idle = false;
        {
            let mut state = self.lock_inner();
            state.entries.retain(|sid, entry| {
                if let Some(pos) = entry.prompt_ids.iter().position(|p| p == resp_id) {
                    entry.prompt_ids.remove(pos);
                    if entry.prompt_ids.is_empty() {
                        notify_idle = true;
                        if finish_info.is_some() || entry.steer_pending == 0 {
                            clear_sids.push(sid.clone());
                        }
                        if entry.steer_pending == 0 {
                            finished_sid = Some(sid.clone());
                            return false;
                        }
                        if let Some(info) = finish_info.clone() {
                            entry.suppressed_finish = Some(info);
                        }
                    }
                }
                true
            });
            if let Some(ref sid) = finished_sid
                && let Some((reason, is_error)) = finish_info
            {
                self.emit_turn_finished(sid.clone(), reason, is_error);
            }
        }
        for sid in &clear_sids {
            self.interactive.clear_session_pending(sid);
        }
        if notify_idle {
            self.idle_notify.notify_waiters();
        }
        finished_sid
    }

    pub(crate) fn snapshot(&self) -> Vec<ActiveTurnInfo> {
        self.lock_inner()
            .entries
            .iter()
            .map(|(session_id, entry)| ActiveTurnInfo {
                session_id: session_id.clone(),
                label: entry.label.clone(),
                started_at: entry.started_at,
            })
            .collect()
    }

    pub(crate) fn is_loading_session(&self, session_id: &str) -> bool {
        self.loads.is_loading(session_id)
    }

    pub(crate) fn has_active_load(&self, session_id: &str) -> bool {
        self.loads
            .has_active_load(session_id, STALE_LOAD_IDLE_THRESHOLD)
    }

    pub(crate) fn has_active_turn(&self, session_id: &str) -> bool {
        self.lock_inner().entries.contains_key(session_id)
    }

    pub(crate) fn last_activity(&self, session_id: &str) -> Option<Instant> {
        self.lock_inner()
            .entries
            .get(session_id)
            .map(|e| e.last_activity)
    }

    pub(crate) fn current_reset_gen(&self) -> u64 {
        self.lock_inner().reset_gen
    }

    pub(crate) fn try_commit_load_if_idle(&self, sid: &str, id: Value, f: impl FnOnce()) -> bool {
        let state = self.lock_inner();
        if state.entries.contains_key(sid) {
            return false;
        }
        self.loads.record_load(sid, id);
        f();
        true
    }

    pub(crate) fn try_commit_close_if_idle(
        &self,
        expected_gen: u64,
        sid: &str,
        commit: impl FnOnce() -> bool,
    ) -> bool {
        let state = self.lock_inner();
        state.reset_gen == expected_gen
            && !state.entries.contains_key(sid)
            && !self.loads.is_loading(sid)
            && self.interactive.is_idle_closeable(sid)
            && commit()
    }

    pub(crate) fn reset(&self) {
        let mut interrupted: Vec<String> = {
            let mut state = self.lock_inner();
            state.reset_gen = state.reset_gen.wrapping_add(1);
            state.entries.drain().map(|(sid, _)| sid).collect()
        };
        self.interactive
            .extend_background_session_ids(&mut interrupted);
        if !interrupted.is_empty() {
            emit_index(&self.indexer_tx, IndexEvent::ChildExited(interrupted));
        }
        self.loads.clear();
        self.idle_notify.notify_waiters();
    }
}
