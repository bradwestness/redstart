//! Single-flight idle-session auto-close coordinator and RAII open/bg-create guards.
//!
//! Pure state transitions live in [`crate::agent_auto_close_state::AutoCloseState`], which is
//! embedded directly inside [`crate::agent_session_world::AgentSessionWorld`] in production and
//! wrapped by [`AutoCloseCoordinator`] for standalone unit tests.

#[cfg(test)]
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::agent::AgentHandle;
#[cfg(test)]
use crate::agent_auto_close_state::{AutoCloseState, CREATED_GRACE, MAX_SUPERSEDED_KEEPS};
use crate::agent_session_actor::AgentSessionActor;
use crate::db::ServerDb;

/// Resolves `(agent_id, session_id)` for auto-close after `POST /api/state`.
/// Always prefers the request's own `req_agent_id` over `committed_agent_id` so a concurrent
/// state update for another agent can never redirect auto-close across agents.
#[must_use]
pub(crate) fn resolve_state_update_target<'a>(
    req_agent_id: Option<&'a str>,
    req_session_id: Option<&'a str>,
    committed_agent_id: Option<&'a str>,
) -> Option<(&'a str, &'a str)> {
    let sid = req_session_id.map(str::trim).filter(|s| !s.is_empty())?;
    let aid = req_agent_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| committed_agent_id.map(str::trim).filter(|s| !s.is_empty()))?;
    Some((aid, sid))
}

#[derive(Clone)]
enum GuardBackend {
    Actor(AgentSessionActor),
    #[cfg(test)]
    Standalone(AutoCloseCoordinator),
}

impl GuardBackend {
    fn unpin_open_on_drop(&self, sid: &str, open_seq: u64) -> bool {
        match self {
            Self::Actor(actor) => actor
                .lock_world()
                .auto_close
                .unpin_open_on_drop(sid, open_seq),
            #[cfg(test)]
            Self::Standalone(coord) => coord.lock().unpin_open_on_drop(sid, open_seq),
        }
    }

    fn unpin_bg_create_on_drop(&self, req_id: &str, waiter_id: u64, reserved: bool) -> bool {
        match self {
            Self::Actor(actor) => actor
                .lock_world()
                .auto_close
                .unpin_bg_create_on_drop(req_id, waiter_id, reserved),
            #[cfg(test)]
            Self::Standalone(coord) => coord
                .lock()
                .unpin_bg_create_on_drop(req_id, waiter_id, reserved),
        }
    }

    fn try_finish_or_next(&self, handled_seq: u64) -> Option<(String, u64, Option<ServerDb>)> {
        match self {
            Self::Actor(actor) => actor
                .lock_world()
                .auto_close
                .try_finish_or_next(handled_seq),
            #[cfg(test)]
            Self::Standalone(coord) => coord.lock().try_finish_or_next(handled_seq),
        }
    }

    fn clear_running(&self) {
        match self {
            Self::Actor(actor) => actor.lock_world().auto_close.clear_running(),
            #[cfg(test)]
            Self::Standalone(coord) => coord.lock().clear_running(),
        }
    }
}

/// Zero-lock view exposing auto-close pin and single-flight sweep operations over
/// [`AgentSessionActor`].
pub(crate) struct AutoCloseView<'a>(&'a AgentSessionActor);

impl<'a> AutoCloseView<'a> {
    pub(crate) fn new(actor: &'a AgentSessionActor) -> Self {
        Self(actor)
    }

    pub(crate) fn begin_session_open(
        &self,
        agent: Option<AgentHandle>,
        session_id: &str,
    ) -> SessionOpenGuard {
        let sid = session_id.trim();
        if sid.is_empty() {
            return SessionOpenGuard::for_actor(self.0.clone(), None, None, 0);
        }
        let open_seq = self
            .0
            .lock_world()
            .auto_close
            .begin_session_open_at(sid, Instant::now());
        SessionOpenGuard::for_actor(self.0.clone(), agent, Some(sid.to_owned()), open_seq)
    }

    pub(crate) fn finish_session_open(
        &self,
        mut guard: SessionOpenGuard,
        should_sweep: bool,
        can_sweep: bool,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        let (sid, open_seq) = guard.disarm_for_finish();
        self.0
            .lock_world()
            .auto_close
            .finish_session_open(sid, open_seq, should_sweep, can_sweep, db)
            .then(|| AutoCloseRunningGuard::for_actor(self.0.clone()))
    }

    pub(crate) fn begin_bg_session_create(
        &self,
        agent: Option<AgentHandle>,
        req_id: &str,
    ) -> BgSessionCreateGuard {
        let req_id = req_id.trim();
        if req_id.is_empty() {
            return BgSessionCreateGuard::for_actor(self.0.clone(), None, None, 0);
        }
        let waiter_id = self
            .0
            .lock_world()
            .auto_close
            .begin_bg_session_create(req_id);
        BgSessionCreateGuard::for_actor(self.0.clone(), agent, Some(req_id.to_owned()), waiter_id)
    }

    pub(crate) fn request_sweep(
        &self,
        keep_session_id: &str,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        self.0
            .lock_world()
            .auto_close
            .request_sweep_at(keep_session_id, db, Instant::now())
            .then(|| AutoCloseRunningGuard::for_actor(self.0.clone()))
    }

    pub(crate) fn request_resweep_current(&self) -> Option<AutoCloseRunningGuard> {
        self.0
            .lock_world()
            .auto_close
            .request_resweep_current()
            .then(|| AutoCloseRunningGuard::for_actor(self.0.clone()))
    }

    pub(crate) fn snapshot_for_sweep_pass(&self) -> Option<(String, u64, Option<ServerDb>)> {
        self.0.lock_world().auto_close.snapshot_for_pass()
    }

    pub(crate) fn is_protected(&self, session_id: &str) -> bool {
        self.0.lock_world().auto_close.is_protected(session_id)
    }

    pub(crate) fn try_authorize_hibernation(
        &self,
        session_id: &str,
        has_connected_clients: bool,
        clear_keep: bool,
    ) -> bool {
        self.0.lock_world().auto_close.try_authorize_hibernation_at(
            session_id,
            has_connected_clients,
            clear_keep,
            Instant::now(),
        )
    }
}

/// RAII guard pinning a session open across `open_session_handler`.
pub struct SessionOpenGuard {
    backend: GuardBackend,
    agent: Option<AgentHandle>,
    pub(crate) session_id: Option<String>,
    pub(crate) open_seq: u64,
}

impl SessionOpenGuard {
    pub(crate) fn for_actor(
        actor: AgentSessionActor,
        agent: Option<AgentHandle>,
        session_id: Option<String>,
        open_seq: u64,
    ) -> Self {
        Self {
            backend: GuardBackend::Actor(actor),
            agent,
            session_id,
            open_seq,
        }
    }

    pub(crate) fn disarm_for_finish(&mut self) -> (Option<String>, u64) {
        self.agent = None;
        (self.session_id.take(), self.open_seq)
    }
}

impl Drop for SessionOpenGuard {
    fn drop(&mut self) {
        let Some(sid) = self.session_id.take() else {
            return;
        };
        let superseded = self.backend.unpin_open_on_drop(&sid, self.open_seq);
        if superseded
            && let Some(agent) = self.agent.take()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            agent.trigger_auto_close_sweep_if_kept();
        }
    }
}

/// RAII guard pinning a background-created (`sched-*`/`delegate-*`) session until reserved.
pub struct BgSessionCreateGuard {
    backend: GuardBackend,
    agent: Option<AgentHandle>,
    req_id: Option<String>,
    waiter_id: u64,
    reserved: bool,
}

impl BgSessionCreateGuard {
    pub(crate) fn for_actor(
        actor: AgentSessionActor,
        agent: Option<AgentHandle>,
        req_id: Option<String>,
        waiter_id: u64,
    ) -> Self {
        Self {
            backend: GuardBackend::Actor(actor),
            agent,
            req_id,
            waiter_id,
            reserved: false,
        }
    }

    /// Marks that `ActiveTurnTracker` now holds the dispatch reservation.
    pub fn mark_reserved(&mut self) {
        self.reserved = true;
    }
}

impl Drop for BgSessionCreateGuard {
    fn drop(&mut self) {
        let Some(req_id) = self.req_id.take() else {
            return;
        };
        let should_resweep =
            self.backend
                .unpin_bg_create_on_drop(&req_id, self.waiter_id, self.reserved);
        if should_resweep
            && let Some(agent) = self.agent.take()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            agent.trigger_auto_close_sweep_if_kept();
        }
    }
}

/// RAII single-flight token ensuring `AutoCloseState::running` is cleared on exit/unwind.
pub(crate) struct AutoCloseRunningGuard {
    backend: GuardBackend,
    active: bool,
}

impl AutoCloseRunningGuard {
    pub(crate) fn for_actor(actor: AgentSessionActor) -> Self {
        Self {
            backend: GuardBackend::Actor(actor),
            active: true,
        }
    }

    /// Atomically returns the next sweep pass if `sweep_seq` advanced, or clears `running`.
    pub(crate) fn try_finish_or_next(
        &mut self,
        handled_seq: u64,
    ) -> Option<(String, u64, Option<ServerDb>)> {
        let next = self.backend.try_finish_or_next(handled_seq);
        if next.is_none() {
            self.active = false;
        }
        next
    }
}

impl Drop for AutoCloseRunningGuard {
    fn drop(&mut self) {
        if self.active {
            self.backend.clear_running();
        }
    }
}

/// Standalone wrapper around [`AutoCloseState`] retained for existing unit tests.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct AutoCloseCoordinator {
    inner: Arc<Mutex<AutoCloseState>>,
}

#[cfg(test)]
impl AutoCloseCoordinator {
    fn lock(&self) -> std::sync::MutexGuard<'_, AutoCloseState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn running_guard(&self) -> AutoCloseRunningGuard {
        AutoCloseRunningGuard {
            backend: GuardBackend::Standalone(self.clone()),
            active: true,
        }
    }

    pub(crate) fn begin_session_open(
        &self,
        agent: Option<AgentHandle>,
        session_id: &str,
    ) -> SessionOpenGuard {
        self.begin_session_open_at(agent, session_id, Instant::now())
    }

    fn begin_session_open_at(
        &self,
        agent: Option<AgentHandle>,
        session_id: &str,
        now: Instant,
    ) -> SessionOpenGuard {
        let sid = session_id.trim();
        if sid.is_empty() {
            return SessionOpenGuard {
                backend: GuardBackend::Standalone(self.clone()),
                agent: None,
                session_id: None,
                open_seq: 0,
            };
        }
        let open_seq = self.lock().begin_session_open_at(sid, now);
        SessionOpenGuard {
            backend: GuardBackend::Standalone(self.clone()),
            agent,
            session_id: Some(sid.to_owned()),
            open_seq,
        }
    }

    pub(crate) fn finish_session_open(
        &self,
        mut guard: SessionOpenGuard,
        should_sweep: bool,
        can_sweep: bool,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        let (sid, open_seq) = guard.disarm_for_finish();
        self.lock()
            .finish_session_open(sid, open_seq, should_sweep, can_sweep, db)
            .then(|| self.running_guard())
    }

    pub(crate) fn begin_bg_session_create(
        &self,
        agent: Option<AgentHandle>,
        req_id: &str,
    ) -> BgSessionCreateGuard {
        let req_id = req_id.trim();
        if req_id.is_empty() {
            return BgSessionCreateGuard {
                backend: GuardBackend::Standalone(self.clone()),
                agent: None,
                req_id: None,
                waiter_id: 0,
                reserved: false,
            };
        }
        let waiter_id = self.lock().begin_bg_session_create(req_id);
        BgSessionCreateGuard {
            backend: GuardBackend::Standalone(self.clone()),
            agent,
            req_id: Some(req_id.to_owned()),
            waiter_id,
            reserved: false,
        }
    }

    pub(crate) fn pin_bg_created_if_waiting(&self, req_id: &str, session_id: &str) -> bool {
        self.lock().pin_bg_created_if_waiting(req_id, session_id)
    }

    pub(crate) fn note_session_created(&self, session_id: &str) {
        self.note_session_created_at(session_id, Instant::now());
    }

    fn note_session_created_at(&self, session_id: &str, now: Instant) {
        self.lock().note_session_created_at(session_id, now);
    }

    pub(crate) fn unpin_bg_create_on_drop(
        &self,
        req_id: &str,
        waiter_id: u64,
        reserved: bool,
    ) -> bool {
        self.lock()
            .unpin_bg_create_on_drop(req_id, waiter_id, reserved)
    }

    pub(crate) fn request_sweep(
        &self,
        keep_session_id: &str,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        self.request_sweep_at(keep_session_id, db, Instant::now())
    }

    fn request_sweep_at(
        &self,
        keep_session_id: &str,
        db: Option<ServerDb>,
        now: Instant,
    ) -> Option<AutoCloseRunningGuard> {
        self.lock()
            .request_sweep_at(keep_session_id, db, now)
            .then(|| self.running_guard())
    }

    pub(crate) fn try_authorize_hibernation(
        &self,
        session_id: &str,
        has_connected_clients: bool,
        clear_keep: bool,
    ) -> bool {
        self.lock().try_authorize_hibernation_at(
            session_id,
            has_connected_clients,
            clear_keep,
            Instant::now(),
        )
    }

    pub(crate) fn snapshot_for_pass(&self) -> Option<(String, u64, Option<ServerDb>)> {
        self.lock().snapshot_for_pass()
    }

    #[must_use]
    pub(crate) fn is_protected(&self, session_id: &str) -> bool {
        self.lock().is_protected(session_id)
    }
}

#[cfg(test)]
#[path = "agent_auto_close_tests.rs"]
mod tests;
