//! Single-writer root [`ClientCoreActor`] exported via `UniFFI` for Android and future iOS clients.

use std::sync::Arc;

use super::attention_actor::{CoreAttentionActor, CoreTelemetryCache};
use super::core_inner::ClientCoreInner;
use super::domain_slots::CoreDomainSlots;
use super::remote_meta_actor::CoreRemoteMetaActor;
use super::types::{
    CoreActorListener, CoreCatalogPushDecision, CorePendingConnectDispatch,
    CorePendingPostConnectAction, CoreSilentSnapshotDecision, CoreSlotTicket,
};

/// Single-writer mobile core actor owning monotonic `catalog_rev` watermarks, silent snapshot
/// coalescing, pending post-connect action gating, keyed latest-wins effect slots, and cohesive
/// domain sub-actors (`remote_meta()`, `attention()`, `telemetry()`).
#[derive(uniffi::Object)]
pub struct ClientCoreActor {
    inner: Arc<ClientCoreInner>,
}

impl Default for ClientCoreActor {
    fn default() -> Self {
        Self {
            inner: ClientCoreInner::new(),
        }
    }
}

impl Drop for ClientCoreActor {
    fn drop(&mut self) {
        self.inner.shutdown();
    }
}

#[uniffi::export]
impl ClientCoreActor {
    /// Creates a new [`ClientCoreActor`].
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Registers or replaces the ordered event listener for async actor notifications.
    pub fn set_listener(&self, listener: Option<Box<dyn CoreActorListener>>) {
        self.inner.set_listener(listener);
    }

    /// Cancels all in-flight actor effects, detaches the listener, and marks the actor closed.
    pub fn shutdown(&self) {
        self.inner.shutdown();
    }

    /// Returns the shared per-key FIFO remote session metadata sub-actor.
    #[must_use]
    pub fn remote_meta(&self) -> Arc<CoreRemoteMetaActor> {
        CoreRemoteMetaActor::from_inner(Arc::clone(&self.inner))
    }

    /// Returns the shared Needs Attention Inbox sub-actor.
    #[must_use]
    pub fn attention(&self) -> Arc<CoreAttentionActor> {
        CoreAttentionActor::from_inner(Arc::clone(&self.inner))
    }

    /// Returns the shared bounded turn-telemetry LRU cache handle.
    #[must_use]
    pub fn telemetry(&self) -> Arc<CoreTelemetryCache> {
        CoreTelemetryCache::from_inner(Arc::clone(&self.inner))
    }

    /// Returns a domain-scoped host-generation & latest-wins slot sequencer sharing this actor's
    /// single-writer state (e.g. `"fleet"`, `"inspector"`, `"session_refresh"`).
    #[must_use]
    pub fn domain_slots(&self, domain: String) -> Arc<CoreDomainSlots> {
        CoreDomainSlots::from_inner(domain, Arc::clone(&self.inner))
    }

    // ---- Connection / Session / Turn Generation Counters ----

    #[must_use]
    pub fn current_connection_epoch(&self) -> i64 {
        self.inner.with_state(|s| s.connection_epoch)
    }

    #[must_use]
    pub fn advance_connection_epoch(&self) -> i64 {
        self.inner.with_state(|s| {
            s.connection_epoch = s.connection_epoch.wrapping_add(1);
            s.connection_epoch
        })
    }

    pub fn set_connection_epoch(&self, epoch: i64) {
        self.inner.with_state(|s| s.connection_epoch = epoch);
    }

    #[must_use]
    pub fn current_select_session_gen(&self) -> i64 {
        self.inner.with_state(|s| s.select_session_gen)
    }

    #[must_use]
    pub fn advance_select_session_gen(&self) -> i64 {
        self.inner.with_state(|s| {
            s.select_session_gen = s.select_session_gen.wrapping_add(1);
            s.select_session_gen
        })
    }

    #[must_use]
    pub fn current_turn_generation(&self) -> i64 {
        self.inner.with_state(|s| s.turn_generation)
    }

    #[must_use]
    pub fn advance_turn_generation(&self) -> i64 {
        self.inner.with_state(|s| {
            s.turn_generation = s.turn_generation.wrapping_add(1);
            s.turn_generation
        })
    }

    // ---- Monotonic catalog_rev Watermarks ----

    #[must_use]
    pub fn catalog_active_epoch(&self) -> i64 {
        self.inner.with_state(|s| s.catalog_rev.active_epoch())
    }

    pub fn catalog_reset(&self, new_epoch: i64) {
        self.inner.with_state(|s| s.catalog_rev.reset(new_epoch));
    }

    pub fn catalog_reset_fleet_rev(&self) {
        self.inner.with_state(|s| s.catalog_rev.reset_fleet_rev());
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn catalog_begin_snapshot_session(
        &self,
        session_id: Option<String>,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) {
        self.inner.with_state(|s| {
            s.catalog_rev
                .begin_snapshot_session(session_id, expected_epoch, live_epoch);
        });
    }

    #[must_use]
    pub fn catalog_accept_rev(
        &self,
        incoming_rev: i64,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> bool {
        self.inner.with_state(|s| {
            s.catalog_rev
                .accept_catalog_rev(incoming_rev, expected_epoch, live_epoch)
        })
    }

    #[must_use]
    pub fn catalog_accept_fleet_rev(
        &self,
        incoming_rev: i64,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> bool {
        self.inner.with_state(|s| {
            s.catalog_rev
                .accept_fleet_rev(incoming_rev, expected_epoch, live_epoch)
        })
    }

    #[must_use]
    pub fn catalog_accept_snapshot_rev(
        &self,
        session_id: &str,
        incoming_rev: i64,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> bool {
        self.inner.with_state(|s| {
            s.catalog_rev
                .accept_snapshot_rev(session_id, incoming_rev, expected_epoch, live_epoch)
        })
    }

    #[must_use]
    pub fn catalog_evaluate_push(
        &self,
        rev: i64,
        reason: &str,
        expected_epoch: Option<i64>,
        live_epoch: Option<i64>,
    ) -> CoreCatalogPushDecision {
        self.inner.with_state(|s| {
            s.catalog_rev
                .evaluate_push(rev, reason, expected_epoch, live_epoch)
        })
    }

    // ---- Silent Snapshot Single-Flight Coalescer ----

    #[must_use]
    pub fn silent_snapshot_cancel_and_reset(&self) -> i64 {
        self.inner
            .with_state(|s| s.silent_snapshot.cancel_and_reset())
    }

    #[must_use]
    pub fn silent_snapshot_try_begin(&self) -> CoreSilentSnapshotDecision {
        self.inner.with_state(|s| s.silent_snapshot.try_begin())
    }

    #[must_use]
    pub fn silent_snapshot_is_active(&self, generation: i64) -> bool {
        self.inner
            .with_state(|s| s.silent_snapshot.is_active(generation))
    }

    #[must_use]
    pub fn silent_snapshot_complete(&self, generation: i64) -> bool {
        self.inner
            .with_state(|s| s.silent_snapshot.complete(generation))
    }

    // ---- Pending Post-Connect Action Gate ----

    pub fn connect_gate_mark_started(&self, epoch: i64, clear_pending: bool) {
        self.inner
            .with_state(|s| s.connect_gate.mark_connect_started(epoch, clear_pending));
    }

    #[must_use]
    pub fn connect_gate_is_in_flight(&self) -> bool {
        self.inner
            .with_state(|s| s.connect_gate.is_connect_in_flight())
    }

    #[must_use]
    pub fn connect_gate_defer_or_run(
        &self,
        can_run_now: bool,
        action: CorePendingPostConnectAction,
    ) -> CorePendingConnectDispatch {
        self.inner
            .with_state(|s| s.connect_gate.defer_or_run(can_run_now, action))
    }

    #[must_use]
    pub fn connect_gate_take_pending_before_open(
        &self,
        epoch: i64,
    ) -> Option<CorePendingPostConnectAction> {
        self.inner
            .with_state(|s| s.connect_gate.take_pending_before_open(epoch))
    }

    #[must_use]
    pub fn connect_gate_finish_and_drain(
        &self,
        epoch: i64,
    ) -> Option<CorePendingPostConnectAction> {
        self.inner
            .with_state(|s| s.connect_gate.finish_and_drain(epoch))
    }

    pub fn connect_gate_finish_without_drain(&self, epoch: i64) {
        self.inner
            .with_state(|s| s.connect_gate.finish_without_drain(epoch));
    }

    pub fn connect_gate_clear_pending(&self) {
        self.inner.with_state(|s| s.connect_gate.clear_pending());
    }

    pub fn connect_gate_reset_for_teardown(&self, new_epoch: i64) {
        self.inner
            .with_state(|s| s.connect_gate.reset_for_teardown(new_epoch));
    }

    // ---- Generic Keyed Effect Slots ----

    #[must_use]
    pub fn slot_begin(&self, slot: &str, epoch: i64) -> Option<CoreSlotTicket> {
        let op_seq = self.inner.effects.begin_logical_slot(slot)?;
        Some(CoreSlotTicket {
            slot: slot.to_owned(),
            op_seq,
            epoch,
        })
    }

    #[must_use]
    pub fn slot_is_current(&self, slot: &str, op_seq: i64) -> bool {
        self.inner.effects.is_logical_slot_current(slot, op_seq)
    }

    pub fn slot_cancel(&self, slot: &str) {
        self.inner.effects.cancel_slot(slot);
    }

    pub fn slot_cancel_all(&self) {
        self.inner.effects.cancel_all();
    }
}
