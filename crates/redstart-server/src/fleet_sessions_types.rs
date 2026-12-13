//! Shared DTOs and pure sorting/grouping helpers for unified cross-host sessions and Smart `+ New`
//! session launching (`fleet_sessions.rs` and `fleet_launch.rs`).

use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::fleet_aggregate::FleetHostError;
use crate::host_manifest::ManifestAgentSummary;
use crate::registry::AgentActiveTurn;

/// One session entry returned by `GET /api/sessions/all` for a single host across all agents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostAgentSessionEntry {
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub updated_at: i64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub active_turn: Option<AgentActiveTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_count: Option<u32>,
}

/// Response returned by `GET /api/sessions/all` (single host, all configured agents).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostAllSessionsResponse {
    pub host_id: String,
    pub host_name: String,
    pub default_agent_id: String,
    #[serde(default)]
    pub catalog_rev: u64,
    pub sessions: Vec<HostAgentSessionEntry>,
}

/// One unified session entry tagged with its owning host and agent (`GET /api/fleet/sessions`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedSessionItem {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub is_self: bool,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub updated_at: i64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub active_turn: Option<AgentActiveTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_count: Option<u32>,
}

/// Summary of an available host filter pill in the unified menu.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSessionHostSummary {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub reachable: bool,
}

/// Summary of an available agent filter pill in the unified menu.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSessionAgentSummary {
    pub id: String,
    pub label: String,
}

/// Aggregated cross-host + cross-agent recent sessions (`GET /api/fleet/sessions`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSessionsResponse {
    pub self_host_id: String,
    pub self_host_name: String,
    #[serde(default)]
    pub catalog_rev: u64,
    pub host_count: usize,
    pub reachable_hosts: usize,
    pub has_multiple_hosts: bool,
    pub hosts: Vec<FleetSessionHostSummary>,
    pub agents: Vec<FleetSessionAgentSummary>,
    pub sessions: Vec<UnifiedSessionItem>,
    pub errors: Vec<FleetHostError>,
}

/// Request payload for `POST /api/sessions/create`.
#[derive(Debug, Clone, Deserialize)]
pub struct CreateSessionRequest {
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

/// Response payload for `POST /api/sessions/create`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSessionResponse {
    pub session_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub cwd: String,
}

/// Host entry exposed to the Smart `+ New` launcher.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchHostInfo {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub role: String,
    pub os: String,
    pub arch: String,
    pub online: bool,
    pub can_wake: bool,
    pub web_url: String,
    pub ws_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cwd: Option<String>,
    pub agents: Vec<ManifestAgentSummary>,
}

/// One host location where a unified repository exists.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoHostLocation {
    pub host_id: String,
    pub host_name: String,
    pub is_self: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub online: bool,
    pub can_wake: bool,
    pub role: String,
    pub score: i32,
    pub agents: Vec<String>,
}

/// Deduplicated repository across the fleet with a recommended default host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedLaunchRepo {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_remote_url: Option<String>,
    pub recommended_host_id: String,
    pub locations: Vec<RepoHostLocation>,
}

/// Response payload for `GET /api/fleet/launch-targets`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchTargetsResponse {
    pub self_host_id: String,
    pub self_host_name: String,
    pub has_multiple_hosts: bool,
    pub hosts: Vec<LaunchHostInfo>,
    pub repos: Vec<UnifiedLaunchRepo>,
}

/// Request payload for `POST /api/fleet/launch`.
#[derive(Debug, Clone, Deserialize)]
pub struct FleetLaunchRequest {
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub wake_if_offline: bool,
}

/// Response payload for `POST /api/fleet/launch`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetLaunchResponse {
    pub is_self: bool,
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub host_ws_url: String,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: Option<String>,
    pub cwd: String,
    pub waking: bool,
}

/// Normalizes a Git remote URL (SSH or HTTPS) to a canonical `host/owner/repo` grouping key.
#[must_use]
pub fn normalize_repo_grouping_key(git_remote: Option<&str>, fallback_name: &str) -> String {
    if let Some(raw) = git_remote.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .or_else(|| raw.strip_prefix("ssh://"))
            .unwrap_or(raw);
        let without_user = stripped.split_once('@').map_or(stripped, |(_, rest)| rest);
        let normalized = without_user
            .replacen(':', "/", 1)
            .trim_end_matches('/')
            .to_ascii_lowercase();
        let without_git = normalized.strip_suffix(".git").unwrap_or(&normalized);
        if !without_git.is_empty() {
            return format!("git:{without_git}");
        }
    }
    format!("name:{}", fallback_name.trim().to_ascii_lowercase())
}

/// Deterministic recommendation score for picking the default host for a repository.
#[must_use]
#[allow(clippy::fn_params_excessive_bools)]
pub fn score_launch_location(
    online: bool,
    can_wake: bool,
    role: &str,
    has_agents: bool,
    is_self: bool,
) -> i32 {
    let mut score = 0_i32;
    if online {
        score += 100;
    } else if can_wake {
        score += 10;
    }
    if role != "sandbox" {
        score += 20;
    }
    if has_agents {
        score += 30;
    }
    if is_self {
        score += 5;
    }
    score
}

/// Result of collecting and enriching one running agent's session catalog on this host.
pub(crate) struct RunningAgentCatalog {
    pub(crate) agent_id: String,
    pub(crate) agent_label: String,
    pub(crate) raw_ids: Vec<String>,
    pub(crate) hidden_ids: Vec<String>,
    pub(crate) loaded: std::collections::HashSet<String>,
    pub(crate) merged: Vec<crate::session_catalog::CatalogSessionEntry>,
}

pub(crate) fn entry_from_catalog(
    agent_id: &str,
    agent_label: &str,
    e: crate::session_catalog::CatalogSessionEntry,
) -> HostAgentSessionEntry {
    HostAgentSessionEntry {
        agent_id: agent_id.to_owned(),
        agent_label: agent_label.to_owned(),
        session_id: e.session_id,
        title: e.title,
        cwd: e.cwd,
        updated_at: e.updated_at,
        pinned: e.pinned,
        archived: e.archived,
        active_turn: e.active_turn,
        live_state: e.live_state,
        message_count: e.message_count,
        revision_count: e.revision_count,
    }
}

pub(crate) fn sort_unified_sessions(items: &mut [UnifiedSessionItem]) {
    items.sort_by(|a, b| {
        let live_a = crate::session_omp_enrich::live_state_rank(
            a.active_turn.is_some(),
            a.live_state.as_deref(),
        );
        let live_b = crate::session_omp_enrich::live_state_rank(
            b.active_turn.is_some(),
            b.live_state.as_deref(),
        );
        live_b
            .cmp(&live_a)
            .then_with(|| b.pinned.cmp(&a.pinned))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
}

pub(crate) fn sort_host_entries(items: &mut [HostAgentSessionEntry]) {
    items.sort_by(|a, b| {
        let live_a = crate::session_omp_enrich::live_state_rank(
            a.active_turn.is_some(),
            a.live_state.as_deref(),
        );
        let live_b = crate::session_omp_enrich::live_state_rank(
            b.active_turn.is_some(),
            b.live_state.as_deref(),
        );
        live_b
            .cmp(&live_a)
            .then_with(|| b.pinned.cmp(&a.pinned))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
}

/// Parses the inbound `X-Redstart-Fleet-Hop` header (defaults to `0`; fails closed to `u8::MAX` on malformed/duplicate/comma values).
#[must_use]
pub fn parse_fleet_hop(headers: &HeaderMap) -> u8 {
    let mut max_hop: Option<u8> = None;
    for val in headers.get_all("x-redstart-fleet-hop") {
        let Ok(raw) = val.to_str() else {
            return u8::MAX;
        };
        let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
        if parts.is_empty() || parts.iter().any(|s| s.is_empty()) {
            return u8::MAX;
        }
        for part in parts {
            let Ok(parsed) = part.parse::<u8>() else {
                return u8::MAX;
            };
            max_hop = Some(max_hop.map_or(parsed, |cur| cur.max(parsed)));
        }
    }
    max_hop.unwrap_or(0)
}
