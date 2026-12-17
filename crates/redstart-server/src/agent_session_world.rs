//! Pure, lock-free session & turn lifecycle state machine (`AgentSessionWorld`) and immutable
//! point-in-time snapshot (`AgentSessionSnapshot`).
//!
//! All transitions are pure synchronous functions with zero locks and zero `.await` points:
//! side effects (indexer writes, attention broadcasts, push alerts, idle waiter wakeups) are
//! returned as explicit [`SessionWorldEffect`] values and executed by
//! [`crate::agent_session_actor::AgentSessionActor`] strictly outside the single world lock.

use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use tokio::time::Instant as TokioInstant;

use crate::agent_auto_close_state::AutoCloseState;
use crate::agent_frame_security::frame_has_json_escapes;
#[cfg(test)]
use crate::agent_interactive::CreatedSessionEvent;
use crate::agent_interactive::{InteractiveKind, PendingInteractiveState};
use crate::agent_interactive_state::InteractiveState;
use crate::agent_live_empty::LiveEmptyState;
use crate::agent_protocol_world::{AgentProtocolWorld, ProtocolResetOutcome};
pub use crate::agent_session_snapshot::AgentSessionSnapshot;
pub(crate) use crate::agent_session_snapshot::{
    SessionWorldEffect, StdoutWorldOutcome, apply_created_session_event, build_child_reset_effects,
    build_session_snapshot, finish_stdout_bg_cleanup, push_bg_tool_catalog_effect,
    push_live_state_catalog_effect, push_stdin_catalog_effect, push_turn_stdout_effects,
};
use crate::agent_turn_world::TurnWorldState;
use crate::catalog_rev::{CatalogChangeReason, CatalogRevClock};

/// Plain, lock-free session & turn lifecycle world owned exclusively by
/// [`crate::agent_session_actor::AgentSessionActor`].
#[derive(Default)]
pub(crate) struct AgentSessionWorld {
    rev: u64,
    stdin_seq: u64,
    child_gen: u64,
    running: bool,
    catalog_rev: CatalogRevClock,
    pub(crate) live_empty: LiveEmptyState,
    pub(crate) auto_close: AutoCloseState,
    pub(crate) interactive: InteractiveState,
    pub(crate) pending: PendingInteractiveState,
    pub(crate) turns: TurnWorldState,
    pub(crate) protocol: AgentProtocolWorld,
}

impl AgentSessionWorld {
    #[must_use]
    pub(crate) fn snapshot(&self) -> Arc<AgentSessionSnapshot> {
        build_session_snapshot(
            self.rev,
            self.child_gen,
            self.running,
            &self.turns,
            &self.interactive,
            &self.live_empty,
        )
    }

    #[must_use]
    pub(crate) const fn child_gen(&self) -> u64 {
        self.child_gen
    }

    pub(crate) fn bump_rev(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    pub(crate) fn set_catalog_rev(&mut self, clock: CatalogRevClock) {
        self.catalog_rev = clock;
    }

    #[must_use]
    pub(crate) fn bump_catalog_rev(&self) -> u64 {
        self.catalog_rev.bump()
    }

    pub(crate) fn next_stdin_seq(&mut self) -> u64 {
        self.stdin_seq = self.stdin_seq.wrapping_add(1).max(1);
        self.stdin_seq
    }

    /// Sets the running flag; returns `true` if it changed (requiring snapshot publication).
    pub(crate) fn set_running(&mut self, running: bool) -> bool {
        if self.running == running {
            return false;
        }
        self.running = running;
        self.bump_rev();
        true
    }

    /// Atomically resets per-child state (`turns`, `loads`, `live_empty`, `interactive`,
    /// `pending`, `protocol`), bumps `child_gen` and `rev`, and returns `(next_gen, effects,
    /// protocol_reset)` including `EmitChildExited` for both foreground turns and detached
    /// background tools.
    pub(crate) fn reset_for_new_child(
        &mut self,
        now: Instant,
    ) -> (u64, Vec<SessionWorldEffect>, ProtocolResetOutcome) {
        let mut interrupted = self.turns.reset();
        for turn in self.interactive.open_background_turns_at(now) {
            if !interrupted.contains(&turn.session_id) {
                interrupted.push(turn.session_id);
            }
        }
        self.child_gen = self.child_gen.wrapping_add(1);
        self.bump_rev();
        self.live_empty.reset();
        self.interactive.reset();
        let protocol_reset = self.protocol.reset_for_child();
        let effects = build_child_reset_effects(interrupted, self.pending.reset());
        (self.child_gen, effects, protocol_reset)
    }

    fn record_pending(
        &mut self,
        kind: InteractiveKind,
        val: Value,
        effects: &mut Vec<SessionWorldEffect>,
    ) {
        if let Some(sid) = self.pending.record(kind, &val) {
            effects.push(SessionWorldEffect::NotifyAttentionChanged {
                session_id: Some(sid.clone()),
            });
            effects.push(SessionWorldEffect::DispatchInteractivePush {
                kind,
                session_id: sid,
                frame: val,
            });
        }
    }

    fn clear_pending_sid(&mut self, sid: String, effects: &mut Vec<SessionWorldEffect>) {
        if self.pending.clear_session(&sid) {
            effects.push(SessionWorldEffect::NotifyAttentionChanged {
                session_id: Some(sid),
            });
        }
    }

    /// Atomically observes one inbound ACP stdin JSON-RPC line across `live_empty`, `interactive`,
    /// `pending`, and `turns`. Returns `(snapshot_changed, effects)`.
    pub(crate) fn observe_stdin_line(
        &mut self,
        line: &str,
        now: Instant,
    ) -> (bool, Vec<SessionWorldEffect>) {
        if !frame_has_json_escapes(line) && !line.contains("\"method\"") {
            return (false, Vec::new());
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return (false, Vec::new());
        };
        let empty_changed = self.live_empty.observe_stdin_value(&val);
        let (clear_sid, loaded_or_bg_changed) = self.interactive.observe_stdin_value(&val);
        let (turn_changed, notify_idle) = self
            .turns
            .observe_stdin_value(&val, TokioInstant::from_std(now));
        let mut effects = Vec::new();
        if let Some(sid) = clear_sid {
            self.clear_pending_sid(sid, &mut effects);
        }
        if notify_idle {
            effects.push(SessionWorldEffect::NotifyIdle);
        }
        push_stdin_catalog_effect(
            &val,
            turn_changed,
            loaded_or_bg_changed,
            empty_changed,
            &mut effects,
        );
        let changed = empty_changed || loaded_or_bg_changed || turn_changed;
        if changed {
            self.bump_rev();
        }
        (changed, effects)
    }

    #[must_use]
    pub(crate) fn is_load_blocked_at(&mut self, session_id: &str, now: Instant) -> bool {
        self.turns.has_active_turn(session_id)
            || self.turns.has_unreplied_prompt(session_id)
            || self
                .interactive
                .has_open_background_tool_at(session_id, now)
    }

    /// Atomically records an inbound `session/load` iff `session_id` has no active turn, unreplied
    /// prompt, or open background tool.
    pub(crate) fn try_record_load_if_idle(
        &mut self,
        session_id: &str,
        req_id: Value,
        line: &str,
        now: Instant,
    ) -> (bool, bool, Vec<SessionWorldEffect>) {
        if self.is_load_blocked_at(session_id, now)
            || !self
                .turns
                .try_record_load_if_idle(session_id, req_id, TokioInstant::from_std(now))
        {
            return (false, false, Vec::new());
        }
        let (changed, effects) = self.observe_stdin_line(line, now);
        (true, changed, effects)
    }

    fn observe_stdout_method(
        &mut self,
        method: &str,
        val: &Value,
        is_loading: bool,
        now: Instant,
        effects: &mut Vec<SessionWorldEffect>,
    ) -> bool {
        match method {
            "elicitation/create" | "session/create_elicitation" => {
                self.record_pending(InteractiveKind::Elicitation, val.clone(), effects);
                false
            }
            "session/request_permission" => {
                self.record_pending(InteractiveKind::Permission, val.clone(), effects);
                false
            }
            "elicitation/complete" => {
                if let Some(eid) = val
                    .get("params")
                    .and_then(|p| p.get("elicitationId"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    && let Some(sid) = self.pending.remove_by_elicitation_id(eid)
                {
                    effects.push(SessionWorldEffect::NotifyAttentionChanged {
                        session_id: Some(sid),
                    });
                }
                false
            }
            "session/update" if !is_loading => {
                let sid = crate::agent_rpc_waiter::extract_param_session_id(val);
                let has_prompt = sid.is_some_and(|s| {
                    self.turns.has_unreplied_prompt(s) || self.turns.has_in_flight_prompts(s)
                });
                if !self
                    .interactive
                    .observe_background_tool_update(val, has_prompt, now)
                {
                    return false;
                }
                if let Some(sid) = sid {
                    let still_active = self.turns.has_active_turn(sid)
                        || self.interactive.has_open_background_tool_at(sid, now);
                    push_bg_tool_catalog_effect(
                        val,
                        still_active,
                        self.interactive.is_loaded(sid),
                        effects,
                    );
                }
                true
            }
            _ => false,
        }
    }

    fn push_turn_finished_catalog(&self, sid: &str, effects: &mut Vec<SessionWorldEffect>) {
        let live_state = self.interactive.is_loaded(sid).then_some("live_local");
        push_live_state_catalog_effect(
            CatalogChangeReason::TurnFinished,
            sid.to_owned(),
            live_state,
            effects,
        );
    }

    /// Atomically observes one outbound ACP stdout JSON-RPC frame across `turns`, `loads`,
    /// `live_empty`, `interactive`, `pending`, and `auto_close` in a single transaction.
    #[cfg(test)]
    pub(crate) fn observe_stdout_line(
        &mut self,
        line: &str,
        is_loading_hint: bool,
        now: Instant,
    ) -> StdoutWorldOutcome {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return StdoutWorldOutcome::default();
        };
        self.observe_stdout_value(&val, is_loading_hint, now)
    }

    /// Pre-parsed variant of [`Self::observe_stdout_line`] used by single-lock stdout dispatch.
    pub(crate) fn observe_stdout_value(
        &mut self,
        val: &Value,
        is_loading_hint: bool,
        now: Instant,
    ) -> StdoutWorldOutcome {
        let mut effects = Vec::new();
        let turn_out =
            self.turns
                .observe_stdout_value(val, is_loading_hint, TokioInstant::from_std(now));
        let finished_clear_all = push_turn_stdout_effects(
            turn_out.finished_sid.as_deref(),
            turn_out.finished_info,
            turn_out.rearmed_sid,
            turn_out.notify_idle,
            &self.interactive,
            &mut effects,
        );
        for sid in turn_out.clear_pending_sids {
            self.clear_pending_sid(sid, &mut effects);
        }

        let is_loading = is_loading_hint || turn_out.loading_sid.is_some();
        let empty_changed = self.live_empty.observe_stdout_value(val);
        let mut changed = empty_changed || turn_out.snapshot_changed;

        let created = if let Some(method) = val
            .get("method")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
        {
            if self.observe_stdout_method(method, val, is_loading, now, &mut effects) {
                changed = true;
            }
            None
        } else if let Some(resp_id) = val.get("id") {
            let turns = &self.turns;
            let outcome = self
                .interactive
                .observe_stdout_response_with(resp_id, val, |s| turns.has_unreplied_prompt(s));
            if outcome.membership_changed {
                changed = true;
            }
            if let Some((ev, sid, is_native_new)) = outcome.created {
                apply_created_session_event(
                    &ev,
                    now,
                    &mut self.auto_close,
                    &self.live_empty,
                    &mut effects,
                );
                changed |= self.interactive.mark_loaded(&sid, is_native_new);
                Some(ev)
            } else {
                if let Some(sid) = outcome.loaded_sid {
                    push_live_state_catalog_effect(
                        CatalogChangeReason::SessionLoaded,
                        sid,
                        Some("live_local"),
                        &mut effects,
                    );
                }
                if let Some(sid) = outcome.evicted_sid {
                    self.turns.turns.clear_unreplied_prompts(&sid);
                }
                if let Some(sid) = outcome.clear_pending_sid {
                    self.clear_pending_sid(sid, &mut effects);
                }
                None
            }
        } else {
            None
        };
        #[cfg(not(test))]
        let _ = created;
        changed |= finish_stdout_bg_cleanup(
            turn_out.late_replied_sid,
            turn_out.finished_sid.as_deref(),
            finished_clear_all,
            now,
            &self.turns,
            &mut self.interactive,
            &mut effects,
        );
        if changed {
            self.bump_rev();
        }
        StdoutWorldOutcome {
            #[cfg(test)]
            created,
            finished_session_id: turn_out.finished_sid,
            loading_session_id: turn_out.loading_sid,
            snapshot_changed: changed,
            effects,
        }
    }

    pub(crate) fn note_user_session_created(&mut self, session_id: &str, now: Instant) -> bool {
        let changed = self.live_empty.mark_user_created(session_id);
        self.auto_close.note_session_created_at(session_id, now);
        if changed {
            self.bump_rev();
        }
        changed
    }

    /// Atomically verifies turn generation, zero active turns/loads/pending-prompts/bg-tools,
    /// auto-close/hibernation authorization, and records `session/close` across the whole world.
    pub(crate) fn try_authorize_and_record_idle_close(
        &mut self,
        expected_turn_gen: Option<u64>,
        session_id: &str,
        close_req: &str,
        hibernation_clients: Option<bool>,
        now: Instant,
    ) -> (bool, bool, Vec<SessionWorldEffect>) {
        if expected_turn_gen.is_some_and(|g| self.turns.reset_gen() != g)
            || self.turns.has_active_turn(session_id)
            || self
                .turns
                .is_loading_at(session_id, TokioInstant::from_std(now))
            || !self.is_idle_closeable_at(session_id, now)
        {
            return (false, false, Vec::new());
        }
        let allowed = match hibernation_clients {
            Some(has_clients) => {
                self.auto_close
                    .try_authorize_hibernation_at(session_id, has_clients, true, now)
            }
            None => {
                !self.auto_close.is_protected(session_id)
                    && !self.live_empty.is_user_live_empty(session_id)
            }
        };
        if !allowed {
            return (false, false, Vec::new());
        }
        let (changed, effects) = self.observe_stdin_line(close_req, now);
        (true, changed, effects)
    }

    pub(crate) fn unregister_pending_prompt(
        &mut self,
        session_id: &str,
        id: &Value,
    ) -> (bool, Vec<SessionWorldEffect>) {
        let (became_empty, removed) = self.turns.unregister_pending_prompt(session_id, id);
        self.interactive.unregister_pending_prompt(session_id, id);
        let mut effects = Vec::new();
        if became_empty {
            self.clear_pending_sid(session_id.to_owned(), &mut effects);
            self.push_turn_finished_catalog(session_id, &mut effects);
            effects.push(SessionWorldEffect::NotifyIdle);
        }
        if removed {
            self.bump_rev();
        }
        (removed, effects)
    }

    pub(crate) fn unregister_loading_session(&mut self, session_id: &str, id: &Value) {
        self.turns.unregister_loading_session(session_id, id);
        self.interactive.unregister_pending_load(session_id, id);
    }

    pub(crate) fn end_steer_transition(
        &mut self,
        sid: &str,
        guard_gen: u64,
    ) -> (bool, Vec<SessionWorldEffect>) {
        let Some((removed, deferred_finish)) = self.turns.end_steer_transition(sid, guard_gen)
        else {
            return (false, Vec::new());
        };
        let mut effects = Vec::new();
        if removed {
            if let Some(finish) = deferred_finish {
                effects.push(SessionWorldEffect::EmitTurnFinished {
                    session_id: sid.to_owned(),
                    finish: Box::new(finish),
                });
            }
            self.push_turn_finished_catalog(sid, &mut effects);
            self.clear_pending_sid(sid.to_owned(), &mut effects);
            self.bump_rev();
        }
        effects.push(SessionWorldEffect::NotifyIdle);
        (removed, effects)
    }

    #[must_use]
    pub(crate) fn is_idle_closeable_at(&mut self, session_id: &str, now: Instant) -> bool {
        !self.pending.has_for_session(session_id)
            && self
                .interactive
                .is_idle_closeable_without_pending(session_id, now)
    }
}

#[cfg(test)]
#[path = "agent_session_world_tests.rs"]
mod tests;
