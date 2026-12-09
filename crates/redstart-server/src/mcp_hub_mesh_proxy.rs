//! Single-hop Tailscale proxy forwarding for mesh-shared MCP servers and HTTP route handlers
//! for 1-tap local flag toggling (`PATCH /api/mcp-hub/servers/{id}`) and remote overrides
//! (`POST /api/mcp-hub/remote/{id}`).

use std::sync::LazyLock;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::auth::RequestAuth;
use crate::fleet_aggregate::{effective_self_identity, enabled_peers};
use crate::fleet_client::read_bounded_bytes;
use crate::fleet_routes::require_auth;
use crate::mcp_hub_mesh::{
    UpsertRemoteMcpOverrideRequest, list_remote_mcp_overrides, resolve_and_sync_mesh_mcp,
    resolve_mesh_shared_mcp, upsert_remote_mcp_override,
};
use crate::mcp_hub_policy::mcp_tool_error_or_502;
use crate::mcp_hub_proxy::MAX_PROXY_BODY_BYTES;
use crate::mcp_hub_store::{
    McpHubServerPublic, list_mcp_hub_servers, normalize_hub_server_id, patch_mcp_hub_server_flags,
};
use crate::server::RouterState;

/// HTTP header enforcing strictly single-hop peer-to-peer MCP proxy forwarding.
pub const MCP_PROXY_HOP_HEADER: &str = "x-redstart-mcp-hop";
/// Maximum allowed MCP proxy hops (1 = local host -> owning tailnet host, never transitive).
pub const MAX_MCP_PROXY_HOPS: u8 = 1;
const REMOTE_MCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REMOTE_MCP_TIMEOUT: Duration = Duration::from_secs(185);

static REMOTE_MCP_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(REMOTE_MCP_CONNECT_TIMEOUT)
        .timeout(REMOTE_MCP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

/// Request payload for `PATCH /api/mcp-hub/servers/{id}`.
#[derive(Debug, Deserialize)]
pub(crate) struct PatchServerFlagsRequest {
    #[serde(default)]
    pub share_with_fleet: Option<bool>,
    #[serde(default)]
    pub attach_default: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Resolved single-hop forwarding target for a local agent's `/mcp-proxy/{id}` call.
#[derive(Debug, Clone)]
pub struct RemoteMcpProxyTarget {
    pub server_id: String,
    pub provider_host_id: String,
    pub provider_host_name: String,
    pub proxy_url: String,
    pub bearer_token: Option<String>,
}

/// Parses `X-Redstart-Mcp-Hop` header (defaults to 0 when absent; returns `Err` on malformed/overflow).
pub fn parse_mcp_proxy_hop(headers: &HeaderMap) -> Result<u8, &'static str> {
    let Some(raw) = headers.get(MCP_PROXY_HOP_HEADER) else {
        return Ok(0);
    };
    let s = raw
        .to_str()
        .map_err(|_| "invalid X-Redstart-Mcp-Hop header")?
        .trim();
    if s.is_empty() {
        return Ok(0);
    }
    s.parse::<u8>()
        .map_err(|_| "invalid X-Redstart-Mcp-Hop header")
}

/// Resolves an active single-hop remote MCP proxy target for a local agent request.
pub(crate) async fn resolve_active_remote_mcp_target(
    state: &RouterState,
    pool: &SqlitePool,
    server_id: &str,
) -> Option<RemoteMcpProxyTarget> {
    let clean_id = normalize_hub_server_id(server_id).ok()?;
    let local = list_mcp_hub_servers(pool).await.ok()?;
    let effective = enabled_peers(state).await;
    let mesh_peers = state.mesh.cached_peers().await;
    let overrides = list_remote_mcp_overrides(pool).await.unwrap_or_default();
    let self_id = effective_self_identity(state).host_id;
    let view = resolve_mesh_shared_mcp(&local, &effective, &mesh_peers, &overrides, &self_id);
    let remote = view
        .remote_servers
        .into_iter()
        .find(|r| r.id == clean_id && r.enabled)?;
    let bearer_token = effective
        .iter()
        .find(|p| {
            p.host_id
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(&remote.active_host_id))
                && same_url_origin(&p.web_url, &remote.active_proxy_url)
        })
        .and_then(|p| p.token.clone())
        .filter(|t| !t.is_empty());
    Some(RemoteMcpProxyTarget {
        server_id: remote.id,
        provider_host_id: remote.active_host_id,
        provider_host_name: remote.active_host_name,
        proxy_url: remote.active_proxy_url,
        bearer_token,
    })
}

/// Returns `true` only if both URLs parse cleanly and share the exact same origin
/// (scheme, host case-insensitively, and effective port).
#[must_use]
pub fn same_url_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (reqwest::Url::parse(a.trim()), reqwest::Url::parse(b.trim())) else {
        return false;
    };
    let (Some(ha), Some(hb)) = (ua.host_str(), ub.host_str()) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ha.eq_ignore_ascii_case(hb)
        && ua.port_or_known_default() == ub.port_or_known_default()
}

/// Forwards a local agent's MCP JSON-RPC POST to the owning tailnet host's `/mcp-proxy/{id}`
/// with strictly single-hop protection (`X-Redstart-Mcp-Hop: 1`) and zero local secret leakage.
pub(crate) async fn forward_remote_mcp_proxy(
    state: &RouterState,
    target: &RemoteMcpProxyTarget,
    incoming_headers: &HeaderMap,
    payload: &Value,
    body: &Bytes,
) -> Response {
    let accept = incoming_headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json, text/event-stream");
    let self_id = effective_self_identity(state).host_id;

    let mut req = REMOTE_MCP_HTTP_CLIENT
        .post(&target.proxy_url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, accept)
        .header(MCP_PROXY_HOP_HEADER, "1")
        .header("x-redstart-host-id", self_id)
        .body(body.clone());

    if let Some(tok) = target.bearer_token.as_deref() {
        req = req.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    for passthrough in ["mcp-session-id", "x-idempotency-key"] {
        if let Some(val) = incoming_headers
            .get(passthrough)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
        {
            req = req.header(passthrough, val);
        }
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            return mcp_tool_error_or_502(
                payload,
                &format!(
                    "Shared MCP `{}` via {} is unreachable: {err}",
                    target.server_id, target.provider_host_name
                ),
            );
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();
    let mcp_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let replayed = resp
        .headers()
        .get("x-redstart-idempotency-replay")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));

    let bytes = match read_bounded_bytes(resp, MAX_PROXY_BODY_BYTES).await {
        Ok(b) => b,
        Err(err) => {
            return mcp_tool_error_or_502(
                payload,
                &format!(
                    "Shared MCP `{}` via {} returned an invalid response: {err}",
                    target.server_id, target.provider_host_name
                ),
            );
        }
    };

    let mut builder = Response::builder().status(status);
    if let Ok(ct) = HeaderValue::from_str(&content_type) {
        builder = builder.header(header::CONTENT_TYPE, ct);
    }
    if let Some(sid) = mcp_sid.as_deref()
        && let Ok(hv) = HeaderValue::from_str(sid)
    {
        builder = builder.header("mcp-session-id", hv);
    }
    if replayed {
        builder = builder.header("x-redstart-idempotency-replay", "true");
    }
    builder
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// `PATCH /api/mcp-hub/servers/{id}` — toggles `share_with_fleet`, `attach_default`, or `enabled`.
pub(crate) async fn patch_server_flags_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PatchServerFlagsRequest>,
) -> impl IntoResponse {
    if let Err(err) = require_auth(&auth) {
        return err.into_response();
    }
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "database unavailable"})),
        )
            .into_response();
    };
    match patch_mcp_hub_server_flags(
        db.pool(),
        id.trim(),
        req.share_with_fleet,
        req.attach_default,
        req.enabled,
    )
    .await
    {
        Ok(Some(saved)) => {
            let local = list_mcp_hub_servers(db.pool()).await.unwrap_or_default();
            let _ = resolve_and_sync_mesh_mcp(&state, db.pool(), &local).await;
            broadcast_mesh_hub_refresh(&state);
            Json(McpHubServerPublic::from(&saved)).into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "MCP server not found"})),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

/// `POST /api/mcp-hub/remote/{id}` — toggles `Use here` (`enabled`) or switches provider host.
pub(crate) async fn upsert_remote_override_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpsertRemoteMcpOverrideRequest>,
) -> impl IntoResponse {
    if let Err(err) = require_auth(&auth) {
        return err.into_response();
    }
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "database unavailable"})),
        )
            .into_response();
    };
    match upsert_remote_mcp_override(db.pool(), id.trim(), &req).await {
        Ok(saved) => {
            let local = list_mcp_hub_servers(db.pool()).await.unwrap_or_default();
            let _ = resolve_and_sync_mesh_mcp(&state, db.pool(), &local).await;
            broadcast_mesh_hub_refresh(&state);
            Json(saved).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

fn broadcast_mesh_hub_refresh(state: &RouterState) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": { "action": "refresh_mcp_hub" }
    });
    let _ = state.phone_action_tx.send(frame.to_string());
}
