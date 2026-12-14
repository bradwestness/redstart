//! `UniFFI` records, enums, and callback interfaces for [`crate::actor::ClientCoreActor`].

use crate::SessionInfo;
use crate::api::CoreAttentionInbox;

/// Decision produced when evaluating a `redstart/phone_action` `session_catalog_changed` push.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreCatalogPushDecision {
    pub stale: bool,
    pub should_refresh_catalog: bool,
    pub should_refresh_fleet: bool,
    pub should_sync_active_turns: bool,
    pub should_refresh_attention: bool,
}

/// Parsed optimistic session delta carried on a `session_catalog_changed` push notification.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreCatalogSessionDelta {
    pub session_id: String,
    pub title: Option<String>,
    pub has_title: bool,
    pub cwd: Option<String>,
    pub has_cwd: bool,
    pub updated_at: Option<i64>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    pub live_state: Option<String>,
}

/// Single-flight coalescing decision for silent session snapshot refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreSilentSnapshotDecision {
    pub should_run: bool,
    pub generation: i64,
}

/// Deferred user intent queued while a WebSocket connection handshake is in flight.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CorePendingPostConnectAction {
    SelectSession { session_id: String },
    StartNewSession { cwd: Option<String> },
    ForkSession { session: SessionInfo },
}

/// Dispatch outcome for [`crate::actor::ClientCoreActor::connect_gate_defer_or_run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CorePendingConnectDispatch {
    RunNow,
    DeferredToConnect,
    StartConnect,
}

/// Request payload for a serialized per-key remote session pin/archive update.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteMetaRequest {
    pub ws_url: String,
    pub token: Option<String>,
    pub host_id: String,
    pub session_id: String,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    pub current_pinned: Option<bool>,
    pub current_archived: Option<bool>,
}

/// Synchronous dispatch result for a remote session metadata toggle.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteMetaDispatchResult {
    pub accepted: bool,
    pub should_start_now: bool,
    pub epoch: i64,
    pub seq: i64,
    pub host_id: String,
    pub session_id: String,
    pub optimistic_pinned: Option<bool>,
    pub optimistic_archived: Option<bool>,
}

/// Outcome returned when a serialized remote session metadata mutation settles.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteMetaOutcome {
    pub active: bool,
    pub is_latest: bool,
    pub all_idle: bool,
    pub host_id: String,
    pub session_id: String,
    pub patch_pinned: Option<bool>,
    pub patch_archived: Option<bool>,
    pub next_request: Option<CoreRemoteMetaQueuedOp>,
}

/// Next queued per-key remote metadata mutation to run after the current one settles.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteMetaQueuedOp {
    pub epoch: i64,
    pub seq: i64,
    pub ws_url: String,
    pub token: Option<String>,
    pub host_id: String,
    pub session_id: String,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

/// Active optimistic pin/archive override for a remote session while a mutation is in flight.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteMetaOverride {
    pub host_id: String,
    pub session_id: String,
    pub pending_pinned: Option<bool>,
    pub pending_archived: Option<bool>,
}

/// Sequence token assigned when beginning a Needs Attention Inbox refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionBeginRefresh {
    pub host_gen: i64,
    pub refresh_seq: i64,
}

/// Filtered Needs Attention Inbox result after removing in-flight `markRead` sessions.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionFilterResult {
    pub accepted: bool,
    pub inbox: Option<CoreAttentionInbox>,
}

/// Sequence ticket returned when claiming a keyed latest-wins effect slot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSlotTicket {
    pub slot: String,
    pub op_seq: i64,
    pub epoch: i64,
}

/// Host-generation and latest-wins sequence ticket returned by [`crate::actor::CoreDomainSlots`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreDomainSlotTicket {
    pub host_gen: i64,
    pub op_seq: i64,
}

/// Ordered event emitted by [`crate::actor::ClientCoreActor`] to mobile UI shells.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CoreActorEvent {
    RemoteMetaInvalidatePendingRefresh,
    RemoteMetaPatched {
        host_id: String,
        session_id: String,
        pinned: Option<bool>,
        archived: Option<bool>,
    },
    RemoteMetaFailed {
        host_id: String,
        session_id: String,
        message: String,
    },
    RemoteMetaRefreshRequested,
    AttentionInboxUpdated {
        host_id: String,
        inbox: CoreAttentionInbox,
    },
}

/// Foreign callback interface receiving ordered events from [`crate::actor::ClientCoreActor`].
#[uniffi::export(callback_interface)]
pub trait CoreActorListener: Send + Sync {
    fn on_actor_event(&self, event: CoreActorEvent);
}
