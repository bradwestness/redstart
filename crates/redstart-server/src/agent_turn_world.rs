//! Pure, lock-free turn and `session/load` state machine (`TurnWorldState`) embedded inside
//! [`crate::agent_session_world::AgentSessionWorld`].

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use crate::agent_frame_security::{canonicalize_id_value, rpc_ids_equal};
use crate::agent_load_tracker::{
    MAX_RPC_SESSION_ID_BYTES, STALE_LOAD_IDLE_THRESHOLD, is_valid_rpc_id,
};
use crate::agent_prompt_wait::ActiveTurnInfo;
use crate::agent_rpc_waiter::{
    compute_update_activity_label, extract_param_session_id, extract_turn_finish_info,
};
use crate::agent_turn_state::{ActiveTurnState, SuppressedTurnFinish, is_scheduled_prompt_id};

const MAX_LOADING_SESSIONS: usize = 256;
const MAX_IDS_PER_SESSION: usize = 64;
const LOADING_SESSION_TTL: Duration = Duration::from_secs(120);

struct LoadEntry {
    id: Value,
    inserted_at: Instant,
    last_activity: Option<Instant>,
}

type LoadingSessionMap = HashMap<String, Vec<LoadEntry>>;

/// Pure, lock-free bounded tracker for in-flight `session/load` replays with TTL expiry.
#[derive(Default)]
pub(crate) struct SessionLoadState {
    loading_sessions: LoadingSessionMap,
}

impl SessionLoadState {
    fn prune_expired(&mut self, now: Instant) {
        self.loading_sessions.retain(|_, entries| {
            entries.retain(|e| now.saturating_duration_since(e.inserted_at) < LOADING_SESSION_TTL);
            !entries.is_empty()
        });
    }

    pub(crate) fn record_load_at(&mut self, session_id: &str, id: Value, now: Instant) {
        if session_id.len() > MAX_RPC_SESSION_ID_BYTES || id.is_null() || !is_valid_rpc_id(&id) {
            return;
        }
        let id = canonicalize_id_value(&id).unwrap_or(id);
        self.prune_expired(now);
        if self.loading_sessions.len() >= MAX_LOADING_SESSIONS
            && !self.loading_sessions.contains_key(session_id)
            && let Some(oldest) = self
                .loading_sessions
                .iter()
                .min_by_key(|(_, v)| v.first().map_or(now, |e| e.inserted_at))
                .map(|(k, _)| k.clone())
        {
            self.loading_sessions.remove(&oldest);
        }
        let ids = self
            .loading_sessions
            .entry(session_id.to_owned())
            .or_default();
        if !ids.iter().any(|e| rpc_ids_equal(&e.id, &id)) {
            if ids.len() >= MAX_IDS_PER_SESSION {
                ids.remove(0);
            }
            ids.push(LoadEntry {
                id,
                inserted_at: now,
                last_activity: None,
            });
        }
    }

    pub(crate) fn unregister(&mut self, session_id: &str, id: &Value) {
        if let Some(ids) = self.loading_sessions.get_mut(session_id) {
            ids.retain(|e| !rpc_ids_equal(&e.id, id));
            if ids.is_empty() {
                self.loading_sessions.remove(session_id);
            }
        }
    }

    pub(crate) fn complete_by_response_id_at(&mut self, resp_id: &Value, now: Instant) {
        if resp_id.is_null() {
            return;
        }
        self.prune_expired(now);
        self.loading_sessions.retain(|_, ids| {
            ids.retain(|e| !rpc_ids_equal(&e.id, resp_id));
            !ids.is_empty()
        });
    }

    #[must_use]
    pub(crate) fn has_any(&self) -> bool {
        !self.loading_sessions.is_empty()
    }

    pub(crate) fn is_loading_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.prune_expired(now);
        self.loading_sessions.contains_key(session_id)
    }

    pub(crate) fn note_replay_update_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.prune_expired(now);
        if let Some(entries) = self.loading_sessions.get_mut(session_id) {
            for entry in entries.iter_mut() {
                entry.last_activity = Some(now);
            }
            true
        } else {
            false
        }
    }

    pub(crate) fn has_active_load_at(
        &mut self,
        session_id: &str,
        idle_threshold: Duration,
        now: Instant,
    ) -> bool {
        self.prune_expired(now);
        self.loading_sessions
            .get(session_id)
            .is_some_and(|entries| {
                entries.iter().any(|e| {
                    now.saturating_duration_since(e.last_activity.unwrap_or(e.inserted_at))
                        < idle_threshold
                })
            })
    }

    pub(crate) fn clear_stale_session_at(
        &mut self,
        session_id: &str,
        idle_threshold: Duration,
        now: Instant,
    ) {
        self.prune_expired(now);
        if let Some(entries) = self.loading_sessions.get_mut(session_id) {
            entries.retain(|e| {
                now.saturating_duration_since(e.last_activity.unwrap_or(e.inserted_at))
                    < idle_threshold
            });
            if entries.is_empty() {
                self.loading_sessions.remove(session_id);
            }
        }
    }

    pub(crate) fn remove_session(&mut self, session_id: &str) {
        self.loading_sessions.remove(session_id);
    }

    pub(crate) fn clear(&mut self) {
        self.loading_sessions.clear();
    }
}

/// Result of applying a parsed outbound ACP stdout JSON-RPC value to [`TurnWorldState`].
#[derive(Debug, Default)]
pub(crate) struct TurnStdoutOutcome {
    pub(crate) finished_sid: Option<String>,
    pub(crate) finished_info: Option<SuppressedTurnFinish>,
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
            ("session/cancel", _) => (
                self.turns.entries.get_mut(sid).is_some_and(|e| {
                    if e.label == "Steering…" {
                        false
                    } else {
                        e.touch("Stopping…")
                    }
                }),
                false,
            ),
            ("session/close", _) => {
                self.loads.remove_session(sid);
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

    /// Records a `session/load` iff `sid` currently has no active turn.
    pub(crate) fn try_record_load_if_idle(&mut self, sid: &str, id: Value, now: Instant) -> bool {
        if self.turns.entries.contains_key(sid) {
            return false;
        }
        self.loads.record_load_at(sid, id, now);
        true
    }

    /// Observes a parsed outbound ACP stdout JSON-RPC value across `loads` and `turns`.
    pub(crate) fn observe_stdout_value(
        &mut self,
        value: &Value,
        now: Instant,
    ) -> TurnStdoutOutcome {
        let has_active = !self.turns.entries.is_empty();
        let has_loading = self.loads.has_any();
        if !has_active && !has_loading {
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
        if !has_active {
            return TurnStdoutOutcome {
                loading_sid,
                ..TurnStdoutOutcome::default()
            };
        }
        if let Some(m) = method {
            let snapshot_changed = self.observe_stdout_notification(m, value, now);
            return TurnStdoutOutcome {
                loading_sid,
                snapshot_changed,
                ..TurnStdoutOutcome::default()
            };
        }
        let Some(resp_id) = value.get("id").filter(|_| {
            value.get("result").is_some() || value.get("error").is_some_and(|e| !e.is_null())
        }) else {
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
        let finished_info = if complete.finished_sid.is_some() {
            finish_info
        } else {
            None
        };
        TurnStdoutOutcome {
            finished_sid: complete.finished_sid,
            finished_info,
            loading_sid,
            clear_pending_sids: complete.clear_sids,
            notify_idle: complete.notify_idle,
            snapshot_changed,
        }
    }

    fn observe_stdout_notification(&mut self, method: &str, value: &Value, now: Instant) -> bool {
        let Some(sid) = extract_param_session_id(value) else {
            return false;
        };
        let Some(entry) = self.turns.entries.get_mut(sid) else {
            return false;
        };
        entry.last_activity = now;
        match method {
            "session/update" => {
                if let Some(update) = value.get("params").and_then(|p| p.get("update"))
                    && let Some(next_label) = compute_update_activity_label(update, &entry.label)
                    && entry.label != next_label
                {
                    entry.label = next_label;
                    return true;
                }
                false
            }
            "session/request_permission" | "elicitation/create" | "session/create_elicitation"
                if entry.label != "Waiting for input…" =>
            {
                "Waiting for input…".clone_into(&mut entry.label);
                true
            }
            _ => false,
        }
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
