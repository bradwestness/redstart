//! Single-flight idle-session auto-close coordinator and open-pin guards.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::agent::AgentHandle;
use crate::db::ServerDb;

/// Grace window protecting a newly created `session/new` or `session/fork` session (and recently
/// superseded `keep` sessions) from a slightly delayed `POST /api/state` update for a prior
/// session.
const CREATED_GRACE: Duration = Duration::from_secs(3);

/// Maximum number of recently superseded `keep` session IDs retained to reject delayed
/// `POST /api/state` requests after `opening_pins` empties.
const MAX_SUPERSEDED_KEEPS: usize = 16;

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

#[derive(Default)]
struct AutoCloseState {
    keep: Option<String>,
    keep_seq: u64,
    sweep_seq: u64,
    running: bool,
    db: Option<ServerDb>,
    opening_pins: HashMap<String, usize>,
    pending_created: Option<(String, Instant)>,
    superseded_keeps: VecDeque<(String, Instant)>,
    next_bg_waiter_id: u64,
    bg_create_waiters: HashMap<String, (u64, Option<String>)>,
    bg_pins: HashMap<String, usize>,
}

/// Coordinates single-flight background `session/close` sweeps, monotonic session-keep tracking,
/// and active-open pins so concurrent `/open`, `session/new`, and `/api/state` requests never
/// lose a sweep wakeup or close a newly opened or created session.
#[derive(Clone, Default)]
pub(crate) struct AutoCloseCoordinator {
    inner: Arc<Mutex<AutoCloseState>>,
}

/// RAII guard pinning a session open across `open_session_handler` so concurrent auto-close
/// sweeps cannot close it mid-open, and preventing stale opens from clobbering newer ones.
pub struct SessionOpenGuard {
    coordinator: AutoCloseCoordinator,
    agent: Option<AgentHandle>,
    session_id: Option<String>,
    open_seq: u64,
}

impl Drop for SessionOpenGuard {
    fn drop(&mut self) {
        let Some(sid) = self.session_id.take() else {
            return;
        };
        let superseded = self.coordinator.unpin_on_drop(&sid, self.open_seq);
        if superseded
            && let Some(agent) = self.agent.take()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            agent.trigger_auto_close_sweep_if_kept();
        }
    }
}

/// RAII guard pinning a background-created (`sched-*` / `delegate-*`) session against concurrent
/// auto-close sweeps in the window between `stdout_task` receiving `session/new` and
/// `create_new_agent_session` acquiring its `ActiveTurnTracker` dispatch reservation.
///
/// Separate from `keep`, `keep_seq`, `opening_pins`, and `pending_created` so background session
/// creation never hijacks user `keep`, supersedes `/open`, or blocks `POST /api/state`.
pub struct BgSessionCreateGuard {
    coordinator: AutoCloseCoordinator,
    agent: Option<AgentHandle>,
    req_id: Option<String>,
    waiter_id: u64,
    reserved: bool,
}

impl BgSessionCreateGuard {
    /// Marks that `ActiveTurnTracker` now holds the dispatch reservation for the created session
    /// so dropping the guard releases the temporary background pin without triggering a resweep.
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
            self.coordinator
                .unpin_bg_create_on_drop(&req_id, self.waiter_id, self.reserved);
        if should_resweep
            && let Some(agent) = self.agent.take()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            agent.trigger_auto_close_sweep_if_kept();
        }
    }
}

/// RAII single-flight token guaranteeing `AutoCloseState::running` is cleared even if the
/// background sweep task exits early or is cancelled/unwound.
pub(crate) struct AutoCloseRunningGuard {
    coordinator: AutoCloseCoordinator,
    active: bool,
}

impl AutoCloseRunningGuard {
    fn new(coordinator: AutoCloseCoordinator) -> Self {
        Self {
            coordinator,
            active: true,
        }
    }

    /// Atomically checks whether a newer sweep request arrived since `handled_seq`.
    /// Returns `Some((keep, next_seq, db))` to continue looping, or clears `running = false`
    /// under the same mutex and returns `None` so no concurrent wakeup can be lost.
    pub(crate) fn try_finish_or_next(
        &mut self,
        handled_seq: u64,
    ) -> Option<(String, u64, Option<ServerDb>)> {
        let mut st = self.coordinator.lock();
        if st.sweep_seq != handled_seq
            && let Some(keep) = st.keep.clone()
        {
            return Some((keep, st.sweep_seq, st.db.clone()));
        }
        st.running = false;
        self.active = false;
        None
    }
}

impl Drop for AutoCloseRunningGuard {
    fn drop(&mut self) {
        if self.active {
            self.coordinator.lock().running = false;
        }
    }
}

fn decrement_pin(pins: &mut HashMap<String, usize>, sid: &str) {
    if let Some(count) = pins.get_mut(sid) {
        if *count <= 1 {
            pins.remove(sid);
        } else {
            *count -= 1;
        }
    }
}

fn prune_superseded_keeps(superseded: &mut VecDeque<(String, Instant)>, now: Instant) {
    while superseded
        .front()
        .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= CREATED_GRACE)
    {
        superseded.pop_front();
    }
}

fn record_superseded_keep(
    superseded: &mut VecDeque<(String, Instant)>,
    prev_keep: Option<&str>,
    new_keep: &str,
    now: Instant,
) {
    prune_superseded_keeps(superseded, now);
    superseded.retain(|(s, _)| s != new_keep);
    if let Some(prev) = prev_keep
        && prev != new_keep
    {
        superseded.retain(|(s, _)| s != prev);
        if superseded.len() >= MAX_SUPERSEDED_KEEPS {
            superseded.pop_front();
        }
        superseded.push_back((prev.to_owned(), now));
    }
}

impl AutoCloseCoordinator {
    fn lock(&self) -> std::sync::MutexGuard<'_, AutoCloseState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Marks `session_id` as the newest kept session and pins it against auto-close until
    /// [`Self::finish_session_open`] (or guard drop) releases the pin.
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
                coordinator: self.clone(),
                agent: None,
                session_id: None,
                open_seq: 0,
            };
        }
        let open_seq = {
            let mut st = self.lock();
            let prev = st.keep.clone();
            record_superseded_keep(&mut st.superseded_keeps, prev.as_deref(), sid, now);
            st.pending_created = None;
            st.keep_seq = st.keep_seq.wrapping_add(1);
            st.keep = Some(sid.to_owned());
            *st.opening_pins.entry(sid.to_owned()).or_insert(0) += 1;
            st.keep_seq
        };
        SessionOpenGuard {
            coordinator: self.clone(),
            agent,
            session_id: Some(sid.to_owned()),
            open_seq,
        }
    }

    /// Releases `guard`'s open pin and triggers (or wakes) a sweep:
    /// - If this open is still the newest (`open_seq == keep_seq`), sweeps when `should_sweep`.
    /// - If a newer open or `session/new` already superseded it, preserves the newer `keep`
    ///   and triggers a sweep so the now-unpinned stale session can be closed.
    pub(crate) fn finish_session_open(
        &self,
        mut guard: SessionOpenGuard,
        should_sweep: bool,
        can_sweep: bool,
        db: Option<ServerDb>,
    ) -> Option<AutoCloseRunningGuard> {
        let sid = guard.session_id.take();
        guard.agent = None;
        let open_seq = guard.open_seq;
        let mut st = self.lock();
        if let Some(ref s) = sid {
            decrement_pin(&mut st.opening_pins, s);
        }
        if let Some(d) = db {
            st.db = Some(d);
        }
        if !can_sweep || st.keep.is_none() {
            return None;
        }
        let superseded = open_seq != 0 && open_seq != st.keep_seq;
        if !should_sweep && !superseded {
            return None;
        }
        st.sweep_seq = st.sweep_seq.wrapping_add(1);
        if st.running {
            return None;
        }
        st.running = true;
        Some(AutoCloseRunningGuard::new(self.clone()))
    }

    fn unpin_on_drop(&self, sid: &str, open_seq: u64) -> bool {
        let mut st = self.lock();
        decrement_pin(&mut st.opening_pins, sid);
        open_seq != 0 && open_seq != st.keep_seq && st.keep.is_some()
    }

    /// Registers an active `create_new_agent_session` RPC ID so its resulting session is pinned in
    /// `bg_pins` as soon as `stdout_task` processes the `session/new` response, until the caller
    /// acquires its `ActiveTurnTracker` reservation or the guard drops.
    pub(crate) fn begin_bg_session_create(
        &self,
        agent: Option<AgentHandle>,
        req_id: &str,
    ) -> BgSessionCreateGuard {
        let req_id = req_id.trim();
        if req_id.is_empty() {
            return BgSessionCreateGuard {
                coordinator: self.clone(),
                agent: None,
                req_id: None,
                waiter_id: 0,
                reserved: false,
            };
        }
        let waiter_id = {
            let mut st = self.lock();
            st.next_bg_waiter_id = st.next_bg_waiter_id.wrapping_add(1);
            let wid = st.next_bg_waiter_id;
            if let Some((_, Some(old_sid))) =
                st.bg_create_waiters.insert(req_id.to_owned(), (wid, None))
            {
                decrement_pin(&mut st.bg_pins, &old_sid);
            }
            wid
        };
        BgSessionCreateGuard {
            coordinator: self.clone(),
            agent,
            req_id: Some(req_id.to_owned()),
            waiter_id,
            reserved: false,
        }
    }

    /// Pins `session_id` in `bg_pins` if `req_id` has an active [`BgSessionCreateGuard`].
    /// Returns `true` when pinned. Raw internal `session/new` RPCs without a guard are not pinned.
    pub(crate) fn pin_bg_created_if_waiting(&self, req_id: &str, session_id: &str) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() {
            return false;
        }
        let mut st = self.lock();
        let should_pin = match st.bg_create_waiters.get_mut(req_id) {
            Some((_, slot)) if slot.is_none() => {
                *slot = Some(sid.to_owned());
                true
            }
            _ => false,
        };
        if should_pin {
            *st.bg_pins.entry(sid.to_owned()).or_insert(0) += 1;
        }
        should_pin
    }

    fn unpin_bg_create_on_drop(&self, req_id: &str, waiter_id: u64, reserved: bool) -> bool {
        let mut st = self.lock();
        let matches = st
            .bg_create_waiters
            .get(req_id)
            .is_some_and(|(wid, _)| *wid == waiter_id);
        if !matches {
            return false;
        }
        let Some((_, Some(pinned_sid))) = st.bg_create_waiters.remove(req_id) else {
            return false;
        };
        decrement_pin(&mut st.bg_pins, &pinned_sid);
        !reserved && st.keep.is_some() && st.keep.as_deref() != Some(pinned_sid.as_str())
    }

    /// Protects a newly created `session/new` or `session/fork` session immediately on stdout
    /// before the client's follow-up `POST /api/state` arrives.
    pub(crate) fn note_session_created(&self, session_id: &str) {
        self.note_session_created_at(session_id, Instant::now());
    }

    fn note_session_created_at(&self, session_id: &str, now: Instant) {
        let sid = session_id.trim();
        if sid.is_empty() {
            return;
        }
        let mut st = self.lock();
        let prev = st.keep.clone();
        record_superseded_keep(&mut st.superseded_keeps, prev.as_deref(), sid, now);
        st.keep_seq = st.keep_seq.wrapping_add(1);
        st.keep = Some(sid.to_owned());
        st.pending_created = Some((sid.to_owned(), now));
    }

    /// Records `keep_session_id` as the active session to keep and requests a single-flight sweep.
    /// Ignores stale `/api/state` updates for an older session while any `/open` is in flight for a
    /// different `keep` session, while a newly created session is still within its grace window,
    /// or when `keep_session_id` was recently superseded by an explicit `/open` or `session/new`.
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
        let sid = keep_session_id.trim();
        if sid.is_empty() {
            return None;
        }
        let mut st = self.lock();
        if let Some(d) = db {
            st.db = Some(d);
        }
        if !st.opening_pins.is_empty() && st.keep.as_deref() != Some(sid) {
            return None;
        }
        if let Some((ref created_sid, created_at)) = st.pending_created {
            if created_sid == sid {
                st.pending_created = None;
            } else if now.saturating_duration_since(created_at) < CREATED_GRACE {
                return None;
            } else {
                st.pending_created = None;
            }
        }
        prune_superseded_keeps(&mut st.superseded_keeps, now);
        if st.keep.as_deref() != Some(sid) && st.superseded_keeps.iter().any(|(s, _)| s == sid) {
            return None;
        }
        if st.keep.as_deref() != Some(sid) {
            st.keep_seq = st.keep_seq.wrapping_add(1);
            st.keep = Some(sid.to_owned());
        }
        st.sweep_seq = st.sweep_seq.wrapping_add(1);
        if st.running {
            return None;
        }
        st.running = true;
        Some(AutoCloseRunningGuard::new(self.clone()))
    }

    /// Authorizes evicting `session_id` to hibernate a parked run, optionally clearing `st.keep`
    /// when no clients are connected.
    #[must_use]
    pub(crate) fn try_authorize_hibernation(
        &self,
        session_id: &str,
        has_connected_clients: bool,
        clear_keep: bool,
    ) -> bool {
        let mut st = self.lock();
        let in_grace = st.pending_created.as_ref().is_some_and(|(sid, at)| {
            sid == session_id && Instant::now().saturating_duration_since(*at) < CREATED_GRACE
        });
        let pinned =
            st.opening_pins.contains_key(session_id) || st.bg_pins.contains_key(session_id);
        if pinned || in_grace || (has_connected_clients && st.keep.as_deref() == Some(session_id)) {
            return false;
        }
        if clear_keep && st.keep.as_deref() == Some(session_id) {
            st.keep = None;
        }
        true
    }

    /// Requests a sweep for whatever `keep` session is currently recorded (used when a
    /// superseded open guard or unreserved background-create guard is dropped).
    pub(crate) fn request_resweep_current(&self) -> Option<AutoCloseRunningGuard> {
        let mut st = self.lock();
        st.keep.as_ref()?;
        st.sweep_seq = st.sweep_seq.wrapping_add(1);
        if st.running {
            return None;
        }
        st.running = true;
        Some(AutoCloseRunningGuard::new(self.clone()))
    }

    /// Snapshots `(keep, sweep_seq, db)` at the beginning of a sweep pass.
    pub(crate) fn snapshot_for_pass(&self) -> Option<(String, u64, Option<ServerDb>)> {
        let st = self.lock();
        st.keep.clone().map(|k| (k, st.sweep_seq, st.db.clone()))
    }

    /// Returns `true` when `session_id` is the current kept session, pinned by an in-flight
    /// `open_session_handler` call, or pinned by an in-flight background `create_new_agent_session`.
    #[must_use]
    pub(crate) fn is_protected(&self, session_id: &str) -> bool {
        let st = self.lock();
        st.keep.as_deref() == Some(session_id)
            || st.opening_pins.contains_key(session_id)
            || st.bg_pins.contains_key(session_id)
    }
}

#[cfg(test)]
#[path = "agent_auto_close_tests.rs"]
mod tests;
