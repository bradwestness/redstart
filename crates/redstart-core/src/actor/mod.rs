//! Single-writer mobile client actor, keyed effect slots, and pure coordination state machines
//! exported via `UniFFI` for Android and future iOS shells.

mod attention_actor;
mod attention_and_telemetry_state;
mod catalog_state;
mod client_actor;
mod core_inner;
mod domain_slots;
mod effect_slots;
mod remote_meta_actor;
mod remote_meta_state;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_regressions;
mod types;

pub use attention_actor::{CoreAttentionActor, CoreTelemetryCache};
pub use catalog_state::core_parse_catalog_session_delta;
pub use client_actor::ClientCoreActor;
pub use domain_slots::CoreDomainSlots;
pub use remote_meta_actor::CoreRemoteMetaActor;
pub use types::{
    CoreActorEvent, CoreActorListener, CoreAttentionBeginRefresh, CoreAttentionFilterResult,
    CoreCatalogPushDecision, CoreCatalogSessionDelta, CoreDomainSlotTicket,
    CorePendingConnectDispatch, CorePendingPostConnectAction, CoreRemoteMetaDispatchResult,
    CoreRemoteMetaOutcome, CoreRemoteMetaOverride, CoreRemoteMetaQueuedOp, CoreRemoteMetaRequest,
    CoreSilentSnapshotDecision, CoreSlotTicket,
};
