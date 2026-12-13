//! Single-hop fleet session metadata updates (`POST /api/fleet/sessions/meta`).
//!
//! Lets Web UI and Android clients pin, unpin, archive, or restore sessions owned by either the
//! connected host or an enabled sibling fleet peer without switching hosts first.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::warn;

use crate::auth::{CapabilitySet, RequestAuth};
use crate::db_types::SessionMeta;
use crate::fleet_aggregate::effective_self_identity;
use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::mcp_fleet::parse_fleet_hop;
use crate::server::RouterState;

const REMOTE_META_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_REMOTE_META_BYTES: usize = 64 * 1024;
const MAX_SESSION_ID_BYTES: usize = 256;
const MAX_TITLE_BYTES: usize = 512;
const MAX_CWD_BYTES: usize = 4096;

/// JSON request payload for `POST /api/fleet/sessions/meta`.
#[derive(Debug, Deserialize)]
pub struct FleetSessionMetaRequest {
    #[serde(default)]
    pub host_id: Option<String>,
    pub session_id: String,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Serialize)]
struct PeerMetaPayload<'a> {
    session_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<&'a str>,
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn validate_request(req: &FleetSessionMetaRequest) -> Result<&str, String> {
    let sid = req.session_id.trim();
    if sid.is_empty() {
        return Err("session_id must not be empty".to_owned());
    }
    if sid.len() > MAX_SESSION_ID_BYTES || sid.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("invalid session_id".to_owned());
    }
    if req.pinned.is_none() && req.archived.is_none() && req.title.is_none() && req.cwd.is_none() {
        return Err("at least one metadata field must be provided".to_owned());
    }
    if req
        .title
        .as_deref()
        .is_some_and(|t| t.len() > MAX_TITLE_BYTES)
    {
        return Err("title exceeds maximum length".to_owned());
    }
    if req.cwd.as_deref().is_some_and(|c| c.len() > MAX_CWD_BYTES) {
        return Err("cwd exceeds maximum length".to_owned());
    }
    Ok(sid)
}

async fn proxy_peer_meta(
    state: &RouterState,
    target: &str,
    sid: &str,
    req: &FleetSessionMetaRequest,
) -> axum::response::Response {
    let peer = match resolve_target_peer(state, target).await {
        Ok(p) => p,
        Err(err) => return err.into_response(),
    };
    let url = match peer_endpoint_url(&peer, "/api/meta") {
        Ok(u) => u,
        Err(err) => {
            return json_err(
                StatusCode::BAD_GATEWAY,
                format!("invalid peer endpoint: {err}"),
            );
        }
    };
    let self_id = effective_self_identity(state);
    let mut peer_hdrs = match peer_headers(&peer, Some(&self_id.host_id)) {
        Ok(h) => h,
        Err(err) => {
            return json_err(
                StatusCode::BAD_GATEWAY,
                format!("invalid peer headers: {err}"),
            );
        }
    };
    if let Ok(v) = reqwest::header::HeaderValue::from_str("1") {
        peer_hdrs.insert("x-redstart-fleet-hop", v);
    }
    let payload = PeerMetaPayload {
        session_id: sid,
        pinned: req.pinned,
        archived: req.archived,
        title: req.title.as_deref(),
        cwd: req.cwd.as_deref(),
    };
    let Ok(resp) = peer_http_client()
        .post(&url)
        .headers(peer_hdrs)
        .json(&payload)
        .timeout(REMOTE_META_TIMEOUT)
        .send()
        .await
    else {
        return json_err(
            StatusCode::BAD_GATEWAY,
            format!("Could not reach {} to update session", peer.name),
        );
    };
    if !resp.status().is_success() {
        return json_err(
            StatusCode::BAD_GATEWAY,
            format!(
                "Could not update session on {} (HTTP {})",
                peer.name,
                resp.status().as_u16()
            ),
        );
    }
    let bytes = match read_bounded_bytes(resp, MAX_REMOTE_META_BYTES).await {
        Ok(b) => b,
        Err(err) => {
            return json_err(
                StatusCode::BAD_GATEWAY,
                format!("Invalid response from {}: {err}", peer.name),
            );
        }
    };
    match serde_json::from_slice::<SessionMeta>(&bytes) {
        Ok(meta) => {
            crate::catalog_rev::bump_and_broadcast_meta_updated(
                state.app.registry.catalog_rev(),
                &state.phone_action_tx,
                Some(peer.host_id.as_deref().unwrap_or(&peer.id)),
                &meta,
            );
            Json(meta).into_response()
        }
        Err(_) => json_err(
            StatusCode::BAD_GATEWAY,
            format!("Invalid session metadata response from {}", peer.name),
        ),
    }
}

/// `POST /api/fleet/sessions/meta` — updates session metadata (`pinned`, `archived`, `title`,
/// `cwd`) on the local host or forwards a single-hop authenticated `POST /api/meta` to an enabled
/// sibling fleet peer.
pub(crate) async fn fleet_session_meta_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return json_err(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Ok(req) = serde_json::from_slice::<FleetSessionMetaRequest>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "invalid JSON payload");
    };
    let sid = match validate_request(&req) {
        Ok(s) => s,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let target_host = req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(target) = target_host.filter(|id| !is_self_target(&state, id)) else {
        if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
            return err.into_response();
        }
        let Some(db) = state.db().await else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "database unavailable");
        };
        return match db
            .upsert_meta(
                sid,
                req.pinned,
                req.archived,
                req.title.as_deref(),
                req.cwd.as_deref(),
            )
            .await
        {
            Ok(meta) => {
                crate::catalog_rev::bump_and_broadcast_meta_updated(
                    state.app.registry.catalog_rev(),
                    &state.phone_action_tx,
                    None,
                    &meta,
                );
                Json(meta).into_response()
            }
            Err(err) => {
                warn!(error = %err, "Failed upserting local session metadata via fleet route");
                json_err(StatusCode::INTERNAL_SERVER_ERROR, "internal database error")
            }
        };
    };

    if parse_fleet_hop(&headers) >= 1 {
        return json_err(
            StatusCode::BAD_REQUEST,
            "fleet session metadata update is single-hop only",
        );
    }
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::SESSIONS)) {
        return err.into_response();
    }
    proxy_peer_meta(&state, target, sid, &req).await
}
