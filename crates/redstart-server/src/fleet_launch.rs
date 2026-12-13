//! Smart host-agnostic `+ New` session launcher (`GET /api/fleet/launch-targets` &
//! `POST /api/fleet/launch`).

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use futures_util::stream::{self, StreamExt};
use serde_json::json;

use crate::auth::{CapabilitySet, RequestAuth};
use crate::fleet_aggregate::{MAX_FLEET_CONCURRENCY, effective_self_identity, enabled_peers};
use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
pub use crate::fleet_sessions_types::{
    CreateSessionRequest, CreateSessionResponse, FleetLaunchRequest, FleetLaunchResponse,
    LaunchHostInfo, LaunchTargetsResponse, RepoHostLocation, UnifiedLaunchRepo,
    normalize_repo_grouping_key, score_launch_location,
};
use crate::fleet_store::FleetPeerRecord;
use crate::fleet_wol::send_wol_magic_packet;
use crate::host_manifest::{ManifestRepoSummary, build_host_manifest};
use crate::mcp_fleet::parse_fleet_hop;
use crate::mesh_registry::VerifiedMeshPeer;
use crate::server::RouterState;
use crate::session_create::{create_session_handler, resolve_session_create_cwd};

const REMOTE_LAUNCH_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_REMOTE_LAUNCH_BYTES: usize = 64 * 1024;

fn match_mesh_for_peer<'a>(
    peer: &FleetPeerRecord,
    mesh: &'a [VerifiedMeshPeer],
) -> Option<&'a VerifiedMeshPeer> {
    if let Some(hid) = peer.host_id.as_deref()
        && let Some(found) = mesh.iter().find(|m| m.host_id.eq_ignore_ascii_case(hid))
    {
        return Some(found);
    }
    if let Some(dns) = peer.tailnet_dns_name.as_deref()
        && let Some(found) = mesh.iter().find(|m| m.dns_name.eq_ignore_ascii_case(dns))
    {
        return Some(found);
    }
    mesh.iter().find(|m| {
        m.web_url
            .trim_end_matches('/')
            .eq_ignore_ascii_case(peer.web_url.trim_end_matches('/'))
    })
}

fn add_repos_from_host(
    buckets: &mut BTreeMap<String, (String, Option<String>, Vec<RepoHostLocation>)>,
    host: &LaunchHostInfo,
    repos: &[ManifestRepoSummary],
) {
    let agent_ids: Vec<String> = host.agents.iter().map(|a| a.id.clone()).collect();
    let score = score_launch_location(
        host.online,
        host.can_wake,
        &host.role,
        !agent_ids.is_empty(),
        host.is_self,
    );
    for repo in repos {
        let key = normalize_repo_grouping_key(repo.git_remote_url.as_deref(), &repo.name);
        let entry = buckets
            .entry(key)
            .or_insert_with(|| (repo.name.clone(), repo.git_remote_url.clone(), Vec::new()));
        if entry.1.is_none() && repo.git_remote_url.is_some() {
            entry.1.clone_from(&repo.git_remote_url);
        }
        if !entry
            .2
            .iter()
            .any(|l| l.host_id == host.host_id && l.path == repo.path)
        {
            entry.2.push(RepoHostLocation {
                host_id: host.host_id.clone(),
                host_name: host.host_name.clone(),
                is_self: host.is_self,
                path: repo.path.clone(),
                branch: repo.branch.clone(),
                online: host.online,
                can_wake: host.can_wake,
                role: host.role.clone(),
                score,
                agents: agent_ids.clone(),
            });
        }
    }
}

async fn resolve_peer_launch_host(
    peer: &FleetPeerRecord,
    host_id: String,
    mesh: &[VerifiedMeshPeer],
    self_host_id: &str,
) -> (LaunchHostInfo, Vec<ManifestRepoSummary>, Option<String>) {
    let mm = match_mesh_for_peer(peer, mesh);
    let probed = match mm {
        None => crate::fleet_matrix::probe_peer_manifest(peer, self_host_id).await,
        Some(_) => None,
    };
    let mf = mm.and_then(|m| m.manifest.as_ref()).or(probed.as_ref());
    let canonical_id = mm
        .map(|m| m.host_id.clone())
        .or_else(|| mf.map(|m| m.host_id.trim().to_owned()))
        .filter(|s| !s.is_empty());
    let pick = |a: Option<&str>, b: Option<&str>, fb: &str| a.or(b).unwrap_or(fb).to_owned();
    let info = LaunchHostInfo {
        host_id,
        host_name: peer.name.clone(),
        is_self: false,
        role: peer.role.clone().unwrap_or_else(|| {
            pick(
                mm.map(|m| m.role.as_str()),
                mf.map(|m| m.role.as_str()),
                "host",
            )
        }),
        os: pick(mm.map(|m| m.os.as_str()), mf.map(|m| m.os.as_str()), ""),
        arch: pick(mm.map(|m| m.arch.as_str()), mf.map(|m| m.arch.as_str()), ""),
        online: mm.is_some() || probed.is_some(),
        can_wake: peer.mac_address.is_some(),
        web_url: peer.web_url.clone(),
        ws_url: peer.ws_url.clone(),
        default_cwd: mf.and_then(|m| m.repos.first().map(|r| r.path.clone())),
        agents: mf.map_or_else(Vec::new, |m| m.agents.clone()),
    };
    (
        info,
        mf.map_or_else(Vec::new, |m| m.repos.clone()),
        canonical_id,
    )
}

async fn collect_peer_launch_hosts(
    peers: &[FleetPeerRecord],
    mesh: &[VerifiedMeshPeer],
    self_host_id: &str,
) -> Vec<(LaunchHostInfo, Vec<ManifestRepoSummary>)> {
    let mut seen_host_ids: HashSet<String> = HashSet::from([self_host_id.to_ascii_lowercase()]);
    let mut candidates = Vec::new();
    for peer in peers {
        let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
        if seen_host_ids.insert(host_id.to_ascii_lowercase()) {
            candidates.push((candidates.len(), peer.clone(), host_id));
        }
    }
    let mut resolved: Vec<_> = stream::iter(candidates)
        .map(|(idx, peer, host_id)| async move {
            (
                idx,
                resolve_peer_launch_host(&peer, host_id, mesh, self_host_id).await,
            )
        })
        .buffer_unordered(MAX_FLEET_CONCURRENCY)
        .collect()
        .await;
    resolved.sort_by_key(|(idx, _)| *idx);
    let mut out = Vec::with_capacity(resolved.len());
    for (_, (info, repos, canonical_id)) in resolved {
        if let Some(cid) = canonical_id {
            let lower = cid.to_ascii_lowercase();
            if lower != info.host_id.to_ascii_lowercase() && !seen_host_ids.insert(lower) {
                continue;
            }
        }
        out.push((info, repos));
    }
    out
}
/// `GET /api/fleet/launch-targets` — returns hosts, agents, and deduplicated cross-host repos.
pub(crate) async fn launch_targets_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_READ.union(CapabilitySet::SESSIONS)) {
        return err.into_response();
    }

    let self_manifest = build_host_manifest(&state, &auth).await;
    let default_cwd = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let self_host = LaunchHostInfo {
        host_id: self_manifest.host_id.clone(),
        host_name: self_manifest.host_name.clone(),
        is_self: true,
        role: self_manifest.role.clone(),
        os: self_manifest.os.clone(),
        arch: self_manifest.arch.clone(),
        online: true,
        can_wake: false,
        web_url: self_manifest.web_url.clone(),
        ws_url: self_manifest.ws_url.clone(),
        default_cwd,
        agents: self_manifest.agents.clone(),
    };

    let mut hosts = vec![self_host.clone()];
    let mut repo_buckets: BTreeMap<String, (String, Option<String>, Vec<RepoHostLocation>)> =
        BTreeMap::new();
    add_repos_from_host(&mut repo_buckets, &self_host, &self_manifest.repos);

    let sync_epoch = state.app.registry.begin_remote_sync();
    let peers = enabled_peers(&state).await;
    let mesh = state.mesh.cached_peers();
    for (info, repos) in collect_peer_launch_hosts(&peers, &mesh, &self_host.host_id).await {
        add_repos_from_host(&mut repo_buckets, &info, &repos);
        hosts.push(info);
    }
    let latest_peers = enabled_peers(&state).await;
    if crate::remote_agent_catalog::sync_remote_agents_from_launch_hosts(
        &state.app.registry,
        &latest_peers,
        &self_host,
        &hosts,
        Some(sync_epoch),
    ) && let Some(self_entry) = hosts.first_mut()
    {
        self_entry.agents = build_host_manifest(&state, &auth).await.agents;
    }

    let mut repos: Vec<UnifiedLaunchRepo> = repo_buckets
        .into_iter()
        .filter_map(|(key, (name, git_remote_url, mut locations))| {
            locations.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| a.host_name.to_lowercase().cmp(&b.host_name.to_lowercase()))
            });
            let recommended_host_id = locations.first()?.host_id.clone();
            Some(UnifiedLaunchRepo {
                key,
                name,
                git_remote_url,
                recommended_host_id,
                locations,
            })
        })
        .collect();
    repos.sort_by(|a, b| {
        b.locations
            .len()
            .cmp(&a.locations.len())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let has_multiple_hosts = hosts.len() > 1;
    Json(LaunchTargetsResponse {
        self_host_id: self_manifest.host_id,
        self_host_name: self_manifest.host_name,
        has_multiple_hosts,
        hosts,
        repos,
    })
    .into_response()
}

/// `POST /api/fleet/launch` — creates a session on self or a verified enabled sibling host.
#[allow(clippy::too_many_lines)]
pub(crate) async fn fleet_launch_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Json(req): Json<FleetLaunchRequest>,
) -> impl IntoResponse {
    if parse_fleet_hop(&headers) >= 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "fleet launch is single-hop only" })),
        )
            .into_response();
    }

    let self_id = effective_self_identity(&state);
    let target_host = req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let is_self = target_host.is_none_or(|id| {
        id.eq_ignore_ascii_case("self") || id.eq_ignore_ascii_case(&self_id.host_id)
    });

    if is_self {
        return handle_self_launch(state, auth, req, self_id).await;
    }

    if let Err(err) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::SESSIONS)) {
        return err.into_response();
    }

    let wanted = target_host.unwrap_or_default();
    let Some(peer) = enabled_peers(&state).await.into_iter().find(|p| {
        p.id.eq_ignore_ascii_case(wanted)
            || p.host_id
                .as_deref()
                .is_some_and(|hid| hid.eq_ignore_ascii_case(wanted))
    }) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("unknown or disabled target host `{wanted}`") })),
        )
            .into_response();
    };

    let url = match peer_endpoint_url(&peer, "/api/sessions/create") {
        Ok(u) => u,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("invalid peer endpoint: {err}") })),
            )
                .into_response();
        }
    };
    let mut peer_hdrs = match peer_headers(&peer, Some(&self_id.host_id)) {
        Ok(h) => h,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("invalid peer headers: {err}") })),
            )
                .into_response();
        }
    };
    if let Ok(v) = reqwest::header::HeaderValue::from_str("1") {
        peer_hdrs.insert("x-redstart-fleet-hop", v);
    }
    let payload = json!({
        "agent_id": req.agent_id,
        "cwd": req.cwd,
        "title": req.title,
    });
    let host_id = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());

    match peer_http_client()
        .post(&url)
        .headers(peer_hdrs)
        .timeout(REMOTE_LAUNCH_TIMEOUT)
        .json(&payload)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let bytes = match read_bounded_bytes(resp, MAX_REMOTE_LAUNCH_BYTES).await {
                Ok(b) => b,
                Err(err) => {
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "error": format!("peer response invalid: {err}") })),
                    )
                        .into_response();
                }
            };
            let created: CreateSessionResponse = match serde_json::from_slice(&bytes) {
                Ok(c) => c,
                Err(err) => {
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "error": format!("peer returned malformed JSON: {err}") })),
                    )
                        .into_response();
                }
            };
            Json(FleetLaunchResponse {
                is_self: false,
                host_id,
                host_name: peer.name,
                host_web_url: peer.web_url,
                host_ws_url: peer.ws_url,
                agent_id: created.agent_id,
                agent_label: created.agent_label,
                session_id: Some(created.session_id),
                cwd: created.cwd,
                waking: false,
            })
            .into_response()
        }
        Ok(resp) => {
            let status = resp.status();
            let err_bytes = read_bounded_bytes(resp, 4096).await.unwrap_or_default();
            let msg = serde_json::from_slice::<serde_json::Value>(&err_bytes)
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
                .unwrap_or_else(|| format!("peer returned HTTP {status}"));
            (StatusCode::BAD_GATEWAY, Json(json!({ "error": msg }))).into_response()
        }
        Err(err) => {
            if req.wake_if_offline
                && !err.is_timeout()
                && let Some(mac) = peer.mac_address.as_deref()
            {
                if let Err(cap_err) = auth.require_json(CapabilitySet::HOST_OPS) {
                    return cap_err.into_response();
                }
                if let Err(wol_err) =
                    send_wol_magic_packet(mac, peer.wol_broadcast.as_deref()).await
                {
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "error": format!("Wake-on-LAN failed: {wol_err}") })),
                    )
                        .into_response();
                }
                return (
                    StatusCode::ACCEPTED,
                    Json(FleetLaunchResponse {
                        is_self: false,
                        host_id,
                        host_name: peer.name,
                        host_web_url: peer.web_url,
                        host_ws_url: peer.ws_url,
                        agent_id: req.agent_id.unwrap_or_default(),
                        agent_label: String::new(),
                        session_id: None,
                        cwd: req.cwd.unwrap_or_default(),
                        waking: true,
                    }),
                )
                    .into_response();
            }
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("target host unreachable: {err}") })),
            )
                .into_response()
        }
    }
}

async fn handle_self_launch(
    state: RouterState,
    auth: crate::auth::AuthPrincipal,
    req: FleetLaunchRequest,
    self_id: crate::host_identity::HostIdentity,
) -> axum::response::Response {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let fallback_cwd = std::env::current_dir()
        .ok()
        .map_or_else(|| "/".to_owned(), |p| p.to_string_lossy().into_owned());
    if let Err(msg) = resolve_session_create_cwd(req.cwd.as_deref(), &fallback_cwd) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
    }
    let resp = create_session_handler(
        State(state),
        RequestAuth(auth),
        Json(CreateSessionRequest {
            agent_id: req.agent_id,
            cwd: req.cwd,
            title: req.title,
        }),
    )
    .await
    .into_response();
    if !resp.status().is_success() {
        return resp;
    }
    let body = match axum::body::to_bytes(resp.into_body(), MAX_REMOTE_LAUNCH_BYTES).await {
        Ok(b) => b,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };
    let created: CreateSessionResponse = match serde_json::from_slice(&body) {
        Ok(c) => c,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };
    Json(FleetLaunchResponse {
        is_self: true,
        host_id: self_id.host_id,
        host_name: self_id.host_name,
        host_web_url: self_id.web_url,
        host_ws_url: self_id.public_url,
        agent_id: created.agent_id,
        agent_label: created.agent_label,
        session_id: Some(created.session_id),
        cwd: created.cwd,
        waking: false,
    })
    .into_response()
}
