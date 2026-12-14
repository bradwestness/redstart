//! `UniFFI` data models for Fleet Command Center & peer operations (`/api/fleet/*`).

use super::attention_models::CoreAttentionItem;
use crate::workspace_api_models::CoreScheduledTask;

/// Single fleet-aggregated Needs Attention Inbox item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetAttentionItem {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub is_self: bool,
    pub item: CoreAttentionItem,
}

/// Response from `GET /api/fleet/inbox`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetInboxResult {
    pub items: Vec<CoreFleetAttentionItem>,
    pub host_count: i32,
    pub reachable_hosts: i32,
}

/// Per-host health entry inside `GET /api/fleet/health`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreFleetHostHealth {
    pub peer_id: String,
    pub host_id: String,
    pub host_name: String,
    pub web_url: String,
    pub ws_url: String,
    pub is_self: bool,
    pub online: bool,
    pub latency_ms: Option<i64>,
    pub server_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub can_self_update: bool,
    pub host_os: Option<String>,
    pub cpu_usage_pct: Option<f64>,
    pub mem_used_mb: Option<i64>,
    pub mem_total_mb: Option<i64>,
    pub gpu_name: Option<String>,
    pub gpu_mem_used_mb: Option<i64>,
    pub gpu_mem_total_mb: Option<i64>,
    pub active_turns: i32,
    pub installed_agents: Vec<String>,
    pub running_agents: Vec<String>,
    pub can_wake: bool,
    pub mac_address: Option<String>,
    pub error: Option<String>,
}

/// Peer record returned by `GET/POST /api/fleet/peers`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetPeer {
    pub id: String,
    pub name: String,
    pub web_url: String,
    pub ws_url: String,
    pub host_id: Option<String>,
    pub tailnet_dns_name: Option<String>,
    pub has_token: bool,
    pub mac_address: Option<String>,
    pub wol_broadcast: Option<String>,
    pub can_wake: bool,
    pub enabled: bool,
    pub source: String,
    pub role: Option<String>,
    pub tailscale_tags: Vec<String>,
}

/// Request payload for `POST /api/fleet/peers`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSaveFleetPeerRequest {
    pub name: String,
    pub url_or_pairing: String,
    pub peer_token: Option<String>,
    pub mac_address: Option<String>,
    pub wol_broadcast: Option<String>,
    pub enabled: bool,
    pub host_id: Option<String>,
    pub tailnet_dns_name: Option<String>,
}

/// Request payload for `POST /api/fleet/inbox/permission`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetPermissionPayload {
    pub host_id: String,
    pub agent_id: String,
    pub session_id: String,
    pub request_id_json: String,
    pub option_id: Option<String>,
    pub cancelled: bool,
}

/// Scheduled task scoped to a fleet host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetScheduleItem {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    pub task: CoreScheduledTask,
}

/// Response from `GET /api/fleet/schedules`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSchedulesResult {
    pub schedules: Vec<CoreFleetScheduleItem>,
    pub host_count: i32,
    pub reachable_hosts: i32,
}

/// Single search match across fleet sessions.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSearchHit {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub is_self: bool,
    pub session_id: String,
    pub agent_id: Option<String>,
    pub session_title: Option<String>,
    pub cwd: Option<String>,
    pub snippet: String,
}

/// Response from `GET /api/fleet/search`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSearchResult {
    pub hits: Vec<CoreFleetSearchHit>,
    pub searched_hosts: i32,
}

/// Response from `POST /api/fleet/sync`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSyncResult {
    pub peers_synced: i32,
    pub peers_failed: i32,
}

/// Response from `POST /api/fleet/peers/{id}/wake`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetWakeResult {
    pub ok: bool,
    pub detail: String,
    pub relayed_via: Option<String>,
}

/// Per-host update outcome inside `POST /api/fleet/update`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetUpdateHostOutcome {
    pub host_id: String,
    pub host_name: String,
    pub ok: bool,
    pub status: String,
    pub detail: String,
}

/// Response from `POST /api/fleet/update`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetUpdateResult {
    pub summary: String,
    pub results: Vec<CoreFleetUpdateHostOutcome>,
}
