//! Pure, lock-free auto-close state machine (`AutoCloseState`) shared by
//! [`crate::agent_session_world::AgentSessionWorld`] and [`crate::agent_auto_close::AutoCloseCoordinator`].

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::db::ServerDb;

/// Grace window protecting a newly created `session/new` or `session/fork` session (and recently
/// superseded `keep` sessions) from a slightly delayed `POST /api/state` update for a prior
/// session.
pub(crate) const CREATED_GRACE: Duration = Duration::from_secs(3);

/// Maximum number of recently superseded `keep` session IDs retained to reject delayed
/// `POST /api/state` requests after `opening_pins` empties.
#[cfg(test)]
pub(crate) const MAX_SUPERSEDED_KEEPS: usize = 16;
#[cfg(not(test))]
const MAX_SUPERSEDED_KEEPS: usize = 16;

/// Maximum number of simultaneous per-WebSocket active session leases tracked per agent.
const MAX_WS_SESSION_LEASES: usize = 256;

/// Per-WebSocket active-session lease state tracked inside [`AutoCloseState`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum WsClientLease {
    /// Connected WebSocket that has not reported an explicit or implicit session lease yet
    /// (e.g., an older client opening sessions solely over HTTP `/open` + `/api/state`).
    Unleased,
    /// Lease-aware WebSocket that explicitly cleared its active viewing session.
    Cleared,
    /// WebSocket actively viewing `session_id`.
    Leased(String),
}

#[derive(Default)]
pub(crate) struct AutoCloseState {
    keep: Option<String>,
    committed_keep: Option<String>,
    keep_seq: u64,
    sweep_seq: u64,
    running: bool,
    db: Option<ServerDb>,
    opening_pins: HashMap<String, usize>,
    pending_created: Option<(String, Instant)>,
    superseded_keeps: VecDeque<(String, Instant)>,
    ws_clients: HashMap<u64, WsClientLease>,
    untracked_ws_clients: usize,
    next_bg_waiter_id: u64,
    bg_create_waiters: HashMap<String, (u64, Option<String>)>,
    bg_pins: HashMap<String, usize>,
}

fn decrement_pin(pins: &mut HashMap<String, usize>, sid: &str) -> bool {
    let Some(count) = pins.get_mut(sid) else {
        return false;
    };
    if *count <= 1 {
        pins.remove(sid);
        true
    } else {
        *count -= 1;
        false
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

impl AutoCloseState {
    fn restore_committed_keep(&mut self, open_seq: u64, last_pin_removed: bool) {
        if last_pin_removed && open_seq != 0 && open_seq == self.keep_seq {
            self.keep.clone_from(&self.committed_keep);
            if let Some(prev) = self.keep.as_deref() {
                self.superseded_keeps.retain(|(s, _)| s != prev);
            }
        }
    }

    fn start_sweep(&mut self) -> bool {
        self.sweep_seq = self.sweep_seq.wrapping_add(1);
        if self.running {
            return false;
        }
        self.running = true;
        true
    }

    /// Marks `sid` as the newest kept session and pins it; returns the assigned `open_seq`.
    pub(crate) fn begin_session_open_at(&mut self, sid: &str, now: Instant) -> u64 {
        if self.keep.as_deref() != Some(sid) {
            let prev = self.keep.clone();
            record_superseded_keep(&mut self.superseded_keeps, prev.as_deref(), sid, now);
            self.keep_seq = self.keep_seq.wrapping_add(1);
            self.keep = Some(sid.to_owned());
        }
        self.pending_created = None;
        *self.opening_pins.entry(sid.to_owned()).or_insert(0) += 1;
        self.keep_seq
    }

    /// Releases an open pin and returns `true` when the caller should spawn a new single-flight
    /// sweep task.
    pub(crate) fn finish_session_open(
        &mut self,
        sid: Option<String>,
        open_seq: u64,
        should_sweep: bool,
        can_sweep: bool,
        db: Option<ServerDb>,
    ) -> bool {
        let last_pin_removed = sid
            .as_deref()
            .is_some_and(|s| decrement_pin(&mut self.opening_pins, s));
        if let Some(d) = db {
            self.db = Some(d);
        }
        let superseded = open_seq != 0 && open_seq != self.keep_seq;
        if !should_sweep && !superseded {
            self.restore_committed_keep(open_seq, last_pin_removed);
            return false;
        }
        if should_sweep && !superseded && open_seq != 0 {
            self.committed_keep = sid;
        }
        if !can_sweep || self.keep.is_none() {
            return false;
        }
        self.start_sweep()
    }

    pub(crate) fn unpin_open_on_drop(&mut self, sid: &str, open_seq: u64) -> bool {
        let last_pin_removed = decrement_pin(&mut self.opening_pins, sid);
        let superseded = open_seq != 0 && open_seq != self.keep_seq;
        if !superseded {
            self.restore_committed_keep(open_seq, last_pin_removed);
            return false;
        }
        self.keep.is_some()
    }

    pub(crate) fn begin_bg_session_create(&mut self, req_id: &str) -> u64 {
        self.next_bg_waiter_id = self.next_bg_waiter_id.wrapping_add(1);
        let wid = self.next_bg_waiter_id;
        if let Some((_, Some(old_sid))) = self
            .bg_create_waiters
            .insert(req_id.to_owned(), (wid, None))
        {
            decrement_pin(&mut self.bg_pins, &old_sid);
        }
        wid
    }

    pub(crate) fn pin_bg_created_if_waiting(&mut self, req_id: &str, session_id: &str) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() {
            return false;
        }
        let should_pin = match self.bg_create_waiters.get_mut(req_id) {
            Some((_, slot)) if slot.is_none() => {
                *slot = Some(sid.to_owned());
                true
            }
            _ => false,
        };
        if should_pin {
            *self.bg_pins.entry(sid.to_owned()).or_insert(0) += 1;
        }
        should_pin
    }

    pub(crate) fn unpin_bg_create_on_drop(
        &mut self,
        req_id: &str,
        waiter_id: u64,
        reserved: bool,
    ) -> bool {
        let matches = self
            .bg_create_waiters
            .get(req_id)
            .is_some_and(|(wid, _)| *wid == waiter_id);
        if !matches {
            return false;
        }
        let Some((_, Some(pinned_sid))) = self.bg_create_waiters.remove(req_id) else {
            return false;
        };
        decrement_pin(&mut self.bg_pins, &pinned_sid);
        !reserved && self.keep.is_some() && self.keep.as_deref() != Some(pinned_sid.as_str())
    }

    pub(crate) fn note_session_created_at(&mut self, session_id: &str, now: Instant) {
        let sid = session_id.trim();
        if sid.is_empty() {
            return;
        }
        let prev = self.keep.clone();
        record_superseded_keep(&mut self.superseded_keeps, prev.as_deref(), sid, now);
        self.keep_seq = self.keep_seq.wrapping_add(1);
        self.keep = Some(sid.to_owned());
        self.committed_keep = Some(sid.to_owned());
        self.pending_created = Some((sid.to_owned(), now));
    }

    /// Records `keep_session_id` and returns `true` if a new single-flight sweep should start.
    pub(crate) fn request_sweep_at(
        &mut self,
        keep_session_id: &str,
        db: Option<ServerDb>,
        now: Instant,
    ) -> bool {
        let sid = keep_session_id.trim();
        if sid.is_empty() {
            return false;
        }
        if let Some(d) = db {
            self.db = Some(d);
        }
        if !self.opening_pins.is_empty() && self.keep.as_deref() != Some(sid) {
            return false;
        }
        if let Some((ref created_sid, created_at)) = self.pending_created {
            if created_sid == sid {
                self.pending_created = None;
            } else if now.saturating_duration_since(created_at) < CREATED_GRACE {
                return false;
            } else {
                self.pending_created = None;
            }
        }
        prune_superseded_keeps(&mut self.superseded_keeps, now);
        if self.keep.as_deref() != Some(sid) && self.superseded_keeps.iter().any(|(s, _)| s == sid)
        {
            return false;
        }
        if self.keep.as_deref() != Some(sid) {
            self.keep_seq = self.keep_seq.wrapping_add(1);
            self.keep = Some(sid.to_owned());
        }
        self.committed_keep = Some(sid.to_owned());
        self.start_sweep()
    }

    pub(crate) fn try_authorize_hibernation_at(
        &mut self,
        session_id: &str,
        has_connected_clients: bool,
        clear_keep: bool,
        now: Instant,
    ) -> bool {
        let in_grace = self.pending_created.as_ref().is_some_and(|(sid, at)| {
            sid == session_id && now.saturating_duration_since(*at) < CREATED_GRACE
        });
        let pinned =
            self.opening_pins.contains_key(session_id) || self.bg_pins.contains_key(session_id);
        let held_by_client = self.has_ws_lease(session_id)
            || (has_connected_clients
                && self.has_unleased_ws()
                && self.keep.as_deref() == Some(session_id));
        if pinned || in_grace || held_by_client {
            return false;
        }
        if clear_keep {
            let replacement = self.any_remaining_ws_lease();
            if self.keep.as_deref() == Some(session_id) {
                self.keep.clone_from(&replacement);
            }
            if self.committed_keep.as_deref() == Some(session_id) {
                self.committed_keep = replacement;
            }
        }
        true
    }

    #[must_use]
    pub(crate) fn has_ws_lease(&self, session_id: &str) -> bool {
        self.ws_clients
            .values()
            .any(|lease| matches!(lease, WsClientLease::Leased(s) if s == session_id))
    }

    #[must_use]
    fn has_unleased_ws(&self) -> bool {
        self.untracked_ws_clients > 0
            || self
                .ws_clients
                .values()
                .any(|lease| matches!(lease, WsClientLease::Unleased))
    }

    fn any_remaining_ws_lease(&self) -> Option<String> {
        self.ws_clients
            .iter()
            .filter_map(|(conn_id, lease)| match lease {
                WsClientLease::Leased(sid) => Some((*conn_id, sid)),
                WsClientLease::Unleased | WsClientLease::Cleared => None,
            })
            .min_by_key(|(conn_id, _)| *conn_id)
            .map(|(_, sid)| sid.clone())
    }

    /// Registers a newly connected WebSocket on this agent as unleased.
    /// Returns `true` if `conn_id` is tracked in `ws_clients`, or `false` if the per-agent
    /// tracking cap was reached and it fell back to `untracked_ws_clients`.
    pub(crate) fn register_ws_client(&mut self, conn_id: u64) -> bool {
        if self.ws_clients.contains_key(&conn_id) {
            return true;
        }
        if self.ws_clients.len() < MAX_WS_SESSION_LEASES {
            self.ws_clients.insert(conn_id, WsClientLease::Unleased);
            true
        } else {
            self.untracked_ws_clients = self.untracked_ws_clients.saturating_add(1);
            false
        }
    }

    /// Unregisters an overflow WebSocket connection that was not stored in `ws_clients`,
    /// releasing any orphaned unleased `keep` and returning `true` when an auto-close sweep
    /// should run.
    pub(crate) fn unregister_untracked_ws_client(&mut self) -> bool {
        if self.untracked_ws_clients == 0 {
            return false;
        }
        self.untracked_ws_clients -= 1;
        self.release_unleased_keep_if_orphaned()
    }

    fn release_unleased_keep_if_orphaned(&mut self) -> bool {
        if self.has_unleased_ws() {
            return false;
        }
        let Some(keep_sid) = self.keep.clone() else {
            return false;
        };
        if self.has_ws_lease(&keep_sid)
            || self.opening_pins.contains_key(&keep_sid)
            || self.bg_pins.contains_key(&keep_sid)
        {
            return false;
        }
        self.rotate_keep_to(self.any_remaining_ws_lease(), &keep_sid);
        self.keep.is_some() && self.start_sweep()
    }

    fn rotate_keep_to(&mut self, replacement: Option<String>, vacated_sid: &str) {
        self.keep_seq = self.keep_seq.wrapping_add(1);
        self.keep.clone_from(&replacement);
        if self.committed_keep.as_deref() == Some(vacated_sid) {
            self.committed_keep = replacement;
        }
    }

    fn handle_vacated_ws_lease(&mut self, vacated_sid: &str, next_sid: Option<&str>) -> bool {
        if self.keep.as_deref() == Some(vacated_sid) {
            if next_sid.is_some() || !self.has_unleased_ws() {
                let replacement = next_sid
                    .map(ToOwned::to_owned)
                    .or_else(|| self.any_remaining_ws_lease());
                self.rotate_keep_to(replacement, vacated_sid);
            } else {
                // An unleased WebSocket is still connected on this agent; keep `vacated_sid`
                // protected until that client disconnects or advertises a lease.
                return false;
            }
        }
        self.keep.is_some() && self.start_sweep()
    }

    /// Unregisters a tracked WebSocket connection on disconnect, releasing its lease and
    /// returning `true` when an auto-close sweep should run.
    pub(crate) fn unregister_ws_client(&mut self, conn_id: u64) -> bool {
        match self.ws_clients.remove(&conn_id) {
            Some(WsClientLease::Leased(old_sid)) => {
                if self.has_ws_lease(&old_sid) {
                    return false;
                }
                self.handle_vacated_ws_lease(&old_sid, None)
            }
            Some(WsClientLease::Unleased | WsClientLease::Cleared) => {
                self.release_unleased_keep_if_orphaned()
            }
            None => false,
        }
    }

    /// Updates or clears the active session lease held by WebSocket connection `conn_id`.
    /// Returns `true` when vacating a previous unleased session should trigger a single-flight
    /// auto-close sweep.
    pub(crate) fn set_ws_lease(&mut self, conn_id: u64, session_id: Option<&str>) -> bool {
        let next_sid = session_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 256);
        let prev = match next_sid {
            Some(sid) => {
                if matches!(self.ws_clients.get(&conn_id), Some(WsClientLease::Leased(cur)) if cur == sid)
                {
                    return false;
                }
                if !self.ws_clients.contains_key(&conn_id)
                    && self.ws_clients.len() >= MAX_WS_SESSION_LEASES
                {
                    return false;
                }
                self.ws_clients
                    .insert(conn_id, WsClientLease::Leased(sid.to_owned()))
            }
            None => self
                .ws_clients
                .get_mut(&conn_id)
                .map(|slot| std::mem::replace(slot, WsClientLease::Cleared)),
        };

        let was_unleased = matches!(prev, Some(WsClientLease::Unleased));
        let prev_sid = match prev {
            Some(WsClientLease::Leased(old)) => Some(old),
            _ => None,
        };
        let vacated = prev_sid.filter(|old| !self.has_ws_lease(old));
        let Some(vacated_sid) = vacated else {
            return was_unleased && self.release_unleased_keep_if_orphaned();
        };

        self.handle_vacated_ws_lease(&vacated_sid, next_sid)
    }

    pub(crate) fn request_resweep_current(&mut self) -> bool {
        if self.keep.is_none() {
            return false;
        }
        self.start_sweep()
    }

    pub(crate) fn snapshot_for_pass(&self) -> Option<(String, u64, Option<ServerDb>)> {
        self.keep
            .clone()
            .map(|k| (k, self.sweep_seq, self.db.clone()))
    }

    pub(crate) fn try_finish_or_next(
        &mut self,
        handled_seq: u64,
    ) -> Option<(String, u64, Option<ServerDb>)> {
        if self.sweep_seq != handled_seq
            && let Some(keep) = self.keep.clone()
        {
            return Some((keep, self.sweep_seq, self.db.clone()));
        }
        self.running = false;
        None
    }

    pub(crate) fn clear_running(&mut self) {
        self.running = false;
    }

    #[must_use]
    pub(crate) fn is_protected(&self, session_id: &str) -> bool {
        self.keep.as_deref() == Some(session_id)
            || self.has_ws_lease(session_id)
            || self.opening_pins.contains_key(session_id)
            || self.bg_pins.contains_key(session_id)
    }
}
