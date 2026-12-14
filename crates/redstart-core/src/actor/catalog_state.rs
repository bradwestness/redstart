//! Pure synchronous state machines for monotonic `catalog_rev` watermarks, silent snapshot
//! coalescing, and pending post-connect action gating.

use serde_json::Value;

use super::types::{
    CoreCatalogPushDecision, CoreCatalogSessionDelta, CorePendingConnectDispatch,
    CorePendingPostConnectAction, CoreSilentSnapshotDecision,
};

const TURN_LIFECYCLE_REASONS: &[&str] = &["turn_started", "turn_finished", "child_reset"];

fn should_accept_rev(incoming_rev: i64, applied_rev: i64) -> bool {
    incoming_rev == 0 || (incoming_rev > 0 && incoming_rev >= applied_rev)
}

fn opt_clean_str(obj: &Value, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Parses an optimistic session delta JSON object from a `session_catalog_changed` push.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_parse_catalog_session_delta(
    raw_json: Option<String>,
) -> Option<CoreCatalogSessionDelta> {
    let trimmed = raw_json.as_deref()?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let obj: Value = serde_json::from_str(trimmed).ok()?;
    let map = obj.as_object()?;
    let session_id = opt_clean_str(&obj, "session_id")?;
    let updated_at = map.get("updated_at").and_then(|v| {
        if v.is_null() {
            None
        } else {
            Some(v.as_i64().unwrap_or(0))
        }
    });
    let pinned = map.get("pinned").and_then(Value::as_bool);
    let archived = map.get("archived").and_then(Value::as_bool);
    Some(CoreCatalogSessionDelta {
        session_id,
        title: opt_clean_str(&obj, "title"),
        has_title: map.contains_key("title"),
        cwd: opt_clean_str(&obj, "cwd"),
        has_cwd: map.contains_key("cwd"),
        updated_at,
        pinned,
        archived,
        live_state: opt_clean_str(&obj, "live_state"),
    })
}

/// Pure monotonic `catalog_rev` watermark state.
#[derive(Debug, Default)]
pub(crate) struct CatalogRevState {
    active_epoch: i64,
    applied_catalog_rev: i64,
    applied_fleet_rev: i64,
    applied_snapshot_rev: i64,
    applied_snapshot_session_id: Option<String>,
    highest_push_rev: i64,
}

impl CatalogRevState {
    fn is_epoch_current(&self, expected_epoch: Option<i64>, live_epoch: Option<i64>) -> bool {
        let Some(expected) = expected_epoch else {
            return true;
        };
        if expected < self.active_epoch {
            return false;
        }
        live_epoch.is_none_or(|live| expected == live)
    }

    pub(crate) fn active_epoch(&self) -> i64 {
        self.active_epoch
    }

    pub(crate) fn reset(&mut self, new_epoch: i64) {
        self.active_epoch = new_epoch;
        self.applied_catalog_rev = 0;
        self.applied_fleet_rev = 0;
        self.applied_snapshot_rev = 0;
        self.applied_snapshot_session_id = None;
        self.highest_push_rev = 0;
    }

    pub(crate) fn reset_fleet_rev(&mut self) {
        self.applied_fleet_rev = 0;
    }

    pub(crate) fn begin_snapshot_session(
        &mut self,
        session_id: Option<String>,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) {
        if !self.is_epoch_current(expected_epoch, live_epoch) {
            return;
        }
        self.applied_snapshot_session_id = session_id;
        self.applied_snapshot_rev = 0;
    }

    pub(crate) fn accept_catalog_rev(
        &mut self,
        incoming_rev: i64,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> bool {
        if !self.is_epoch_current(expected_epoch, live_epoch) {
            return false;
        }
        if !should_accept_rev(incoming_rev, self.applied_catalog_rev) {
            return false;
        }
        if incoming_rev > self.applied_catalog_rev {
            self.applied_catalog_rev = incoming_rev;
        }
        true
    }

    pub(crate) fn accept_fleet_rev(
        &mut self,
        incoming_rev: i64,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> bool {
        if !self.is_epoch_current(expected_epoch, live_epoch) {
            return false;
        }
        if !should_accept_rev(incoming_rev, self.applied_fleet_rev) {
            return false;
        }
        if incoming_rev > self.applied_fleet_rev {
            self.applied_fleet_rev = incoming_rev;
        }
        true
    }

    pub(crate) fn accept_snapshot_rev(
        &mut self,
        session_id: &str,
        incoming_rev: i64,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> bool {
        if !self.is_epoch_current(expected_epoch, live_epoch) {
            return false;
        }
        if self.applied_snapshot_session_id.as_deref() != Some(session_id) {
            self.applied_snapshot_session_id = Some(session_id.to_owned());
            self.applied_snapshot_rev = 0;
        }
        if !should_accept_rev(incoming_rev, self.applied_snapshot_rev) {
            return false;
        }
        if incoming_rev > self.applied_snapshot_rev {
            self.applied_snapshot_rev = incoming_rev;
        }
        true
    }

    pub(crate) fn evaluate_push(
        &mut self,
        rev: i64,
        reason: &str,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> CoreCatalogPushDecision {
        if rev < 0
            || !self.is_epoch_current(expected_epoch, live_epoch)
            || (rev > 0 && rev <= self.highest_push_rev)
        {
            return CoreCatalogPushDecision {
                stale: true,
                should_refresh_catalog: false,
                should_refresh_fleet: false,
                should_sync_active_turns: false,
                should_refresh_attention: false,
            };
        }
        if rev > self.highest_push_rev {
            self.highest_push_rev = rev;
        }
        let is_turn_lifecycle = TURN_LIFECYCLE_REASONS.contains(&reason);
        CoreCatalogPushDecision {
            stale: false,
            should_refresh_catalog: rev == 0 || rev > self.applied_catalog_rev,
            should_refresh_fleet: rev == 0 || rev > self.applied_fleet_rev,
            should_sync_active_turns: is_turn_lifecycle,
            should_refresh_attention: is_turn_lifecycle,
        }
    }
}

/// Pure single-flight coalescing state for silent session snapshot refreshes.
#[derive(Debug, Default)]
pub(crate) struct SilentSnapshotGateState {
    generation: i64,
    in_flight: bool,
    pending: bool,
}

impl SilentSnapshotGateState {
    pub(crate) fn cancel_and_reset(&mut self) -> i64 {
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = false;
        self.pending = false;
        self.generation
    }

    pub(crate) fn try_begin(&mut self) -> CoreSilentSnapshotDecision {
        if self.in_flight {
            self.pending = true;
            return CoreSilentSnapshotDecision {
                should_run: false,
                generation: self.generation,
            };
        }
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = true;
        self.pending = false;
        CoreSilentSnapshotDecision {
            should_run: true,
            generation: self.generation,
        }
    }

    pub(crate) fn is_active(&self, generation: i64) -> bool {
        self.generation == generation && self.in_flight
    }

    pub(crate) fn complete(&mut self, generation: i64) -> bool {
        if self.generation != generation {
            return false;
        }
        let rerun = self.pending;
        self.pending = false;
        self.in_flight = false;
        rerun
    }
}

/// Pure state machine gating deferred user intents across WebSocket connect handshakes.
#[derive(Debug)]
pub(crate) struct PendingConnectGateState {
    connect_in_flight: bool,
    connect_epoch: i64,
    pending_action: Option<CorePendingPostConnectAction>,
}

impl Default for PendingConnectGateState {
    fn default() -> Self {
        Self {
            connect_in_flight: false,
            connect_epoch: -1,
            pending_action: None,
        }
    }
}

impl PendingConnectGateState {
    pub(crate) fn mark_connect_started(&mut self, epoch: i64, clear_pending: bool) {
        if epoch < self.connect_epoch {
            return;
        }
        self.connect_in_flight = true;
        self.connect_epoch = epoch;
        if clear_pending {
            self.pending_action = None;
        }
    }

    pub(crate) fn is_connect_in_flight(&self) -> bool {
        self.connect_in_flight
    }

    pub(crate) fn defer_or_run(
        &mut self,
        can_run_now: bool,
        action: CorePendingPostConnectAction,
    ) -> CorePendingConnectDispatch {
        if self.connect_in_flight {
            self.pending_action = Some(action);
            CorePendingConnectDispatch::DeferredToConnect
        } else if !can_run_now {
            self.pending_action = Some(action);
            CorePendingConnectDispatch::StartConnect
        } else {
            self.pending_action = None;
            CorePendingConnectDispatch::RunNow
        }
    }

    pub(crate) fn take_pending_before_open(
        &mut self,
        epoch: i64,
    ) -> Option<CorePendingPostConnectAction> {
        if !self.connect_in_flight || self.connect_epoch != epoch {
            return None;
        }
        match &self.pending_action {
            Some(
                CorePendingPostConnectAction::SelectSession { .. }
                | CorePendingPostConnectAction::StartNewSession { .. },
            ) => self.pending_action.take(),
            _ => None,
        }
    }

    pub(crate) fn finish_and_drain(&mut self, epoch: i64) -> Option<CorePendingPostConnectAction> {
        if !self.connect_in_flight || self.connect_epoch != epoch {
            return None;
        }
        self.connect_in_flight = false;
        self.pending_action.take()
    }

    pub(crate) fn finish_without_drain(&mut self, epoch: i64) {
        if self.connect_epoch == epoch {
            self.connect_in_flight = false;
        }
    }

    pub(crate) fn clear_pending(&mut self) {
        self.pending_action = None;
    }

    pub(crate) fn reset_for_teardown(&mut self, new_epoch: i64) {
        if new_epoch > self.connect_epoch {
            self.connect_epoch = new_epoch;
        }
        self.connect_in_flight = false;
        self.pending_action = None;
    }
}
