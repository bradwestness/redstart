//! Peer-to-peer Worktree Teleport HTTP client, compact handoff draft synthesis,
//! and remote session+draft creation helpers.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json};
use serde_json::{Value, json};

use crate::auth::{CapabilitySet, RequestAuth};
use crate::db::ServerDb;
use crate::fleet_client::{
    encode_uri_segment, peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes,
};
use crate::fleet_sessions_types::CreateSessionResponse;
use crate::fleet_store::{FleetPeerRecord, now_epoch_secs};
use crate::host_identity::generate_host_id;
use crate::server::RouterState;
use crate::worktree_teleport_pack::{SourceRepoInfo, pack_worktree_bundle};
use crate::worktree_teleport_types::{
    CreateHandoffDraftRequest, HANDOFF_DRAFT_TTL_SECS, HandoffDraftPayload,
    MAX_HANDOFF_DRAFT_BYTES, MAX_HANDOFF_DRAFTS, TELEPORT_BUNDLE_TIMEOUT,
    WorktreeCleanupPeerRequest, WorktreeNegotiateRequest, WorktreeNegotiateResponse,
    WorktreeReceiveResponse, max_teleport_bundle_bytes, sanitize_teleport_slug,
};
const MAX_TELEPORT_JSON_BYTES: usize = 256 * 1024;
const REMOTE_SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_HANDOFF_EVENTS: i64 = 12;
const MAX_HANDOFF_EVENT_CHARS: usize = 360;
const MAX_HANDOFF_PROMPT_CHARS: usize = 6000;

/// Bounded, TTL-evicted in-memory store for cross-host composer handoff drafts.
#[derive(Clone, Default)]
pub(crate) struct HandoffDraftStore {
    inner: Arc<Mutex<HashMap<String, HandoffDraftPayload>>>,
}

impl HandoffDraftStore {
    pub(crate) fn insert(
        &self,
        session_id: String,
        agent_id: Option<String>,
        text: String,
    ) -> HandoffDraftPayload {
        let now = now_epoch_secs();
        let draft_id = format!("draft-{}", &generate_host_id()[..16]);
        let payload = HandoffDraftPayload {
            draft_id: draft_id.clone(),
            session_id,
            agent_id,
            text,
            created_at: now,
        };
        if let Ok(mut guard) = self.inner.lock() {
            guard.retain(|_, v| now.saturating_sub(v.created_at) <= HANDOFF_DRAFT_TTL_SECS);
            if guard.len() >= MAX_HANDOFF_DRAFTS
                && let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.created_at)
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
            guard.insert(draft_id, payload.clone());
        }
        payload
    }

    pub(crate) fn get(&self, draft_id: &str) -> Option<HandoffDraftPayload> {
        let now = now_epoch_secs();
        let mut guard = self.inner.lock().ok()?;
        guard.retain(|_, v| now.saturating_sub(v.created_at) <= HANDOFF_DRAFT_TTL_SECS);
        guard.get(draft_id).cloned()
    }
}

pub(crate) async fn create_handoff_draft_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<CreateHandoffDraftRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let session_id = req.session_id.trim();
    if session_id.is_empty() || session_id.len() > 256 || session_id.chars().any(char::is_control) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid session_id" })),
        )
            .into_response();
    }
    if req.text.trim().is_empty() || req.text.len() > MAX_HANDOFF_DRAFT_BYTES {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("draft text must be 1..={MAX_HANDOFF_DRAFT_BYTES} bytes") })),
        )
            .into_response();
    }
    let agent_id = req
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 && !s.chars().any(char::is_control))
        .map(str::to_owned);
    let saved = state
        .handoff_drafts
        .insert(session_id.to_owned(), agent_id, req.text);
    (StatusCode::OK, Json(saved)).into_response()
}

pub(crate) async fn get_handoff_draft_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let clean_id = id.trim();
    if clean_id.is_empty() || clean_id.len() > 64 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid draft_id" })),
        )
            .into_response();
    }
    match state.handoff_drafts.get(clean_id) {
        Some(draft) => (StatusCode::OK, Json(draft)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "handoff draft not found or expired" })),
        )
            .into_response(),
    }
}

pub(crate) fn extract_json_error(bytes: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
        .filter(|s| !s.trim().is_empty())
}

pub(crate) fn build_teleport_jump_url(
    base_web_url: &str,
    session_id: &str,
    agent_id: Option<&str>,
    draft_id: Option<&str>,
) -> String {
    let sep = if base_web_url.contains('?') { '&' } else { '?' };
    let mut url = format!(
        "{base_web_url}{sep}session={}",
        encode_uri_segment(session_id)
    );
    if let Some(aid) = agent_id.filter(|s| !s.is_empty()) {
        url.push_str("&agent=");
        url.push_str(&encode_uri_segment(aid));
    }
    if let Some(did) = draft_id.filter(|s| !s.is_empty()) {
        url.push_str("&draft_id=");
        url.push_str(&encode_uri_segment(did));
    }
    url
}

/// Teleports `repo` to `peer` using base negotiation + delta bundle transfer.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn teleport_worktree_to_peer(
    peer: &FleetPeerRecord,
    self_host_id: &str,
    repo: &SourceRepoInfo,
    dest_repo_path: Option<&str>,
    include_wip: bool,
    include_checkpoints: bool,
    branch_hint: Option<&str>,
    next_hop: u8,
) -> Result<(WorktreeReceiveResponse, usize)> {
    let neg_req = WorktreeNegotiateRequest {
        repo_name: repo.repo_name.clone(),
        repo_key: Some(repo.repo_key.clone()),
        git_remote_url: repo.git_remote_url.clone(),
        dest_repo_path: dest_repo_path.map(str::to_owned),
        candidate_shas: repo.candidate_shas.clone(),
    };
    let neg_url = peer_endpoint_url(peer, "/api/fleet/worktree/negotiate")?;
    let mut neg_headers = peer_headers(peer, Some(self_host_id))?;
    neg_headers.insert(
        HeaderName::from_static("x-redstart-fleet-hop"),
        HeaderValue::from_str(&next_hop.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    let neg_resp = peer_http_client()
        .post(&neg_url)
        .headers(neg_headers)
        .json(&neg_req)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .with_context(|| {
            format!(
                "failed contacting peer '{}' for worktree negotiate",
                peer.name
            )
        })?;
    let neg_status = neg_resp.status();
    let neg_bytes = read_bounded_bytes(neg_resp, MAX_TELEPORT_JSON_BYTES).await?;
    if !neg_status.is_success() {
        let msg = extract_json_error(&neg_bytes).unwrap_or_else(|| format!("HTTP {neg_status}"));
        bail!("peer '{}' negotiate failed: {msg}", peer.name);
    }
    let neg: WorktreeNegotiateResponse =
        serde_json::from_slice(&neg_bytes).context("invalid negotiate JSON from peer")?;

    let effective_limit = max_teleport_bundle_bytes().min(neg.max_bundle_bytes.max(1024 * 1024));
    let packed = pack_worktree_bundle(
        repo,
        neg.common_base_sha.as_deref(),
        include_wip,
        include_checkpoints,
        effective_limit,
    )
    .await?;
    let bundle_bytes = packed.bytes.len();

    let recv_url = peer_endpoint_url(peer, "/api/fleet/worktree/receive")?;
    let mut recv_headers = peer_headers(peer, Some(self_host_id))?;
    let hint = branch_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&repo.branch);
    let header_pairs = [
        ("x-redstart-fleet-hop", next_hop.to_string()),
        ("x-redstart-repo-name", encode_uri_segment(&repo.repo_name)),
        ("x-redstart-repo-key", encode_uri_segment(&repo.repo_key)),
        (
            "x-redstart-dest-repo",
            encode_uri_segment(&neg.dest_repo_path),
        ),
        (
            "x-redstart-branch-hint",
            encode_uri_segment(&sanitize_teleport_slug(hint)),
        ),
        ("x-redstart-head-sha", packed.head_sha.clone()),
        ("x-redstart-pack-id", packed.pack_id.clone()),
        (
            "x-redstart-has-wip",
            if packed.has_wip { "1" } else { "0" }.to_owned(),
        ),
        ("x-redstart-sha256", packed.sha256.clone()),
    ];
    for (k, v) in header_pairs {
        let name = HeaderName::from_bytes(k.as_bytes())
            .with_context(|| format!("invalid teleport header name {k}"))?;
        let val = HeaderValue::from_str(&v)
            .with_context(|| format!("invalid teleport header value for {k}"))?;
        recv_headers.insert(name, val);
    }

    let recv_resp = peer_http_client()
        .post(&recv_url)
        .headers(recv_headers)
        .header("content-type", "application/octet-stream")
        .body(packed.bytes)
        .timeout(TELEPORT_BUNDLE_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed uploading teleport bundle to '{}'", peer.name))?;
    let recv_status = recv_resp.status();
    let recv_bytes = read_bounded_bytes(recv_resp, MAX_TELEPORT_JSON_BYTES).await?;
    if !recv_status.is_success() {
        let msg = extract_json_error(&recv_bytes).unwrap_or_else(|| format!("HTTP {recv_status}"));
        bail!("peer '{}' worktree receive failed: {msg}", peer.name);
    }
    let received: WorktreeReceiveResponse =
        serde_json::from_slice(&recv_bytes).context("invalid receive JSON from peer")?;
    Ok((received, bundle_bytes))
}

/// Calls `POST /api/fleet/worktree/cleanup` on a remote sibling peer.
pub(crate) async fn cleanup_remote_worktree(
    peer: &FleetPeerRecord,
    self_host_id: &str,
    worktree_path: &str,
    delete_branch: bool,
    next_hop: u8,
) -> Result<()> {
    let url = peer_endpoint_url(peer, "/api/fleet/worktree/cleanup")?;
    let mut headers = peer_headers(peer, Some(self_host_id))?;
    headers.insert(
        HeaderName::from_static("x-redstart-fleet-hop"),
        HeaderValue::from_str(&next_hop.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    let resp = peer_http_client()
        .post(&url)
        .headers(headers)
        .json(&WorktreeCleanupPeerRequest {
            worktree_path: worktree_path.to_owned(),
            delete_branch,
        })
        .timeout(Duration::from_secs(20))
        .send()
        .await?;
    if !resp.status().is_success() {
        let bytes = read_bounded_bytes(resp, 16 * 1024)
            .await
            .unwrap_or_default();
        bail!(
            "{}",
            extract_json_error(&bytes).unwrap_or_else(|| "remote cleanup failed".to_owned())
        );
    }
    Ok(())
}

/// Creates a new ACP session and stores its ephemeral composer handoff draft on a remote peer.
pub(crate) async fn create_remote_session_and_draft(
    peer: &FleetPeerRecord,
    self_host_id: &str,
    worktree_path: &str,
    target_agent_id: Option<&str>,
    prompt: &str,
) -> Result<(CreateSessionResponse, Option<String>)> {
    let create_url = peer_endpoint_url(peer, "/api/sessions/create")?;
    let resp = peer_http_client()
        .post(&create_url)
        .headers(peer_headers(peer, Some(self_host_id))?)
        .json(&json!({
            "agent_id": target_agent_id,
            "cwd": worktree_path,
        }))
        .timeout(REMOTE_SESSION_CREATE_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed creating session on peer '{}'", peer.name))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, 64 * 1024).await?;
    if !status.is_success() {
        let msg = extract_json_error(&bytes).unwrap_or_else(|| format!("HTTP {status}"));
        bail!("{msg}");
    }
    let created: CreateSessionResponse =
        serde_json::from_slice(&bytes).context("invalid /api/sessions/create JSON from peer")?;

    let mut saved_draft_id = None;
    if let Ok(draft_url) = peer_endpoint_url(peer, "/api/sessions/handoff-draft")
        && let Ok(draft_headers) = peer_headers(peer, Some(self_host_id))
        && let Ok(draft_resp) = peer_http_client()
            .post(&draft_url)
            .headers(draft_headers)
            .json(&CreateHandoffDraftRequest {
                session_id: created.session_id.clone(),
                agent_id: Some(created.agent_id.clone()),
                text: prompt.to_owned(),
            })
            .timeout(Duration::from_secs(10))
            .send()
            .await
        && draft_resp.status().is_success()
        && let Ok(dbytes) = read_bounded_bytes(draft_resp, 64 * 1024).await
        && let Ok(payload) = serde_json::from_slice::<HandoffDraftPayload>(&dbytes)
    {
        saved_draft_id = Some(payload.draft_id);
    }

    Ok((created, saved_draft_id))
}

/// Synthesizes a compact, human-editable composer handoff summary for Host B.
pub(crate) async fn build_teleport_handoff_prompt(
    db: Option<&ServerDb>,
    source_host_name: &str,
    repo: &SourceRepoInfo,
    session_id: Option<&str>,
    received: &WorktreeReceiveResponse,
) -> String {
    let short_sha = &received.head_sha[..received.head_sha.len().min(8)];
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Continuing work teleported from host `{source_host_name}` (repo `{}`, branch `{}` @ `{short_sha}`, new worktree `{}`).",
        repo.repo_name, repo.branch, received.worktree_path
    );
    if received.wip_applied {
        if let Some(summary) = received
            .files_changed_summary
            .as_deref()
            .or(repo.diff_summary.as_deref())
        {
            let _ = writeln!(out, "Uncommitted WIP transferred: {summary}.");
        } else {
            out.push_str("Uncommitted WIP working-tree changes were transferred unstaged.\n");
        }
    }

    if let (Some(db), Some(sid)) = (db, session_id.map(str::trim).filter(|s| !s.is_empty())) {
        if let Ok(Some(plan_json)) = db.latest_plan_json(sid).await
            && let Ok(val) = serde_json::from_str::<Value>(&plan_json)
            && let Some(entries) = val.get("entries").and_then(Value::as_array)
            && !entries.is_empty()
        {
            out.push_str("\nActive plan:\n");
            for entry in entries.iter().take(10) {
                let status = entry
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending");
                let text = entry
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !text.is_empty() {
                    let _ = writeln!(out, "- [{status}] {}", truncate_chars(text, 160));
                }
            }
        }
        if let Ok(events) = db.list_session_events(sid, MAX_HANDOFF_EVENTS).await
            && !events.is_empty()
        {
            let mut snippet_lines = Vec::new();
            for ev in events {
                let kind = ev.kind.as_str();
                if !matches!(kind, "user" | "agent") {
                    continue;
                }
                let clean = ev.body.trim();
                if clean.is_empty() {
                    continue;
                }
                let role = if kind == "user" { "User" } else { "Agent" };
                snippet_lines.push(format!(
                    "- {role}: {}",
                    truncate_chars(&clean.replace('\n', " "), MAX_HANDOFF_EVENT_CHARS)
                ));
            }
            if !snippet_lines.is_empty() {
                out.push_str("\nRecent context:\n");
                for line in snippet_lines.into_iter().rev().take(6).rev() {
                    if out.len() + line.len() > MAX_HANDOFF_PROMPT_CHARS {
                        break;
                    }
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
    }

    out.push_str("\nNext step: ");
    truncate_chars(&out, MAX_HANDOFF_PROMPT_CHARS)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}
