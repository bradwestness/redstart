//! Peer-to-peer Worktree Teleport HTTP endpoints and ephemeral handoff draft store.

use std::path::Path;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde_json::{Value, json};
use subtle::ConstantTimeEq as _;

use crate::auth::{AuthPrincipal, CapabilitySet, RequestAuth};
use crate::fleet_aggregate::{effective_self_identity, enabled_peers};
use crate::fleet_matrix_exec::validate_managed_worktree_dir;
use crate::fleet_routes::is_self_target;
use crate::fleet_sessions_types::{CreateSessionRequest, CreateSessionResponse};
use crate::fleet_store::FleetPeerRecord;
use crate::fleet_teleport_client::{
    build_teleport_handoff_prompt, build_teleport_jump_url, create_handoff_draft_handler,
    create_remote_session_and_draft, extract_json_error, get_handoff_draft_handler,
    teleport_worktree_to_peer,
};
use crate::fleet_transfer::sha256_hex;
use crate::host_manifest::build_host_manifest;
use crate::mcp_fleet::parse_fleet_hop;
use crate::mesh_merge::find_effective_peer;
use crate::server::RouterState;
use crate::session_create::create_session_handler;
use crate::worktree_teleport_pack::{SourceRepoInfo, inspect_source_repo, pack_worktree_bundle};
use crate::worktree_teleport_receive::{
    cleanup_teleported_worktree, negotiate_worktree_receive, receive_worktree_bundle,
};
use crate::worktree_teleport_types::{
    FleetTeleportRequest, FleetTeleportResponse, MAX_HANDOFF_DRAFT_BYTES,
    WorktreeCleanupPeerRequest, WorktreeNegotiateRequest, WorktreeReceiveMeta,
    WorktreeReceiveResponse, decode_uri_component, is_valid_git_sha, max_teleport_bundle_bytes,
};
const MAX_TELEPORT_JSON_BYTES: usize = 256 * 1024;

/// Returns Axum routes for worktree teleport and ephemeral handoff drafts (root + `/acp`).
pub(crate) fn routes() -> Router<RouterState> {
    let inner = Router::new()
        .route(
            "/api/fleet/worktree/negotiate",
            post(negotiate_worktree_handler).layer(DefaultBodyLimit::max(MAX_TELEPORT_JSON_BYTES)),
        )
        .route(
            "/api/fleet/worktree/receive",
            post(receive_worktree_handler)
                .layer(DefaultBodyLimit::max(max_teleport_bundle_bytes())),
        )
        .route(
            "/api/fleet/worktree/cleanup",
            post(cleanup_worktree_peer_handler)
                .layer(DefaultBodyLimit::max(MAX_TELEPORT_JSON_BYTES)),
        )
        .route(
            "/api/fleet/teleport",
            post(fleet_teleport_handler).layer(DefaultBodyLimit::max(MAX_TELEPORT_JSON_BYTES)),
        )
        .route(
            "/api/sessions/handoff-draft",
            post(create_handoff_draft_handler)
                .layer(DefaultBodyLimit::max(MAX_HANDOFF_DRAFT_BYTES + 4096)),
        )
        .route(
            "/api/sessions/handoff-draft/{id}",
            get(get_handoff_draft_handler),
        );
    Router::new().merge(inner.clone()).nest("/acp", inner)
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn negotiate_worktree_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Json(req): Json<WorktreeNegotiateRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    if parse_fleet_hop(&headers) > 1 {
        return err_resp(
            StatusCode::LOOP_DETECTED,
            "fleet worktree hop limit exceeded",
        );
    }
    let manifest = build_host_manifest(&state, &auth).await;
    match negotiate_worktree_receive(&manifest.repos, &req).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

async fn receive_worktree_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    if parse_fleet_hop(&headers) > 1 {
        return err_resp(
            StatusCode::LOOP_DETECTED,
            "fleet worktree hop limit exceeded",
        );
    }
    let max_bytes = max_teleport_bundle_bytes();
    if body.len() > max_bytes {
        return err_resp(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("bundle exceeds {max_bytes} byte limit"),
        );
    }
    let Some(repo_name) = header_str(&headers, "x-redstart-repo-name") else {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "missing X-Redstart-Repo-Name header",
        );
    };
    let Some(head_sha) = header_str(&headers, "x-redstart-head-sha") else {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "missing X-Redstart-Head-Sha header",
        );
    };
    if !is_valid_git_sha(head_sha) {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "invalid X-Redstart-Head-Sha header",
        );
    }
    let expected_sha = header_str(&headers, "x-redstart-sha256");
    let actual_sha = sha256_hex(&body);
    if let Some(exp) = expected_sha
        && (exp.len() != 64
            || !bool::from(
                actual_sha
                    .as_bytes()
                    .ct_eq(exp.to_ascii_lowercase().as_bytes()),
            ))
    {
        return err_resp(StatusCode::BAD_REQUEST, "bundle SHA-256 digest mismatch");
    }

    let meta = WorktreeReceiveMeta {
        repo_name: decode_uri_component(repo_name),
        repo_key: header_str(&headers, "x-redstart-repo-key").map(decode_uri_component),
        dest_repo_path: header_str(&headers, "x-redstart-dest-repo").map(decode_uri_component),
        branch_hint: header_str(&headers, "x-redstart-branch-hint")
            .map_or_else(|| "teleport".to_owned(), decode_uri_component),
        head_sha: head_sha.to_owned(),
        pack_id: header_str(&headers, "x-redstart-pack-id")
            .unwrap_or("pack")
            .to_owned(),
        has_wip: header_str(&headers, "x-redstart-has-wip")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
        expected_sha256: expected_sha.map(str::to_owned),
    };

    let manifest = build_host_manifest(&state, &auth).await;
    match receive_worktree_bundle(&manifest.repos, &meta, &body).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

async fn cleanup_worktree_peer_handler(
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Json(req): Json<WorktreeCleanupPeerRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    if parse_fleet_hop(&headers) > 1 {
        return err_resp(
            StatusCode::LOOP_DETECTED,
            "fleet worktree hop limit exceeded",
        );
    }
    let validated = match validate_managed_worktree_dir(&req.worktree_path).await {
        Ok(p) => p,
        Err(err) => return err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    };
    let is_teleport_leaf = validated
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("teleport-"));
    if !is_teleport_leaf {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "peer worktree cleanup is restricted to teleport-* managed worktrees",
        );
    }
    match cleanup_teleported_worktree(&validated, req.delete_branch).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

/// Teleports `repo` into a fresh local isolated worktree on the current host.
pub(crate) async fn teleport_worktree_locally(
    known_repos: &[crate::host_manifest::ManifestRepoSummary],
    repo: &SourceRepoInfo,
    dest_repo_path: Option<&str>,
    include_wip: bool,
    include_checkpoints: bool,
    branch_hint: &str,
) -> anyhow::Result<(WorktreeReceiveResponse, usize)> {
    let neg = negotiate_worktree_receive(
        known_repos,
        &WorktreeNegotiateRequest {
            repo_name: repo.repo_name.clone(),
            repo_key: Some(repo.repo_key.clone()),
            git_remote_url: repo.git_remote_url.clone(),
            dest_repo_path: dest_repo_path.map(str::to_owned),
            candidate_shas: repo.candidate_shas.clone(),
        },
    )
    .await?;
    let packed = pack_worktree_bundle(
        repo,
        neg.common_base_sha.as_deref(),
        include_wip,
        include_checkpoints,
        max_teleport_bundle_bytes(),
    )
    .await?;
    let bytes_len = packed.bytes.len();
    let meta = WorktreeReceiveMeta {
        repo_name: repo.repo_name.clone(),
        repo_key: Some(repo.repo_key.clone()),
        dest_repo_path: Some(neg.dest_repo_path),
        branch_hint: branch_hint.to_owned(),
        head_sha: packed.head_sha,
        pack_id: packed.pack_id,
        has_wip: packed.has_wip,
        expected_sha256: Some(packed.sha256),
    };
    let received = receive_worktree_bundle(known_repos, &meta, &packed.bytes).await?;
    Ok((received, bytes_len))
}

async fn resolve_teleport_target_peer(
    state: &RouterState,
    target_host_id: &str,
) -> Result<FleetPeerRecord, (StatusCode, Json<Value>)> {
    let peers = enabled_peers(state).await;
    find_effective_peer(peers, target_host_id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(
                json!({ "error": format!("target host '{target_host_id}' not found or disabled") }),
            ),
        )
    })
}

async fn create_local_session_and_draft(
    state: &RouterState,
    auth: AuthPrincipal,
    worktree_path: &str,
    target_agent_id: Option<&str>,
    prompt: &str,
) -> Result<(CreateSessionResponse, String), (StatusCode, String)> {
    let create_resp = create_session_handler(
        State(state.clone()),
        RequestAuth(auth),
        Json(CreateSessionRequest {
            agent_id: target_agent_id.map(str::to_owned),
            cwd: Some(worktree_path.to_owned()),
            title: None,
        }),
    )
    .await
    .into_response();
    let status = create_resp.status();
    let body = axum::body::to_bytes(create_resp.into_body(), 64 * 1024)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        let msg = extract_json_error(&body).unwrap_or_else(|| format!("HTTP {status}"));
        return Err((status, msg));
    }
    let created: CreateSessionResponse = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let saved = state.handoff_drafts.insert(
        created.session_id.clone(),
        Some(created.agent_id.clone()),
        prompt.to_owned(),
    );
    Ok((created, saved.draft_id))
}

#[allow(clippy::too_many_lines)]
async fn fleet_teleport_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Json(req): Json<FleetTeleportRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(
        CapabilitySet::FLEET_EXEC
            .union(CapabilitySet::WORKSPACE)
            .union(CapabilitySet::SESSIONS),
    ) {
        return err.into_response();
    }
    let hop = parse_fleet_hop(&headers);
    if hop >= 1 {
        return err_resp(
            StatusCode::LOOP_DETECTED,
            "fleet teleport hop limit exceeded",
        );
    }
    let source_cwd = Path::new(req.cwd.trim());
    if !source_cwd.is_absolute() || !source_cwd.is_dir() {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "cwd must be an existing absolute directory",
        );
    }
    let repo = match inspect_source_repo(source_cwd).await {
        Ok(r) => r,
        Err(err) => return err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    };

    let self_id = effective_self_identity(&state);
    let hint = req
        .branch_hint
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&repo.branch);

    let (target_peer, host_id, host_name, host_web_url, is_self, received, bundle_bytes) =
        if is_self_target(&state, req.target_host_id.trim()) {
            let manifest = build_host_manifest(&state, &auth).await;
            let (recv, bytes) = match teleport_worktree_locally(
                &manifest.repos,
                &repo,
                req.dest_repo_path
                    .as_deref()
                    .or_else(|| repo.repo_root.to_str()),
                req.include_wip,
                req.include_checkpoints,
                hint,
            )
            .await
            {
                Ok(pair) => pair,
                Err(err) => return err_resp(StatusCode::BAD_REQUEST, err.to_string()),
            };
            (
                None,
                self_id.host_id.clone(),
                self_id.host_name.clone(),
                self_id.web_url.clone(),
                true,
                recv,
                bytes,
            )
        } else {
            let peer = match resolve_teleport_target_peer(&state, req.target_host_id.trim()).await {
                Ok(p) => p,
                Err(err) => return err.into_response(),
            };
            let (recv, bytes) = match teleport_worktree_to_peer(
                &peer,
                &self_id.host_id,
                &repo,
                req.dest_repo_path.as_deref(),
                req.include_wip,
                req.include_checkpoints,
                Some(hint),
                hop + 1,
            )
            .await
            {
                Ok(pair) => pair,
                Err(err) => return err_resp(StatusCode::BAD_GATEWAY, err.to_string()),
            };
            let hid = peer.host_id.clone().unwrap_or_else(|| peer.id.clone());
            let hname = peer.name.clone();
            let hurl = peer.web_url.clone();
            (Some(peer), hid, hname, hurl, false, recv, bytes)
        };

    let mut session_id = None;
    let mut agent_id = req.target_agent_id.clone();
    let mut draft_id = None;
    let mut handoff_prompt = None;

    if req.handoff_session {
        let prompt = build_teleport_handoff_prompt(
            state.db().await,
            &self_id.host_name,
            &repo,
            req.session_id.as_deref(),
            &received,
        )
        .await;
        if let Some(peer) = &target_peer {
            match create_remote_session_and_draft(
                peer,
                &self_id.host_id,
                &received.worktree_path,
                req.target_agent_id.as_deref(),
                &prompt,
            )
            .await
            {
                Ok((created, saved_draft_id)) => {
                    session_id = Some(created.session_id);
                    agent_id = Some(created.agent_id);
                    draft_id = saved_draft_id;
                    handoff_prompt = Some(prompt);
                }
                Err(err) => {
                    return err_resp(
                        StatusCode::BAD_GATEWAY,
                        format!(
                            "worktree teleported to {}, but session creation failed: {err}",
                            received.worktree_path
                        ),
                    );
                }
            }
        } else {
            match create_local_session_and_draft(
                &state,
                auth,
                &received.worktree_path,
                req.target_agent_id.as_deref(),
                &prompt,
            )
            .await
            {
                Ok((created, saved_draft_id)) => {
                    session_id = Some(created.session_id);
                    agent_id = Some(created.agent_id);
                    draft_id = Some(saved_draft_id);
                    handoff_prompt = Some(prompt);
                }
                Err((status, msg)) => {
                    return err_resp(status, format!("failed creating handoff session: {msg}"));
                }
            }
        }
    }

    let jump_url = session_id.as_deref().map(|sid| {
        build_teleport_jump_url(&host_web_url, sid, agent_id.as_deref(), draft_id.as_deref())
    });

    (
        StatusCode::OK,
        Json(FleetTeleportResponse {
            host_id,
            host_name,
            host_web_url,
            is_self,
            agent_id,
            session_id,
            draft_id,
            handoff_prompt,
            dest_repo_path: received.dest_repo_path,
            worktree_path: received.worktree_path,
            branch: received.branch,
            head_sha: received.head_sha,
            wip_applied: received.wip_applied,
            imported_checkpoints: received.imported_checkpoints,
            bundle_bytes,
            files_changed_summary: received.files_changed_summary,
            jump_url,
        }),
    )
        .into_response()
}
