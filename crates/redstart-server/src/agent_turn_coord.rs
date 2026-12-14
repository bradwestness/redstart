//! Zero-lock turn & steer coordination facade (`ActiveTurnTracker`, `SteerTransitionGuard`)
//! backed directly by [`crate::agent_session_actor::AgentSessionActor`].

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

pub use crate::agent_prompt_wait::ActiveTurnInfo;
use crate::agent_rpc_waiter::PreemptRx;
use crate::agent_session_actor::AgentSessionActor;
use crate::agent_session_snapshot::push_live_state_catalog_effect;
pub(crate) use crate::agent_turn_state::SteerFinishHandle;
use crate::agent_turn_state::SuppressedTurnFinish;
use crate::catalog_rev::CatalogChangeReason;
#[cfg(test)]
use crate::indexer_queue::IndexerSlot;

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
    sessions: AgentSessionActor,
    session_id: String,
    reset_gen: u64,
}

impl SteerTransitionGuard {
    pub(crate) fn clear_suppressed_finish(&self) {
        self.sessions
            .turns()
            .set_suppressed_finish(&self.session_id, self.reset_gen, None);
    }

    pub(crate) fn set_suppressed_finish(&self, reason: &str, is_error: bool) {
        self.sessions.turns().set_suppressed_finish(
            &self.session_id,
            self.reset_gen,
            Some(SuppressedTurnFinish::new(
                reason.to_owned(),
                is_error,
                false,
            )),
        );
    }

    pub(crate) fn finish_handle(&self) -> SteerFinishHandle {
        SteerFinishHandle::new(
            self.sessions.clone(),
            self.session_id.clone(),
            self.reset_gen,
        )
    }
}

impl Drop for SteerTransitionGuard {
    fn drop(&mut self) {
        self.sessions
            .turns()
            .end_steer_transition(&self.session_id, self.reset_gen);
    }
}

/// Zero-lock facade over [`AgentSessionActor`] providing steer guards and prompt-idle waits.
#[derive(Clone, Default)]
pub(crate) struct ActiveTurnTracker {
    sessions: AgentSessionActor,
}

impl ActiveTurnTracker {
    #[must_use]
    pub(crate) fn from_actor(sessions: AgentSessionActor) -> Self {
        Self { sessions }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_deps(indexer_tx: IndexerSlot, sessions: AgentSessionActor) -> Self {
        Self {
            sessions: sessions.with_indexer_slot(indexer_tx),
        }
    }

    fn make_guard(&self, session_id: &str, reset_gen: u64) -> SteerTransitionGuard {
        SteerTransitionGuard {
            sessions: self.sessions.clone(),
            session_id: session_id.to_owned(),
            reset_gen,
        }
    }

    pub(crate) fn begin_transition(&self, sid: &str, is_steer: bool) -> SteerTransitionGuard {
        let (reset_gen, effects) = self.sessions.mutate_with_effects(|w| {
            let (g, became_active, changed) = w.turns.begin_transition(sid, is_steer);
            if changed {
                w.bump_rev();
            }
            let mut effs = Vec::new();
            if became_active {
                push_live_state_catalog_effect(
                    CatalogChangeReason::TurnStarted,
                    sid.to_owned(),
                    Some("active_turn"),
                    &mut effs,
                );
            }
            (g, changed, effs)
        });
        let _ = self.sessions.apply_effects(effects);
        self.make_guard(sid, reset_gen)
    }

    /// Atomically acquires a steer guard iff `sid` currently has an in-flight prompt on the child,
    /// distinguishing a reservation-only transition from a truly idle session under the same lock.
    pub(crate) fn try_begin_active_steer(&self, sid: &str) -> ActiveSteerAttempt {
        match self
            .sessions
            .mutate(|w| match w.turns.try_begin_active_steer(sid) {
                Ok((g, changed)) => {
                    if changed {
                        w.bump_rev();
                    }
                    (Ok(g), changed)
                }
                Err(transitioning) => (Err(transitioning), false),
            }) {
            Ok(reset_gen) => ActiveSteerAttempt::InFlight(self.make_guard(sid, reset_gen)),
            Err(true) => ActiveSteerAttempt::Transitioning,
            Err(false) => ActiveSteerAttempt::Idle,
        }
    }

    /// Atomically reserves `sid` if and only if no turn or reservation is active on it.
    pub(crate) fn try_begin_dispatch_reservation(&self, sid: &str) -> Option<SteerTransitionGuard> {
        let (reset_gen, effects) = self.sessions.mutate_with_effects(|w| {
            if let Some(g) = w.turns.try_begin_dispatch_reservation(sid) {
                w.bump_rev();
                let mut effs = Vec::new();
                push_live_state_catalog_effect(
                    CatalogChangeReason::TurnStarted,
                    sid.to_owned(),
                    Some("active_turn"),
                    &mut effs,
                );
                (Some(g), true, effs)
            } else {
                (None, false, Vec::new())
            }
        });
        let reset_gen = reset_gen?;
        let _ = self.sessions.apply_effects(effects);
        Some(self.make_guard(sid, reset_gen))
    }

    pub(crate) async fn wait_for_prompts_idle(
        &self,
        session_id: &str,
        gen_rx: &mut watch::Receiver<u64>,
        start_gen: u64,
        preempt_rx: &mut PreemptRx,
        my_preempt_gen: u64,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if *gen_rx.borrow() != start_gen || preempt_rx.borrow().generation != my_preempt_gen {
                return false;
            }
            let notified = self.sessions.idle_notify().notified();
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
                _ = preempt_rx.changed() => if preempt_rx.borrow().generation != my_preempt_gen { return false; },
            }
        }
    }

    pub(crate) fn set_suppressed_finish(
        &self,
        sid: &str,
        guard_gen: u64,
        finish: Option<SuppressedTurnFinish>,
    ) {
        self.sessions
            .lock_world()
            .turns
            .set_suppressed_finish(sid, guard_gen, finish);
    }

    pub(crate) fn end_steer_transition(&self, sid: &str, guard_gen: u64) {
        let ((), effects) = self.sessions.mutate_with_effects(|w| {
            let (changed, effs) = w.end_steer_transition(sid, guard_gen);
            ((), changed, effs)
        });
        let _ = self.sessions.apply_effects(effects);
    }

    pub(crate) fn unregister_pending_prompt(&self, session_id: &str, id: &serde_json::Value) {
        let ((), effects) = self.sessions.mutate_with_effects(|w| {
            let (changed, effs) = w.unregister_pending_prompt(session_id, id);
            ((), changed, effs)
        });
        let _ = self.sessions.apply_effects(effects);
    }

    pub(crate) fn unregister_loading_session(&self, session_id: &str, id: &serde_json::Value) {
        self.sessions
            .lock_world()
            .unregister_loading_session(session_id, id);
    }

    #[must_use]
    pub(crate) fn is_loading_session(&self, session_id: &str) -> bool {
        self.sessions
            .lock_world()
            .turns
            .is_loading_at(session_id, Instant::now())
    }

    #[must_use]
    pub(crate) fn has_active_load(&self, session_id: &str) -> bool {
        self.sessions
            .lock_world()
            .turns
            .has_active_load_at(session_id, Instant::now())
    }

    #[must_use]
    pub(crate) fn has_active_turn(&self, session_id: &str) -> bool {
        self.sessions.lock_world().turns.has_active_turn(session_id)
    }

    #[must_use]
    pub(crate) fn has_in_flight_prompts(&self, session_id: &str) -> bool {
        self.sessions
            .lock_world()
            .turns
            .has_in_flight_prompts(session_id)
    }

    #[must_use]
    pub(crate) fn last_activity(&self, session_id: &str) -> Option<Instant> {
        self.sessions.lock_world().turns.last_activity(session_id)
    }

    #[must_use]
    pub(crate) fn current_reset_gen(&self) -> u64 {
        self.sessions.lock_world().turns.reset_gen()
    }

    #[cfg(test)]
    pub(crate) fn observe_stdin_line(&self, line: &str) {
        self.sessions.observe_stdin_line(line);
    }

    #[cfg(test)]
    pub(crate) fn observe_stdout_line(&self, line: &str) -> (Option<String>, Option<String>) {
        let out = self.sessions.observe_stdout_line(line, false);
        (out.finished_session_id, out.loading_session_id)
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> Vec<ActiveTurnInfo> {
        self.sessions.lock_world().turns.active_turns_snapshot()
    }

    #[cfg(test)]
    pub(crate) fn try_commit_close_if_idle(
        &self,
        expected_gen: u64,
        sid: &str,
        commit: impl FnOnce() -> bool,
    ) -> bool {
        let now = std::time::Instant::now();
        let allowed = {
            let mut w = self.sessions.lock_world();
            w.turns.reset_gen() == expected_gen
                && !w.turns.has_active_turn(sid)
                && !w.turns.is_loading_at(sid, Instant::from_std(now))
                && w.is_idle_closeable_at(sid, now)
        };
        allowed && commit()
    }

    #[cfg(test)]
    pub(crate) fn reset(&self) {
        let now = std::time::Instant::now();
        let effects = self.sessions.mutate(|w| {
            let mut interrupted = w.turns.reset();
            for turn in w.interactive.open_background_turns_at(now) {
                if !interrupted.contains(&turn.session_id) {
                    interrupted.push(turn.session_id);
                }
            }
            let mut effs = Vec::new();
            if !interrupted.is_empty() {
                effs.push(
                    crate::agent_session_snapshot::SessionWorldEffect::EmitChildExited {
                        session_ids: interrupted,
                    },
                );
            }
            effs.push(crate::agent_session_snapshot::SessionWorldEffect::NotifyIdle);
            w.bump_rev();
            (effs, true)
        });
        let _ = self.sessions.apply_effects(effects);
    }
}
