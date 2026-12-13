//! Single-hop fleet directory browsing (`GET /api/fleet/dirs`) and shared host directory resolver
//! used by `/api/fleet/dirs`, `/workspace/dirs`, and `/partials/dirs`.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Json};
use serde_json::json;

use crate::auth::{AuthPrincipal, CapabilitySet, RequestAuth};
use crate::fleet_aggregate::effective_self_identity;
use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::mcp_fleet::parse_fleet_hop;
use crate::server::{RouterState, resolve_query_cwd};
use crate::web_partials::{
    encode_query_component, render_dirs_error_partial, render_dirs_partial_for_host,
};
use crate::workspace::{DirectoryListResponse, list_host_directories};

const REMOTE_DIRS_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_REMOTE_DIRS_BYTES: usize = 128 * 1024;
const MAX_REMOTE_DIR_ENTRIES: usize = 100;

/// Resolves a directory listing on either the local host (`host_id` omitted or self) or an enabled
/// sibling fleet peer via a single-hop authenticated `GET /workspace/dirs` proxy.
pub(crate) async fn resolve_host_directories(
    state: &RouterState,
    auth: &AuthPrincipal,
    headers: &HeaderMap,
    host_id: Option<&str>,
    path: Option<&str>,
    fallback_cwd: &Path,
) -> Result<DirectoryListResponse, (StatusCode, String)> {
    if !auth.is_authenticated() {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_owned()));
    }
    let target_host = host_id.map(str::trim).filter(|s| !s.is_empty());
    let Some(target) = target_host.filter(|id| !is_self_target(state, id)) else {
        if auth.require_json(CapabilitySet::WORKSPACE).is_err() {
            return Err((
                StatusCode::FORBIDDEN,
                "Insufficient capability for directory browsing".to_owned(),
            ));
        }
        return Ok(list_host_directories(path, fallback_cwd).await);
    };

    if parse_fleet_hop(headers) >= 1 {
        return Err((
            StatusCode::BAD_REQUEST,
            "fleet directory browse is single-hop only".to_owned(),
        ));
    }
    if auth
        .require_json(CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE))
        .is_err()
    {
        return Err((
            StatusCode::FORBIDDEN,
            "Insufficient capability for remote directory browsing".to_owned(),
        ));
    }

    let peer = resolve_target_peer(state, target)
        .await
        .map_err(|(status, body)| {
            let msg = body
                .0
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown fleet peer")
                .to_owned();
            (status, msg)
        })?;

    let rel = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => format!("/workspace/dirs?path={}", encode_query_component(p)),
        None => "/workspace/dirs".to_owned(),
    };
    let url = peer_endpoint_url(&peer, &rel).map_err(|err| {
        (
            StatusCode::BAD_GATEWAY,
            format!("invalid peer endpoint: {err}"),
        )
    })?;
    let self_id = effective_self_identity(state);
    let mut peer_hdrs = peer_headers(&peer, Some(&self_id.host_id)).map_err(|err| {
        (
            StatusCode::BAD_GATEWAY,
            format!("invalid peer headers: {err}"),
        )
    })?;
    if let Ok(v) = reqwest::header::HeaderValue::from_str("1") {
        peer_hdrs.insert("x-redstart-fleet-hop", v);
    }

    let resp = peer_http_client()
        .get(&url)
        .headers(peer_hdrs)
        .timeout(REMOTE_DIRS_TIMEOUT)
        .send()
        .await
        .map_err(|_| {
            (
                StatusCode::BAD_GATEWAY,
                format!("Could not reach {} to browse directories", peer.name),
            )
        })?;

    if !resp.status().is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!(
                "Could not browse {} (HTTP {})",
                peer.name,
                resp.status().as_u16()
            ),
        ));
    }

    let bytes = read_bounded_bytes(resp, MAX_REMOTE_DIRS_BYTES)
        .await
        .map_err(|err| {
            (
                StatusCode::BAD_GATEWAY,
                format!("Invalid directory response from {}: {err}", peer.name),
            )
        })?;
    let mut listing: DirectoryListResponse = serde_json::from_slice(&bytes).map_err(|err| {
        (
            StatusCode::BAD_GATEWAY,
            format!("Invalid directory payload from {}: {err}", peer.name),
        )
    })?;
    listing.entries.truncate(MAX_REMOTE_DIR_ENTRIES);
    Ok(listing)
}

/// `GET /api/fleet/dirs` — lists directories on self or an enabled sibling host (single-hop).
pub(crate) async fn fleet_dirs_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let fallback = resolve_query_cwd(&query);
    let host_id = query.get("host_id").map(String::as_str);
    let path = query.get("path").map(String::as_str);
    match resolve_host_directories(&state, &auth, &headers, host_id, path, &fallback).await {
        Ok(listing) => Json(listing).into_response(),
        Err((status, msg)) => (status, Json(json!({ "error": msg }))).into_response(),
    }
}

/// `GET /partials/dirs` — HTMX partial for New Session folder picker on self or a sibling host.
pub(crate) async fn partial_dirs_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let fallback = resolve_query_cwd(&query);
    let cwd_str = fallback.to_string_lossy().into_owned();
    let raw_host = query
        .get("host_id")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target_host = raw_host.filter(|id| !is_self_target(&state, id));
    let path = query.get("path").map(String::as_str);
    let prefix = if uri.path().starts_with("/acp/") {
        "/acp"
    } else {
        ""
    };
    match resolve_host_directories(&state, &auth, &headers, target_host, path, &fallback).await {
        Ok(listing) => {
            render_dirs_partial_for_host(&listing, prefix, &cwd_str, target_host).into_response()
        }
        Err((status, msg))
            if matches!(
                status,
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::BAD_REQUEST
            ) =>
        {
            (status, msg).into_response()
        }
        Err((_, msg)) => {
            render_dirs_error_partial(path.unwrap_or("/"), &msg, target_host).into_response()
        }
    }
}
