//! Pure single-writer per-key FIFO state machine for remote-host session pin/archive updates.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::types::{
    CoreRemoteMetaDispatchResult, CoreRemoteMetaOutcome, CoreRemoteMetaOverride,
    CoreRemoteMetaQueuedOp, CoreRemoteMetaRequest,
};
use crate::http_client::CoreCancelToken;

#[derive(Debug, Clone)]
struct RemoteMetaKeyState {
    host_id: String,
    session_id: String,
    confirmed_pinned: Option<bool>,
    confirmed_archived: Option<bool>,
    latest_seq: i64,
    pinned_seq: i64,
    archived_seq: i64,
    pending_pinned: Option<bool>,
    pending_archived: Option<bool>,
    in_flight_seq: Option<i64>,
    queue: VecDeque<CoreRemoteMetaQueuedOp>,
}

/// Owns optimistic overrides, per-key FIFO mutation queues, and rollback state for remote session
/// pin/archive toggles across concurrent fleet refreshes.
#[derive(Debug)]
pub(crate) struct RemoteMetaQueueState {
    epoch: i64,
    next_seq: i64,
    epoch_cancel: Arc<CoreCancelToken>,
    states: HashMap<String, RemoteMetaKeyState>,
}

impl Default for RemoteMetaQueueState {
    fn default() -> Self {
        Self {
            epoch: 0,
            next_seq: 0,
            epoch_cancel: CoreCancelToken::new(),
            states: HashMap::new(),
        }
    }
}

fn make_key(host_id: &str, session_id: &str) -> String {
    format!("{host_id}\0{session_id}")
}

fn resolve_success_field(
    seq: i64,
    field_seq: i64,
    requested: Option<bool>,
    is_last: bool,
    response: Option<bool>,
) -> Option<bool> {
    if seq >= field_seq && (requested.is_some() || is_last) {
        response
    } else {
        None
    }
}

impl RemoteMetaQueueState {
    pub(crate) fn epoch(&self) -> i64 {
        self.epoch
    }

    pub(crate) fn epoch_cancel(&self) -> Arc<CoreCancelToken> {
        Arc::clone(&self.epoch_cancel)
    }

    /// Bumps the epoch, clears all queued/in-flight state, and returns the prior epoch's
    /// [`CoreCancelToken`] so the caller can cancel in-flight HTTP requests outside the lock.
    pub(crate) fn reset(&mut self) -> Arc<CoreCancelToken> {
        self.epoch = self.epoch.wrapping_add(1);
        self.states.clear();
        std::mem::replace(&mut self.epoch_cancel, CoreCancelToken::new())
    }

    pub(crate) fn pending_overrides(&self) -> Vec<CoreRemoteMetaOverride> {
        self.states
            .values()
            .map(|e| CoreRemoteMetaOverride {
                host_id: e.host_id.clone(),
                session_id: e.session_id.clone(),
                pending_pinned: e.pending_pinned,
                pending_archived: e.pending_archived,
            })
            .collect()
    }

    pub(crate) fn enqueue(
        &mut self,
        req: CoreRemoteMetaRequest,
    ) -> (CoreRemoteMetaDispatchResult, Option<CoreRemoteMetaQueuedOp>) {
        let clean_host = req.host_id.trim().to_owned();
        let clean_sid = req.session_id.trim().to_owned();
        if clean_host.is_empty()
            || clean_sid.is_empty()
            || (req.pinned.is_none() && req.archived.is_none())
        {
            return (
                CoreRemoteMetaDispatchResult {
                    accepted: false,
                    should_start_now: false,
                    epoch: self.epoch,
                    seq: 0,
                    host_id: clean_host,
                    session_id: clean_sid,
                    optimistic_pinned: None,
                    optimistic_archived: None,
                },
                None,
            );
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.next_seq <= 0 {
            self.next_seq = 1;
        }
        let seq = self.next_seq;
        let key = make_key(&clean_host, &clean_sid);
        let entry = self
            .states
            .entry(key)
            .or_insert_with(|| RemoteMetaKeyState {
                host_id: clean_host.clone(),
                session_id: clean_sid.clone(),
                confirmed_pinned: req.current_pinned,
                confirmed_archived: req.current_archived,
                latest_seq: 0,
                pinned_seq: 0,
                archived_seq: 0,
                pending_pinned: None,
                pending_archived: None,
                in_flight_seq: None,
                queue: VecDeque::new(),
            });
        entry.latest_seq = seq;
        if let Some(p) = req.pinned {
            entry.pinned_seq = seq;
            entry.pending_pinned = Some(p);
        }
        if let Some(a) = req.archived {
            entry.archived_seq = seq;
            entry.pending_archived = Some(a);
        }
        let op = CoreRemoteMetaQueuedOp {
            epoch: self.epoch,
            seq,
            ws_url: req.ws_url,
            token: req.token,
            host_id: clean_host.clone(),
            session_id: clean_sid.clone(),
            pinned: req.pinned,
            archived: req.archived,
        };
        let immediate = if entry.in_flight_seq.is_some() {
            entry.queue.push_back(op);
            None
        } else {
            entry.in_flight_seq = Some(seq);
            Some(op)
        };
        let result = CoreRemoteMetaDispatchResult {
            accepted: true,
            should_start_now: immediate.is_some(),
            epoch: self.epoch,
            seq,
            host_id: clean_host,
            session_id: clean_sid,
            optimistic_pinned: req.pinned,
            optimistic_archived: req.archived,
        };
        (result, immediate)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn complete_success(
        &mut self,
        epoch: i64,
        host_id: &str,
        session_id: &str,
        seq: i64,
        requested_pinned: Option<bool>,
        requested_archived: Option<bool>,
        response_pinned: Option<bool>,
        response_archived: Option<bool>,
    ) -> CoreRemoteMetaOutcome {
        let clean_host = host_id.trim();
        let clean_sid = session_id.trim();
        if epoch != self.epoch {
            return inactive_outcome(clean_host, clean_sid);
        }
        let key = make_key(clean_host, clean_sid);
        let Some(entry) = self.states.get_mut(&key) else {
            return inactive_outcome(clean_host, clean_sid);
        };
        if entry.in_flight_seq != Some(seq) {
            return inactive_outcome(clean_host, clean_sid);
        }
        if let Some(pin) = response_pinned.or(requested_pinned) {
            entry.confirmed_pinned = Some(pin);
        }
        if let Some(arch) = response_archived.or(requested_archived) {
            entry.confirmed_archived = Some(arch);
        }
        let is_latest = seq == entry.latest_seq;
        let pin_val = resolve_success_field(
            seq,
            entry.pinned_seq,
            requested_pinned,
            is_latest,
            response_pinned,
        );
        let arch_val = resolve_success_field(
            seq,
            entry.archived_seq,
            requested_archived,
            is_latest,
            response_archived,
        );
        if pin_val.is_some() {
            entry.pending_pinned = pin_val;
        }
        if arch_val.is_some() {
            entry.pending_archived = arch_val;
        }
        let next_request = self.advance_or_cleanup_key(&key);
        CoreRemoteMetaOutcome {
            active: true,
            is_latest,
            all_idle: self.states.is_empty(),
            host_id: clean_host.to_owned(),
            session_id: clean_sid.to_owned(),
            patch_pinned: pin_val,
            patch_archived: arch_val,
            next_request,
        }
    }

    pub(crate) fn complete_failure(
        &mut self,
        epoch: i64,
        host_id: &str,
        session_id: &str,
        seq: i64,
        requested_pinned: Option<bool>,
        requested_archived: Option<bool>,
    ) -> CoreRemoteMetaOutcome {
        let clean_host = host_id.trim();
        let clean_sid = session_id.trim();
        if epoch != self.epoch {
            return inactive_outcome(clean_host, clean_sid);
        }
        let key = make_key(clean_host, clean_sid);
        let Some(entry) = self.states.get_mut(&key) else {
            return inactive_outcome(clean_host, clean_sid);
        };
        if entry.in_flight_seq != Some(seq) {
            return inactive_outcome(clean_host, clean_sid);
        }
        let rollback_pin = if requested_pinned.is_some() && entry.pinned_seq == seq {
            entry.pending_pinned = None;
            entry.confirmed_pinned
        } else {
            None
        };
        let rollback_arch = if requested_archived.is_some() && entry.archived_seq == seq {
            entry.pending_archived = None;
            entry.confirmed_archived
        } else {
            None
        };
        let is_latest = seq == entry.latest_seq;
        let next_request = self.advance_or_cleanup_key(&key);
        CoreRemoteMetaOutcome {
            active: true,
            is_latest,
            all_idle: self.states.is_empty(),
            host_id: clean_host.to_owned(),
            session_id: clean_sid.to_owned(),
            patch_pinned: rollback_pin,
            patch_archived: rollback_arch,
            next_request,
        }
    }

    /// Cancels an active/queued key runner (for example, if a caller coroutine is cancelled
    /// mid-flight or before entry), clearing the key so it never wedges `in_flight` and returning
    /// every cancelled sequence number.
    pub(crate) fn cancel_key(&mut self, epoch: i64, host_id: &str, session_id: &str) -> Vec<i64> {
        if epoch != self.epoch {
            return Vec::new();
        }
        let key = make_key(host_id.trim(), session_id.trim());
        let Some(entry) = self.states.remove(&key) else {
            return Vec::new();
        };
        let mut seqs = Vec::with_capacity(entry.queue.len() + 1);
        if let Some(in_flight) = entry.in_flight_seq {
            seqs.push(in_flight);
        }
        for queued in entry.queue {
            seqs.push(queued.seq);
        }
        seqs
    }

    fn advance_or_cleanup_key(&mut self, key: &str) -> Option<CoreRemoteMetaQueuedOp> {
        if let Some(entry) = self.states.get_mut(key) {
            if let Some(next) = entry.queue.pop_front() {
                entry.in_flight_seq = Some(next.seq);
                return Some(next);
            }
            entry.in_flight_seq = None;
        }
        self.states.remove(key);
        None
    }
}

fn inactive_outcome(host_id: &str, session_id: &str) -> CoreRemoteMetaOutcome {
    CoreRemoteMetaOutcome {
        active: false,
        is_latest: false,
        all_idle: false,
        host_id: host_id.to_owned(),
        session_id: session_id.to_owned(),
        patch_pinned: None,
        patch_archived: None,
        next_request: None,
    }
}
