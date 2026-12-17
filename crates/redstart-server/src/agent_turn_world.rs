//! Pure, lock-free turn and `session/load` state machine (`TurnWorldState`) embedded inside
//! [`crate::agent_session_world::AgentSessionWorld`].

use serde_json::Value;
use tokio::time::Instant;

pub(crate) use crate::agent_load_state::SessionLoadState;
use crate::agent_load_tracker::STALE_LOAD_IDLE_THRESHOLD;
use crate::agent_prompt_wait::ActiveTurnInfo;
use crate::agent_rpc_waiter::{
    compute_update_activity_label, extract_param_session_id, extract_turn_finish_info,
};
use crate::agent_turn_state::{
    ActiveTurnState, SuppressedTurnFinish, is_scheduled_prompt_id, rearm_label_for_notification,
};

/// Result of applying a parsed outbound ACP stdout JSON-RPC value to [`TurnWorldState`].
#[derive(Debug, Default)]
pub(crate) struct TurnStdoutOutcome {
    pub(crate) finished_sid: Option<String>,
    pub(crate) finished_info: Option<SuppressedTurnFinish>,
    pub(crate) rearmed_sid: Option<String>,
    pub(crate) late_replied_sid: Option<(String, bool)>,
    pub(crate) loading_sid: Option<String>,
    pub(crate) clear_pending_sids: Vec<String>,
    pub(crate) notify_idle: bool,
    pub(crate) snapshot_changed: bool,
}

/// Pure, lock-free coordinator for active prompt turns, steer/dispatch reservations, and
/// in-flight `session/load` replays.
#[derive(Default)]
pub(crate) struct TurnWorldState {
    pub(crate) turns: ActiveTurnState,
    pub(crate) loads: SessionLoadState,
}

impl TurnWorldState {
    #[must_use]
    pub(crate) fn active_turns_snapshot(&self) -> Vec<ActiveTurnInfo> {
        self.turns
            .entries
            .iter()
            .map(|(session_id, entry)| ActiveTurnInfo {
                session_id: session_id.clone(),
                label: entry.label.clone(),
                started_at: entry.started_at,
            })
            .collect()
    }

    #[must_use]
    pub(crate) fn has_active_turn(&self, session_id: &str) -> bool {
        self.turns.entries.contains_key(session_id)
    }

    #[must_use]
    pub(crate) fn has_unreplied_prompt(&self, session_id: &str) -> bool {
        self.turns.has_unreplied_prompt(session_id)
    }

    #[must_use]
    pub(crate) fn has_in_flight_prompts(&self, session_id: &str) -> bool {
        self.turns
            .entries
            .get(session_id)
            .is_some_and(|e| !e.prompt_ids.is_empty())
    }

    #[must_use]
    pub(crate) fn last_activity(&self, session_id: &str) -> Option<Instant> {
        self.turns.entries.get(session_id).map(|e| e.last_activity)
    }

    #[must_use]
    pub(crate) const fn reset_gen(&self) -> u64 {
        self.turns.reset_gen
    }

    pub(crate) fn is_loading_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.loads.is_loading_at(session_id, now)
    }

    pub(crate) fn has_active_load_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.loads
            .has_active_load_at(session_id, STALE_LOAD_IDLE_THRESHOLD, now)
    }

    /// Starts a steer or dispatch reservation; returns `(reset_gen, became_active, snapshot_changed)`.
    pub(crate) fn begin_transition(&mut self, sid: &str, is_steer: bool) -> (u64, bool, bool) {
        let label = if is_steer {
            "Steering…"
        } else {
            "Thinking…"
        };
        let (entry, inserted, changed) = self.turns.upsert_entry(sid, label);
        entry.steer_pending = entry.steer_pending.saturating_add(1);
        (self.turns.reset_gen, inserted, changed)
    }

    /// Atomically reserves a native steer guard iff `sid` currently has an in-flight prompt.
    /// Returns `Ok((reset_gen, snapshot_changed))`, `Err(true)` if transitioning, or `Err(false)` if idle.
    pub(crate) fn try_begin_active_steer(&mut self, sid: &str) -> Result<(u64, bool), bool> {
        let Some(entry) = self.turns.entries.get_mut(sid) else {
            return Err(false);
        };
        if entry.prompt_ids.is_empty() {
            return Err(true);
        }
        let changed = entry.touch("Steering…");
        entry.steer_pending = entry.steer_pending.saturating_add(1);
        Ok((self.turns.reset_gen, changed))
    }

    /// Atomically reserves `sid` iff no turn or reservation is active on it.
    pub(crate) fn try_begin_dispatch_reservation(&mut self, sid: &str) -> Option<u64> {
        if self.turns.entries.contains_key(sid) {
            return None;
        }
        let (entry, _, _) = self.turns.upsert_entry(sid, "Thinking…");
        entry.steer_pending = 1;
        Some(self.turns.reset_gen)
    }

    pub(crate) fn set_suppressed_finish(
        &mut self,
        sid: &str,
        guard_gen: u64,
        finish: Option<SuppressedTurnFinish>,
    ) {
        if self.turns.reset_gen == guard_gen
            && let Some(entry) = self.turns.entries.get_mut(sid)
        {
            entry.suppressed_finish = finish;
        }
    }

    /// Decrements a guard's `steer_pending`; returns `(removed, deferred_finish)` when the guard
    /// generation still matches, or `None` if stale.
    pub(crate) fn end_steer_transition(
        &mut self,
        sid: &str,
        guard_gen: u64,
    ) -> Option<(bool, Option<SuppressedTurnFinish>)> {
        if self.turns.reset_gen != guard_gen {
            return None;
        }
        let remove = self.turns.entries.get_mut(sid).is_some_and(|e| {
            e.steer_pending = e.steer_pending.saturating_sub(1);
            e.prompt_ids.is_empty() && e.steer_pending == 0
        });
        let finish = if remove {
            self.turns
                .entries
                .remove(sid)
                .and_then(|e| e.suppressed_finish)
        } else {
            None
        };
        Some((remove, finish))
    }

    /// Removes `id` from `session_id`; returns `(became_empty, snapshot_changed)`.
    pub(crate) fn unregister_pending_prompt(
        &mut self,
        session_id: &str,
        id: &Value,
    ) -> (bool, bool) {
        self.turns.remove_prompt(session_id, id)
    }

    pub(crate) fn unregister_loading_session(&mut self, session_id: &str, id: &Value) {
        self.loads.unregister(session_id, id);
    }

    /// Observes a parsed inbound ACP request value; returns `(snapshot_changed, notify_idle)`.
    pub(crate) fn observe_stdin_value(&mut self, value: &Value, now: Instant) -> (bool, bool) {
        let (Some(method), Some(sid)) = (
            value.get("method").and_then(Value::as_str),
            extract_param_session_id(value),
        ) else {
            return (false, false);
        };
        let req_id = value.get("id").filter(|v| !v.is_null()).cloned();
        match (method, req_id) {
            ("session/load", Some(id)) => {
                self.loads.record_load_at(sid, id, now);
                (false, false)
            }
            ("session/prompt" | "session/compact", req_id) => {
                self.loads
                    .clear_stale_session_at(sid, STALE_LOAD_IDLE_THRESHOLD, now);
                if let Some(id) = req_id {
                    let label = match method {
                        "session/compact" => "Compacting context…",
                        _ => "Thinking…",
                    };
                    if method == "session/prompt" {
                        self.turns.record_unreplied_prompt(sid, id.clone());
                    }
                    let (entry, _, changed) = self.turns.upsert_entry(sid, label);
                    entry.push_id(id);
                    entry.suppressed_finish = None;
                    return (changed, false);
                }
                (false, false)
            }
            ("_session/steering", _) => (
                self.turns
                    .entries
                    .get_mut(sid)
                    .is_some_and(|e| e.touch("Steering…")),
                false,
            ),
            ("session/cancel", _) => {
                self.turns.clear_unreplied_prompts(sid);
                (
                    self.turns
                        .entries
                        .get_mut(sid)
                        .is_some_and(|e| e.label != "Steering…" && e.touch("Stopping…")),
                    false,
                )
            }
            ("session/close", _) => {
                self.loads.remove_session(sid);
                self.turns.clear_unreplied_prompts(sid);
                let mut had_prompts = false;
                let remove = self.turns.entries.get_mut(sid).is_some_and(|e| {
                    had_prompts = !e.prompt_ids.is_empty();
                    e.prompt_ids.clear();
                    e.steer_pending == 0
                });
                if remove {
                    self.turns.entries.remove(sid);
                }
                (remove, had_prompts || remove)
            }
            _ => (false, false),
        }
    }

    /// Records a `session/load` iff `sid` currently has no active turn or unreplied prompt.
    pub(crate) fn try_record_load_if_idle(&mut self, sid: &str, id: Value, now: Instant) -> bool {
        if self.turns.entries.contains_key(sid) || self.turns.has_unreplied_prompt(sid) {
            return false;
        }
        self.loads.record_load_at(sid, id, now);
        true
    }

    /// Observes a parsed outbound ACP stdout JSON-RPC value across `loads` and `turns`.
    pub(crate) fn observe_stdout_value(
        &mut self,
        value: &Value,
        is_loading_hint: bool,
        now: Instant,
    ) -> TurnStdoutOutcome {
        let track_turns = !self.turns.entries.is_empty() || self.turns.has_any_unreplied_prompts();
        let has_loading = self.loads.has_any();
        if !track_turns && !has_loading {
            return TurnStdoutOutcome::default();
        }
        let method = value
            .get("method")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty());
        let loading_sid = (has_loading && method == Some("session/update"))
            .then(|| extract_param_session_id(value))
            .flatten()
            .filter(|sid| self.loads.note_replay_update_at(sid, now))
            .map(str::to_owned);
        let has_result_or_err =
            value.get("result").is_some() || value.get("error").is_some_and(|e| !e.is_null());
        if has_loading
            && method.is_none()
            && has_result_or_err
            && let Some(resp_id) = value.get("id")
        {
            self.loads.complete_by_response_id_at(resp_id, now);
        }
        if !track_turns {
            return TurnStdoutOutcome {
                loading_sid,
                ..TurnStdoutOutcome::default()
            };
        }
        if let Some(m) = method {
            let (snapshot_changed, rearmed_sid) = self.observe_stdout_notification(
                m,
                value,
                is_loading_hint || loading_sid.is_some(),
                now,
            );
            return TurnStdoutOutcome {
                rearmed_sid,
                loading_sid,
                snapshot_changed,
                ..TurnStdoutOutcome::default()
            };
        }
        let Some(resp_id) = value.get("id").filter(|_| has_result_or_err) else {
            return TurnStdoutOutcome {
                loading_sid,
                ..TurnStdoutOutcome::default()
            };
        };
        let suppress_push = is_scheduled_prompt_id(Some(resp_id));
        let finish_meta = crate::turn_telemetry::TurnFinishMeta::from_rpc_frame(value);
        let finish_info = extract_turn_finish_info(value).map(|(reason, is_error)| {
            SuppressedTurnFinish::new(reason, is_error, suppress_push).with_finish_meta(finish_meta)
        });
        let complete = self.turns.complete_prompt(resp_id, finish_info.as_ref());
        let snapshot_changed = complete.finished_sid.is_some();
        TurnStdoutOutcome {
            finished_info: complete
                .finished_sid
                .is_some()
                .then_some(finish_info)
                .flatten(),
            finished_sid: complete.finished_sid,
            late_replied_sid: complete.late_replied_sid,
            loading_sid,
            clear_pending_sids: complete.clear_sids,
            notify_idle: complete.notify_idle,
            snapshot_changed,
            rearmed_sid: None,
        }
    }

    fn observe_stdout_notification(
        &mut self,
        method: &str,
        value: &Value,
        is_loading: bool,
        now: Instant,
    ) -> (bool, Option<String>) {
        let Some(sid) = extract_param_session_id(value) else {
            return (false, None);
        };
        let Some(entry) = self.turns.entries.get_mut(sid) else {
            if is_loading {
                return (false, None);
            }
            let rearmed = rearm_label_for_notification(method, value)
                .is_some_and(|label| self.turns.rearm_if_unreplied(sid, &label, now));
            return (rearmed, rearmed.then(|| sid.to_owned()));
        };
        entry.last_activity = now;
        let changed = match method {
            "session/update" => value
                .get("params")
                .and_then(|p| p.get("update"))
                .and_then(|u| compute_update_activity_label(u, &entry.label))
                .is_some_and(|next| {
                    let diff = entry.label != next;
                    if diff {
                        entry.label = next;
                    }
                    diff
                }),
            "session/request_permission" | "elicitation/create" | "session/create_elicitation"
                if entry.label != "Waiting for input…" =>
            {
                "Waiting for input…".clone_into(&mut entry.label);
                true
            }
            _ => false,
        };
        (changed, None)
    }

    pub(crate) fn reset(&mut self) -> Vec<String> {
        let interrupted = self.turns.drain_for_reset();
        self.loads.clear();
        interrupted
    }
}

#[cfg(test)]
#[path = "agent_turn_world_tests.rs"]
mod tests;
