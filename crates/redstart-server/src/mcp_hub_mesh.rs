//! Tailnet-wide auto-shared MCP Hub discovery, conflict/provider resolution,
//! local remote-override persistence, and single-hop Tailscale proxy forwarding.

use std::collections::HashMap;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use crate::fleet_aggregate::{effective_self_identity, enabled_peers};
use crate::fleet_store::{FleetPeerRecord, now_epoch_secs};
use crate::mcp_hub_cache::replace_remote_hub_servers;
use crate::mcp_hub_store::{
    HubInjectableServer, McpHubServerRecord, list_mcp_hub_servers, normalize_hub_server_id,
};
use crate::mesh_registry::VerifiedMeshPeer;
use crate::server::RouterState;

const MAX_SHARED_MCP_PER_PEER: usize = 32;
static REMOTE_MCP_SYNC_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Persisted per-host override for a mesh-shared remote MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMcpOverrideRecord {
    pub server_id: String,
    pub enabled: bool,
    pub preferred_host_id: Option<String>,
    pub updated_at: i64,
}

/// Request payload for `POST /api/mcp-hub/remote/{id}`.
#[derive(Debug, Clone, Deserialize)]
pub struct UpsertRemoteMcpOverrideRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub preferred_host_id: Option<String>,
}

/// Client-safe descriptor for one online sibling host offering a shared MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSharedMcpProvider {
    pub host_id: String,
    pub host_name: String,
    pub status: String,
    pub needs_reconnect: bool,
    pub attach_default: bool,
    pub require_approval_count: usize,
}

/// Unified client-safe descriptor for a mesh-shared MCP server available on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSharedMcpPublic {
    pub id: String,
    pub name: String,
    pub active_host_id: String,
    pub active_host_name: String,
    #[serde(skip)]
    pub active_proxy_url: String,
    pub providers: Vec<RemoteSharedMcpProvider>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_host_id: Option<String>,
    pub status: String,
    pub needs_reconnect: bool,
    pub attach_default: bool,
    pub require_approval_count: usize,
    pub proxy_path: String,
}

/// Combined view of resolved remote shared MCP servers and local-override metadata.
#[derive(Debug, Clone, Default)]
pub struct ResolvedMeshMcpView {
    pub remote_servers: Vec<RemoteSharedMcpPublic>,
    pub overridden_by_local: HashMap<String, Vec<String>>,
}

/// Lists all locally persisted remote-MCP overrides keyed by `server_id`.
pub async fn list_remote_mcp_overrides(
    pool: &SqlitePool,
) -> Result<HashMap<String, RemoteMcpOverrideRecord>> {
    let rows = sqlx::query(
        "SELECT server_id, enabled, preferred_host_id, updated_at FROM mcp_hub_remote_overrides",
    )
    .fetch_all(pool)
    .await?;
    let mut out = HashMap::with_capacity(rows.len());
    for row in rows {
        let server_id: String = row.get("server_id");
        out.insert(
            server_id.clone(),
            RemoteMcpOverrideRecord {
                server_id,
                enabled: row.get::<i64, _>("enabled") != 0,
                preferred_host_id: row.get("preferred_host_id"),
                updated_at: row.get("updated_at"),
            },
        );
    }
    Ok(out)
}

/// Upserts a local override (`enabled` / `preferred_host_id`) for a remote mesh-shared MCP server.
pub async fn upsert_remote_mcp_override(
    pool: &SqlitePool,
    raw_server_id: &str,
    req: &UpsertRemoteMcpOverrideRequest,
) -> Result<RemoteMcpOverrideRecord> {
    let server_id = normalize_hub_server_id(raw_server_id)?;
    let now = now_epoch_secs();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = sqlx::query(
        "SELECT enabled, preferred_host_id FROM mcp_hub_remote_overrides WHERE server_id = ?1",
    )
    .bind(&server_id)
    .fetch_optional(&mut *tx)
    .await?;

    let prev_enabled = existing
        .as_ref()
        .is_none_or(|r| r.get::<i64, _>("enabled") != 0);
    let prev_preferred: Option<String> = existing
        .as_ref()
        .and_then(|r| r.get::<Option<String>, _>("preferred_host_id"));

    let enabled = req.enabled.unwrap_or(prev_enabled);
    let preferred_host_id = match req.preferred_host_id.as_deref() {
        None => prev_preferred,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if redstart_protocol::is_valid_host_id(trimmed) {
                Some(trimmed.to_owned())
            } else {
                bail!("invalid preferred_host_id");
            }
        }
    };

    sqlx::query(
        "INSERT INTO mcp_hub_remote_overrides (server_id, enabled, preferred_host_id, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(server_id) DO UPDATE SET
            enabled = excluded.enabled,
            preferred_host_id = excluded.preferred_host_id,
            updated_at = excluded.updated_at",
    )
    .bind(&server_id)
    .bind(i64::from(enabled))
    .bind(&preferred_host_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(RemoteMcpOverrideRecord {
        server_id,
        enabled,
        preferred_host_id,
        updated_at: now,
    })
}

#[derive(Debug, Clone)]
struct CandidateProvider {
    provider: RemoteSharedMcpProvider,
    display_name: String,
    proxy_url: String,
}

/// Anchors a peer's MCP proxy URL strictly to its verified `web_url` + validated `server_id`,
/// never trusting any remote-advertised `proxy_url`.
#[must_use]
pub fn build_verified_peer_mcp_proxy_url(peer_web_url: &str, server_id: &str) -> Option<String> {
    let trimmed = peer_web_url.trim().trim_end_matches('/');
    let base = trimmed.strip_suffix("/ui").unwrap_or(trimmed);
    let parsed = reqwest::Url::parse(base).ok()?;
    let scheme = parsed.scheme();
    let host = parsed.host_str()?;
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback());
    if scheme != "https" && !(scheme == "http" && is_loopback) {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(format!("{base}/mcp-proxy/{server_id}"))
}

fn sanitize_remote_display_name(raw: &str, fallback_id: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback_id.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn normalize_remote_status(raw: &str) -> String {
    match raw.trim() {
        "connected" | "" => "connected".to_owned(),
        "ready" => "ready".to_owned(),
        "auth_expired" => "auth_expired".to_owned(),
        _ => "needs_auth".to_owned(),
    }
}

fn is_healthy_status(status: &str) -> bool {
    matches!(status, "connected" | "ready")
}

/// Resolves mesh-shared MCP servers from enabled non-sandbox peers, collapsing multi-host
/// collisions into one entry per `server_id` and letting enabled local servers win cleanly.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn resolve_mesh_shared_mcp<S: std::hash::BuildHasher>(
    local_servers: &[McpHubServerRecord],
    effective_enabled_peers: &[FleetPeerRecord],
    mesh_peers: &[VerifiedMeshPeer],
    overrides: &HashMap<String, RemoteMcpOverrideRecord, S>,
    self_host_id: &str,
) -> ResolvedMeshMcpView {
    let enabled_non_sandbox: HashMap<String, &FleetPeerRecord> = effective_enabled_peers
        .iter()
        .filter(|p| p.enabled && p.role.as_deref() != Some("sandbox"))
        .filter_map(|p| {
            p.host_id
                .as_deref()
                .map(|hid| (hid.to_ascii_lowercase(), p))
        })
        .collect();

    let mut grouped: HashMap<String, Vec<CandidateProvider>> = HashMap::new();
    for mp in mesh_peers {
        if mp.role == "sandbox" || mp.host_id == self_host_id {
            continue;
        }
        let Some(effective_peer) = enabled_non_sandbox.get(&mp.host_id.to_ascii_lowercase()) else {
            continue;
        };
        let Some(manifest) = mp.manifest.as_ref() else {
            continue;
        };
        let mut seen_for_peer = std::collections::HashSet::new();
        for summary in manifest
            .shared_mcp_servers
            .iter()
            .take(MAX_SHARED_MCP_PER_PEER)
        {
            let Ok(id) = normalize_hub_server_id(&summary.id) else {
                continue;
            };
            if !seen_for_peer.insert(id.clone()) {
                continue;
            }
            let Some(proxy_url) = build_verified_peer_mcp_proxy_url(&mp.web_url, &id) else {
                continue;
            };
            let status = normalize_remote_status(&summary.status);
            let needs_reconnect = matches!(status.as_str(), "auth_expired" | "needs_auth");
            let display_name = sanitize_remote_display_name(&summary.name, &id);
            grouped.entry(id).or_default().push(CandidateProvider {
                provider: RemoteSharedMcpProvider {
                    host_id: mp.host_id.clone(),
                    host_name: effective_peer.name.clone(),
                    status,
                    needs_reconnect,
                    attach_default: summary.attach_default,
                    require_approval_count: summary.require_approval_count,
                },
                display_name,
                proxy_url,
            });
        }
    }

    let local_enabled_ids: std::collections::HashSet<&str> = local_servers
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.id.as_str())
        .collect();

    let mut remote_servers = Vec::new();
    let mut overridden_by_local: HashMap<String, Vec<String>> = HashMap::new();

    for (id, mut candidates) in grouped {
        candidates.sort_by(|a, b| {
            let a_ok = is_healthy_status(&a.provider.status);
            let b_ok = is_healthy_status(&b.provider.status);
            b_ok.cmp(&a_ok)
                .then_with(|| {
                    a.provider
                        .host_name
                        .to_ascii_lowercase()
                        .cmp(&b.provider.host_name.to_ascii_lowercase())
                })
                .then_with(|| a.provider.host_id.cmp(&b.provider.host_id))
        });

        if local_enabled_ids.contains(id.as_str()) {
            let hosts: Vec<String> = candidates
                .iter()
                .map(|c| c.provider.host_name.clone())
                .collect();
            overridden_by_local.insert(id, hosts);
            continue;
        }

        let ov = overrides.get(&id);
        let enabled = ov.is_none_or(|o| o.enabled);
        let preferred_host_id = ov.and_then(|o| o.preferred_host_id.clone());
        let active_idx = preferred_host_id
            .as_deref()
            .and_then(|pref| {
                candidates
                    .iter()
                    .position(|c| c.provider.host_id.eq_ignore_ascii_case(pref))
            })
            .unwrap_or(0);
        let active = &candidates[active_idx];
        let providers: Vec<RemoteSharedMcpProvider> =
            candidates.iter().map(|c| c.provider.clone()).collect();
        remote_servers.push(RemoteSharedMcpPublic {
            id: id.clone(),
            name: active.display_name.clone(),
            active_host_id: active.provider.host_id.clone(),
            active_host_name: active.provider.host_name.clone(),
            active_proxy_url: active.proxy_url.clone(),
            providers,
            enabled,
            preferred_host_id,
            status: active.provider.status.clone(),
            needs_reconnect: active.provider.needs_reconnect,
            attach_default: active.provider.attach_default,
            require_approval_count: active.provider.require_approval_count,
            proxy_path: format!("/mcp-proxy/{id}"),
        });
    }

    remote_servers.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });

    ResolvedMeshMcpView {
        remote_servers,
        overridden_by_local,
    }
}

/// Converts resolved remote shared MCP servers into injectable descriptors for `HUB_ATTACH_CACHE`.
#[must_use]
pub fn remote_servers_to_injectable(
    remote_servers: &[RemoteSharedMcpPublic],
) -> Vec<HubInjectableServer> {
    remote_servers
        .iter()
        .filter(|r| r.enabled && r.status != "needs_auth")
        .map(|r| HubInjectableServer {
            id: r.id.clone(),
            name: r.name.clone(),
            transport: "http".to_owned(),
            stdio_command: None,
            stdio_args: Vec::new(),
            attach_default: r.attach_default,
        })
        .collect()
}

/// Resolves the current host's mesh-shared MCP view and refreshes the remote `HUB_ATTACH_CACHE`.
pub(crate) async fn resolve_and_sync_mesh_mcp(
    state: &RouterState,
    pool: &SqlitePool,
    local_servers: &[McpHubServerRecord],
) -> ResolvedMeshMcpView {
    let _guard = REMOTE_MCP_SYNC_LOCK.lock().await;
    let effective = enabled_peers(state).await;
    let mesh_peers = state.mesh.cached_peers().await;
    let overrides = list_remote_mcp_overrides(pool).await.unwrap_or_default();
    let self_id = effective_self_identity(state).host_id;
    let view =
        resolve_mesh_shared_mcp(local_servers, &effective, &mesh_peers, &overrides, &self_id);
    replace_remote_hub_servers(remote_servers_to_injectable(&view.remote_servers));
    view
}

/// Background-safe remote MCP attach-cache refresh (called after mesh discovery ticks).
pub async fn sync_remote_mcp_attach_cache_from_db(
    pool: &SqlitePool,
    mesh_peers: &[VerifiedMeshPeer],
) {
    let _guard = REMOTE_MCP_SYNC_LOCK.lock().await;
    let local = list_mcp_hub_servers(pool).await.unwrap_or_default();
    let manual = crate::fleet_store::list_fleet_peers(pool)
        .await
        .unwrap_or_default();
    let self_id = crate::host_identity::current_host_identity().host_id;
    let effective = crate::mesh_merge::merge_effective_peers(manual, mesh_peers, &self_id, true);
    let overrides = list_remote_mcp_overrides(pool).await.unwrap_or_default();
    let view = resolve_mesh_shared_mcp(&local, &effective, mesh_peers, &overrides, &self_id);
    replace_remote_hub_servers(remote_servers_to_injectable(&view.remote_servers));
}
