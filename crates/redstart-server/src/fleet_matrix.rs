//! Cross-OS Build/Verify Matrix routes, in-memory run tracker, and OS/arch host selector.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde_json::json;
use tokio::task::JoinSet;

use crate::auth::{AuthPrincipal, CapabilitySet, RequestAuth};
use crate::fleet_aggregate::{effective_self_identity, enabled_peers};
use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
use crate::fleet_matrix_exec::{matrix_exec_handler, matrix_fetch_artifact_handler};
use crate::fleet_matrix_run::launch_matrix_run;
use crate::fleet_matrix_types::{
    MAX_MATRIX_RUNS, MatrixLegResult, MatrixLegSpec, MatrixRunRequest, MatrixRunSnapshot,
    MatrixTargetHost, MatrixTargetsResponse, detect_repo_command_presets, normalize_arch_selector,
    normalize_os_selector,
};
use crate::fleet_store::{FleetPeerRecord, now_epoch_secs};
use crate::host_manifest::{HostManifestResponse, build_host_manifest};
use crate::mcp_fleet::parse_fleet_hop;
use crate::mesh_registry::VerifiedMeshPeer;
use crate::server::RouterState;
use crate::worktree_teleport_pack::inspect_source_repo;
use crate::worktree_teleport_types::teleport_repo_key;

const MAX_MATRIX_JSON_BYTES: usize = 512 * 1024;

/// Bounded in-memory tracker for live and recent cross-OS matrix verification runs.
#[derive(Clone, Default)]
pub(crate) struct MatrixRunStore {
    inner: Arc<Mutex<HashMap<String, MatrixRunSnapshot>>>,
}

impl MatrixRunStore {
    pub(crate) fn insert(&self, run: MatrixRunSnapshot) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.len() >= MAX_MATRIX_RUNS {
                let victim = guard
                    .iter()
                    .filter(|(_, r)| r.finished_at.is_some())
                    .min_by_key(|(_, r)| r.created_at)
                    .or_else(|| guard.iter().min_by_key(|(_, r)| r.created_at))
                    .map(|(k, _)| k.clone());
                if let Some(oldest) = victim {
                    guard.remove(&oldest);
                }
            }
            guard.insert(run.matrix_id.clone(), run);
        }
    }

    pub(crate) fn get(&self, matrix_id: &str) -> Option<MatrixRunSnapshot> {
        self.inner.lock().ok()?.get(matrix_id).cloned()
    }

    pub(crate) fn list(&self) -> Vec<MatrixRunSnapshot> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let mut items: Vec<MatrixRunSnapshot> = guard.values().cloned().collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        items
    }

    pub(crate) fn update_leg<F: FnOnce(&mut MatrixLegResult)>(
        &self,
        matrix_id: &str,
        leg_id: &str,
        f: F,
    ) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(run) = guard.get_mut(matrix_id)
        {
            if let Some(leg) = run.legs.iter_mut().find(|l| l.leg_id == leg_id) {
                f(leg);
            }
            run.recompute_overall_status(now_epoch_secs());
        }
    }
}

/// Returns Axum routes for `/api/fleet/matrix*` (root + `/acp`).
pub(crate) fn routes() -> Router<RouterState> {
    let inner = Router::new()
        .route("/api/fleet/matrix/targets", get(matrix_targets_handler))
        .route(
            "/api/fleet/matrix",
            get(list_matrix_runs_handler)
                .post(start_matrix_run_handler)
                .layer(DefaultBodyLimit::max(MAX_MATRIX_JSON_BYTES)),
        )
        .route("/api/fleet/matrix/{id}", get(get_matrix_run_handler))
        .route(
            "/api/fleet/matrix/exec",
            post(matrix_exec_handler).layer(DefaultBodyLimit::max(MAX_MATRIX_JSON_BYTES)),
        )
        .route(
            "/api/fleet/matrix/fetch-artifact",
            post(matrix_fetch_artifact_handler).layer(DefaultBodyLimit::max(MAX_MATRIX_JSON_BYTES)),
        );
    Router::new().merge(inner.clone()).nest("/acp", inner)
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

/// Candidate host metadata resolved for OS/arch matrix targeting.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedMatrixHost {
    pub(crate) target: MatrixTargetHost,
    pub(crate) peer: Option<FleetPeerRecord>,
    pub(crate) is_sandbox: bool,
}

fn match_mesh_peer<'a>(
    peer: &FleetPeerRecord,
    mesh: &'a [VerifiedMeshPeer],
) -> Option<&'a VerifiedMeshPeer> {
    mesh.iter().find(|m| {
        peer.host_id.as_deref().is_some_and(|hid| hid == m.host_id)
            || peer
                .tailnet_dns_name
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(&m.dns_name))
            || peer.name.eq_ignore_ascii_case(&m.host_name)
    })
}

pub(crate) async fn probe_peer_manifest(
    peer: &FleetPeerRecord,
    self_host_id: &str,
) -> Option<HostManifestResponse> {
    let url = peer_endpoint_url(peer, "/api/host/manifest").ok()?;
    let headers = peer_headers(peer, Some(self_host_id)).ok()?;
    let resp = peer_http_client()
        .get(&url)
        .headers(headers)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_bounded_bytes(resp, 128 * 1024).await.ok()?;
    let manifest: HostManifestResponse = serde_json::from_slice(&bytes).ok()?;
    if manifest.host_id.trim().eq_ignore_ascii_case(self_host_id) {
        return None;
    }
    Some(manifest)
}

/// Collects self + all enabled trusted/mesh peers with their OS, arch, agents, and repo presence.
pub(crate) async fn collect_matrix_hosts(
    state: &RouterState,
    auth: &AuthPrincipal,
    repo_key: Option<&str>,
) -> Vec<ResolvedMatrixHost> {
    let self_id = effective_self_identity(state);
    let self_manifest = build_host_manifest(state, auth).await;
    let self_repo = repo_key.and_then(|wanted| {
        self_manifest
            .repos
            .iter()
            .find(|r| teleport_repo_key(r.git_remote_url.as_deref(), &r.name) == wanted)
    });

    let mut out = vec![ResolvedMatrixHost {
        target: MatrixTargetHost {
            host_id: self_id.host_id.clone(),
            host_name: self_id.host_name.clone(),
            host_web_url: self_id.web_url.clone(),
            is_self: true,
            online: true,
            os: self_manifest.os,
            arch: self_manifest.arch,
            has_repo: self_repo.is_some(),
            repo_path: self_repo.map(|r| r.path.clone()),
            agents: self_manifest.agents.into_iter().map(|a| a.id).collect(),
        },
        peer: None,
        is_sandbox: false,
    }];

    let peers = enabled_peers(state).await;
    let mesh_peers = state.mesh.cached_peers().await;
    let mut set = JoinSet::new();
    for peer in peers {
        let mesh_match = match_mesh_peer(&peer, &mesh_peers).cloned();
        let origin_host_id = self_id.host_id.clone();
        let wanted_key = repo_key.map(str::to_owned);
        set.spawn(async move {
            let manifest = match mesh_match.as_ref().and_then(|m| m.manifest.clone()) {
                Some(m) => Some(m),
                None => probe_peer_manifest(&peer, &origin_host_id).await,
            };
            let online = manifest.is_some() || mesh_match.is_some();
            let os = manifest
                .as_ref()
                .map(|m| m.os.clone())
                .or_else(|| mesh_match.as_ref().map(|m| m.os.clone()))
                .unwrap_or_else(|| "unknown".to_owned());
            let arch = manifest
                .as_ref()
                .map(|m| m.arch.clone())
                .or_else(|| mesh_match.as_ref().map(|m| m.arch.clone()))
                .unwrap_or_else(|| "unknown".to_owned());
            let matched_repo = manifest.as_ref().and_then(|m| {
                wanted_key.as_deref().and_then(|wanted| {
                    m.repos
                        .iter()
                        .find(|r| teleport_repo_key(r.git_remote_url.as_deref(), &r.name) == wanted)
                })
            });
            let agents = manifest
                .as_ref()
                .map_or_default(|m| m.agents.iter().map(|a| a.id.clone()).collect());
            let is_sandbox = mesh_match
                .as_ref()
                .is_some_and(|m| m.role.eq_ignore_ascii_case("sandbox"))
                || manifest
                    .as_ref()
                    .is_some_and(|m| m.role.eq_ignore_ascii_case("sandbox"));
            ResolvedMatrixHost {
                target: MatrixTargetHost {
                    host_id: peer.host_id.clone().unwrap_or_else(|| peer.id.clone()),
                    host_name: peer.name.clone(),
                    host_web_url: peer.web_url.clone(),
                    is_self: false,
                    online,
                    os,
                    arch,
                    has_repo: matched_repo.is_some(),
                    repo_path: matched_repo.map(|r| r.path.clone()),
                    agents,
                },
                peer: Some(peer),
                is_sandbox,
            }
        });
    }
    while let Some(Ok(item)) = set.join_next().await {
        out.push(item);
    }
    out
}

/// Resolves a single `MatrixLegSpec` (`host` or `os`/`arch`) to a concrete `ResolvedMatrixHost`.
pub(crate) fn select_host_for_leg<'a>(
    leg: &MatrixLegSpec,
    hosts: &'a [ResolvedMatrixHost],
) -> Result<&'a ResolvedMatrixHost, String> {
    if let Some(raw_host) = leg.host.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if raw_host.eq_ignore_ascii_case("self") || raw_host.eq_ignore_ascii_case("local") {
            return hosts
                .iter()
                .find(|h| h.target.is_self)
                .ok_or_else(|| "local host unavailable".to_owned());
        }
        // Non-sandbox peers take strict precedence over sandboxes on explicit host lookup.
        return hosts
            .iter()
            .filter(|h| !h.is_sandbox)
            .chain(hosts.iter().filter(|h| h.is_sandbox))
            .find(|h| {
                h.target.host_id == raw_host
                    || h.target.host_name.eq_ignore_ascii_case(raw_host)
                    || h.peer.as_ref().is_some_and(|p| p.id == raw_host)
            })
            .ok_or_else(|| format!("host '{raw_host}' not found among enabled fleet hosts"));
    }

    let wanted_os = match leg.os.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(normalize_os_selector(raw).ok_or_else(|| {
            format!("unsupported os selector '{raw}' (use linux, macos, or windows)")
        })?),
        None => None,
    };
    let wanted_arch =
        match leg.arch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => Some(normalize_arch_selector(raw).ok_or_else(|| {
                format!("unsupported arch selector '{raw}' (use x86_64 or aarch64)")
            })?),
            None => None,
        };

    // Exclude untrusted sandbox peers from OS/arch auto-selection.
    let mut matches: Vec<&ResolvedMatrixHost> = hosts
        .iter()
        .filter(|h| {
            !h.is_sandbox
                && wanted_os.is_none_or(|o| h.target.os.eq_ignore_ascii_case(o))
                && wanted_arch.is_none_or(|a| h.target.arch.eq_ignore_ascii_case(a))
        })
        .collect();
    matches.sort_by_key(|h| (!h.target.online, !h.target.has_repo, !h.target.is_self));
    matches
        .into_iter()
        .next()
        .ok_or_else(|| format!("no fleet host matches os={wanted_os:?} arch={wanted_arch:?}"))
}

async fn matrix_targets_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    let cwd = query
        .get("cwd")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let repo = match cwd.as_deref() {
        Some(p) if p.is_absolute() && p.is_dir() => inspect_source_repo(p).await.ok(),
        _ => None,
    };
    let presets = repo
        .as_ref()
        .map_or_default(|r| detect_repo_command_presets(&r.repo_root));
    let hosts = collect_matrix_hosts(&state, &auth, repo.as_ref().map(|r| r.repo_key.as_str()))
        .await
        .into_iter()
        .map(|h| h.target)
        .collect();
    let self_id = effective_self_identity(&state);

    (
        StatusCode::OK,
        Json(MatrixTargetsResponse {
            self_host_id: self_id.host_id,
            repo_name: repo.as_ref().map(|r| r.repo_name.clone()),
            branch: repo.as_ref().map(|r| r.branch.clone()),
            is_dirty: repo.as_ref().is_some_and(|r| r.is_dirty),
            hosts,
            presets,
        }),
    )
        .into_response()
}

async fn list_matrix_runs_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    let runs = state.matrix_runs.list();
    (StatusCode::OK, Json(json!({ "runs": runs }))).into_response()
}

async fn get_matrix_run_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    match state.matrix_runs.get(id.trim()) {
        Some(run) => (StatusCode::OK, Json(run)).into_response(),
        None => err_resp(StatusCode::NOT_FOUND, "matrix run not found"),
    }
}

async fn start_matrix_run_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Json(req): Json<MatrixRunRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(
        CapabilitySet::FLEET_EXEC
            .union(CapabilitySet::WORKSPACE)
            .union(CapabilitySet::HOST_OPS),
    ) {
        return err.into_response();
    }
    let hop = parse_fleet_hop(&headers);
    if hop >= 1 {
        return err_resp(StatusCode::LOOP_DETECTED, "fleet matrix hop limit exceeded");
    }
    match launch_matrix_run(state, auth, req, hop).await {
        Ok(snapshot) => (StatusCode::ACCEPTED, Json(snapshot)).into_response(),
        Err((status, msg)) => err_resp(status, msg),
    }
}

/// Resolves a single MCP `run_matrix_verify` leg target (`host` or `os`/`arch`) to self or an enabled peer.
pub(crate) async fn resolve_mcp_matrix_target(
    spec: &MatrixLegSpec,
    ctx: &crate::mcp::McpContext<'_>,
    mesh_peers: &[VerifiedMeshPeer],
) -> Result<(String, Option<FleetPeerRecord>), String> {
    let self_id = crate::host_identity::current_host_identity();
    if let Some(raw_host) = spec
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if raw_host.eq_ignore_ascii_case("self")
            || raw_host.eq_ignore_ascii_case("local")
            || crate::mcp_fleet::is_local_host_target(raw_host)
        {
            return Ok((self_id.host_name, None));
        }
        let peer = crate::mcp_fleet::resolve_enabled_fleet_peer(raw_host, ctx).await?;
        return Ok((peer.name.clone(), Some(peer)));
    }
    let wanted_os = match spec.os.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            normalize_os_selector(raw).ok_or_else(|| format!("unsupported os selector '{raw}'"))?,
        ),
        None => None,
    };
    let wanted_arch = match spec
        .arch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(
            normalize_arch_selector(raw)
                .ok_or_else(|| format!("unsupported arch selector '{raw}'"))?,
        ),
        None => None,
    };
    if wanted_os.is_none_or(|o| std::env::consts::OS.eq_ignore_ascii_case(o))
        && wanted_arch.is_none_or(|a| std::env::consts::ARCH.eq_ignore_ascii_case(a))
    {
        return Ok((self_id.host_name, None));
    }
    for mp in mesh_peers {
        if mp.role.eq_ignore_ascii_case("sandbox") {
            continue;
        }
        let os_str = mp
            .manifest
            .as_ref()
            .map_or(mp.os.as_str(), |m| m.os.as_str());
        let arch_str = mp
            .manifest
            .as_ref()
            .map_or(mp.arch.as_str(), |m| m.arch.as_str());
        if wanted_os.is_none_or(|o| os_str.eq_ignore_ascii_case(o))
            && wanted_arch.is_none_or(|a| arch_str.eq_ignore_ascii_case(a))
            && let Ok(peer) = crate::mcp_fleet::resolve_enabled_fleet_peer(&mp.host_id, ctx).await
        {
            return Ok((peer.name.clone(), Some(peer)));
        }
    }
    if let Some(db) = ctx.db
        && let Ok(peers) = crate::fleet_store::list_fleet_peers(db.pool()).await
    {
        for peer in peers.into_iter().filter(|p| p.enabled) {
            if let Some(manifest) = probe_peer_manifest(&peer, &self_id.host_id).await
                && !manifest.role.eq_ignore_ascii_case("sandbox")
                && wanted_os.is_none_or(|o| manifest.os.eq_ignore_ascii_case(o))
                && wanted_arch.is_none_or(|a| manifest.arch.eq_ignore_ascii_case(a))
            {
                return Ok((peer.name.clone(), Some(peer)));
            }
        }
    }
    Err(format!(
        "no online fleet host matches os={wanted_os:?} arch={wanted_arch:?}"
    ))
}
