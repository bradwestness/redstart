//! `UniFFI` records for the unified multi-host fleet menu (`/api/fleet/sessions`,
//! `/api/fleet/launch-targets`, `/api/fleet/launch`, `/api/fleet/sessions/meta`), host manifest
//! (`/api/host/manifest`), and tailnet host discovery (`/api/hosts`).

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSessionHost {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub reachable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSessionAgent {
    pub id: String,
    pub label: String,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreUnifiedSession {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub is_self: bool,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
    pub pinned: bool,
    pub archived: bool,
    pub active_turn_label: Option<String>,
    pub live_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSessionHostError {
    pub host_id: String,
    pub host_name: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetSessionsSnapshot {
    pub self_host_id: String,
    pub self_host_name: String,
    pub has_multiple_hosts: bool,
    pub hosts: Vec<CoreFleetSessionHost>,
    pub agents: Vec<CoreFleetSessionAgent>,
    pub sessions: Vec<CoreUnifiedSession>,
    pub errors: Vec<CoreFleetSessionHostError>,
    pub catalog_rev: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreLaunchAgent {
    pub id: String,
    pub name: String,
    pub running: bool,
    pub is_default: bool,
    pub remote_host_id: Option<String>,
    pub remote_host_name: Option<String>,
    pub remote_agent_id: Option<String>,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreLaunchHost {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub role: String,
    pub online: bool,
    pub can_wake: bool,
    pub web_url: String,
    pub ws_url: String,
    pub default_cwd: Option<String>,
    pub agents: Vec<CoreLaunchAgent>,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRepoHostLocation {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub path: String,
    pub branch: Option<String>,
    pub online: bool,
    pub can_wake: bool,
    pub score: i32,
    pub agents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreUnifiedLaunchRepo {
    pub key: String,
    pub name: String,
    pub git_remote_url: Option<String>,
    pub recommended_host_id: String,
    pub locations: Vec<CoreRepoHostLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreLaunchTargetsSnapshot {
    pub self_host_id: String,
    pub self_host_name: String,
    pub has_multiple_hosts: bool,
    pub hosts: Vec<CoreLaunchHost>,
    pub repos: Vec<CoreUnifiedLaunchRepo>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFleetLaunchResult {
    pub is_self: bool,
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub agent_id: String,
    pub session_id: Option<String>,
    pub cwd: String,
    pub waking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteSessionMetaResult {
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreHostManifest {
    pub host_id: String,
    pub host_name: String,
    pub role: String,
    pub tailscale_auth_mode: String,
    pub tailscale_auth_active: bool,
    pub tailscale_tags: Vec<String>,
    pub caller_auth_kind: String,
    pub caller_login: Option<String>,
    pub caller_node_name: Option<String>,
    pub caller_capabilities: Vec<String>,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTailnetDiscoveredHost {
    pub host_name: String,
    pub dns_name: String,
    pub os: String,
    pub web_url: String,
    pub ws_url: String,
    pub auth_required: bool,
    pub agent_running: bool,
    pub online: bool,
    pub relay: Option<String>,
    pub tailscale_auth: bool,
    pub host_id: Option<String>,
    pub role: Option<String>,
    pub tags: Vec<String>,
    pub mesh_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTailnetHostsSnapshot {
    pub self_host_id: Option<String>,
    pub self_host_name: Option<String>,
    pub self_tailnet_dns_name: Option<String>,
    pub tailnet_name: Option<String>,
    pub tailscale_available: bool,
    pub discovered_peers: Vec<CoreTailnetDiscoveredHost>,
}
