use std::collections::HashMap;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{delete, get, post};
use maud::html;
use serde::Deserialize;
use serde_json::json;

use crate::agent_mcp_inject::local_mcp_url;
use crate::auth::RequestAuth;
use crate::fleet_aggregate::{effective_self_identity, enabled_peers};
use crate::fleet_routes::require_auth;
use crate::mcp_hub_catalog::{detect_local_mcp_overlaps, search_well_known_catalog};
use crate::mcp_hub_ledger::list_mcp_tool_ledger;
use crate::mcp_hub_mesh::resolve_and_sync_mesh_mcp;
use crate::mcp_hub_mesh_proxy::{patch_server_flags_handler, upsert_remote_override_handler};
use crate::mcp_hub_oauth::{
    complete_oauth_callback, default_oauth_callback_url, resolve_oauth_callback_url,
    start_oauth_flow,
};
use crate::mcp_hub_proxy::{MAX_PROXY_BODY_BYTES, proxy_mcp_post_handler};
use crate::mcp_hub_store::{
    McpHubServerPublic, UpsertMcpHubServerRequest, delete_mcp_hub_server, get_mcp_hub_server,
    list_mcp_hub_servers, list_scoped_attachments, set_scoped_attachments, upsert_mcp_hub_server,
};
use crate::server::RouterState;

const HUB_JSON_LIMIT: usize = 256 * 1024;

#[derive(Debug, Deserialize)]
struct StartOAuthRequest {
    #[serde(default)]
    callback_base_url: Option<String>,
    #[serde(default)]
    open_on_phone: bool,
}

#[derive(Debug, Deserialize)]
struct SetAttachmentsRequest {
    scope_kind: String,
    scope_id: String,
    #[serde(default)]
    server_ids: Vec<String>,
}

/// Mounts `/api/mcp-hub/*`, `/api/mcp-oauth/callback`, and `/mcp-proxy/{id}` (plus `/acp` mirrors).
pub(crate) fn routes() -> Router<RouterState> {
    let hub_api = Router::new()
        .route(
            "/servers",
            get(list_servers_handler).post(upsert_server_handler),
        )
        .route(
            "/servers/{id}",
            delete(delete_server_handler).patch(patch_server_flags_handler),
        )
        .route("/servers/{id}/flags", post(patch_server_flags_handler))
        .route("/remote/{id}", post(upsert_remote_override_handler))
        .route("/servers/{id}/oauth/start", post(start_oauth_handler))
        .route("/catalog", get(catalog_handler))
        .route("/ledger", get(ledger_handler))
        .route(
            "/attachments",
            get(get_attachments_handler).post(set_attachments_handler),
        )
        .layer(DefaultBodyLimit::max(HUB_JSON_LIMIT));

    let proxy = Router::new()
        .route("/mcp-proxy/{id}", post(proxy_mcp_post_handler))
        .route("/acp/mcp-proxy/{id}", post(proxy_mcp_post_handler))
        .layer(DefaultBodyLimit::max(MAX_PROXY_BODY_BYTES));

    Router::new()
        .nest("/api/mcp-hub", hub_api.clone())
        .nest("/acp/api/mcp-hub", hub_api)
        .route("/api/mcp-oauth/callback", get(oauth_callback_handler))
        .route("/acp/api/mcp-oauth/callback", get(oauth_callback_handler))
        .merge(proxy)
}

async fn list_servers_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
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
    let records = match list_mcp_hub_servers(db.pool()).await {
        Ok(r) => r,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("failed listing MCP hub servers: {err}")})),
            )
                .into_response();
        }
    };
    let overlaps = detect_local_mcp_overlaps(&records);
    let mesh_view = resolve_and_sync_mesh_mcp(&state, db.pool(), &records).await;
    let servers: Vec<McpHubServerPublic> = records
        .iter()
        .map(|r| {
            let mut pub_srv = McpHubServerPublic::from(r);
            if let Some(hosts) = mesh_view.overridden_by_local.get(&pub_srv.id) {
                pub_srv.overrides_remote_hosts.clone_from(hosts);
            }
            pub_srv
        })
        .collect();
    let local_proxy_base = local_mcp_url()
        .and_then(|u| u.strip_suffix("/mcp").map(ToOwned::to_owned))
        .map(|base| format!("{base}/mcp-proxy"));
    let identity = effective_self_identity(&state);
    let has_mesh_peers = enabled_peers(&state)
        .await
        .iter()
        .any(|p| p.role.as_deref() != Some("sandbox"));
    Json(json!({
        "servers": servers,
        "remote_servers": mesh_view.remote_servers,
        "host_name": identity.host_name,
        "has_mesh_peers": has_mesh_peers,
        "overlaps": overlaps,
        "callback_url": default_oauth_callback_url(None),
        "local_proxy_base": local_proxy_base
    }))
    .into_response()
}

async fn catalog_handler(
    State(_state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = require_auth(&auth) {
        return err.into_response();
    }
    let q = query.get("q").map(String::as_str);
    let items = search_well_known_catalog(q);
    Json(json!({ "catalog": items })).into_response()
}

async fn ledger_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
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
    let server_id = query.get("server_id").map(String::as_str);
    let run_id = query.get("run_id").map(String::as_str);
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50);
    match list_mcp_tool_ledger(db.pool(), server_id, run_id, limit).await {
        Ok(entries) => Json(json!({ "entries": entries })).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("failed listing MCP ledger: {err}")})),
        )
            .into_response(),
    }
}

async fn upsert_server_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<UpsertMcpHubServerRequest>,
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
    match upsert_mcp_hub_server(db.pool(), &req).await {
        Ok(saved) => {
            state
                .pending_oauth
                .invalidate_stale_for_server(&saved.id, saved.auth_epoch);
            let local = list_mcp_hub_servers(db.pool()).await.unwrap_or_default();
            let _ = resolve_and_sync_mesh_mcp(&state, db.pool(), &local).await;
            broadcast_hub_refresh(&state);
            Json(McpHubServerPublic::from(&saved)).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn delete_server_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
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
    match delete_mcp_hub_server(db.pool(), id.trim()).await {
        Ok(deleted) => {
            state.pending_oauth.invalidate_server(id.trim());
            if deleted {
                let local = list_mcp_hub_servers(db.pool()).await.unwrap_or_default();
                let _ = resolve_and_sync_mesh_mcp(&state, db.pool(), &local).await;
                broadcast_hub_refresh(&state);
            }
            Json(json!({ "deleted": deleted, "id": id.trim() })).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn start_oauth_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<StartOAuthRequest>>,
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
    let server = match get_mcp_hub_server(db.pool(), id.trim()).await {
        Ok(Some(s)) => s,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "unknown MCP hub server"})),
            )
                .into_response();
        }
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": err.to_string()})),
            )
                .into_response();
        }
    };
    let req = body.map(|Json(b)| b);
    let callback_override = req.as_ref().and_then(|r| r.callback_base_url.as_deref());
    if let Err(err) = resolve_oauth_callback_url(callback_override) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response();
    }
    match start_oauth_flow(db.pool(), &server, callback_override, &state.pending_oauth).await {
        Ok(started) => {
            if req.as_ref().is_some_and(|r| r.open_on_phone) {
                let frame = json!({
                    "jsonrpc": "2.0",
                    "method": "redstart/phone_action",
                    "params": {
                        "action": "open_url",
                        "url": started.authorize_url,
                        "label": format!("Connect {} (MCP OAuth)", server.name)
                    }
                });
                let _ = state.phone_action_tx.send(frame.to_string());
            }
            Json(started).into_response()
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn oauth_callback_handler(
    State(state): State<RouterState>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Some(oauth_err) = query.get("error").filter(|s| !s.trim().is_empty()) {
        let desc = query
            .get("error_description")
            .map_or("Authorization was declined or failed.", String::as_str);
        return (
            StatusCode::BAD_REQUEST,
            render_callback_html(false, &format!("OAuth error: {oauth_err}"), desc),
        );
    }
    let Some(state_param) = query.get("state").filter(|s| !s.trim().is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            render_callback_html(
                false,
                "Missing OAuth state",
                "Return to Redstart and try again.",
            ),
        );
    };
    let Some(code) = query.get("code").filter(|s| !s.trim().is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            render_callback_html(
                false,
                "Missing authorization code",
                "Return to Redstart and try again.",
            ),
        );
    };
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            render_callback_html(false, "Database unavailable", "Try again shortly."),
        );
    };
    match complete_oauth_callback(db.pool(), state_param, code, &state.pending_oauth).await {
        Ok((_server_id, server_name)) => {
            broadcast_hub_refresh(&state);
            (
                StatusCode::OK,
                render_callback_html(
                    true,
                    &format!("Connected {server_name}"),
                    "Tokens are stored securely on your Redstart host. You can close this tab and return to Redstart.",
                ),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            render_callback_html(false, "Connection failed", &err.to_string()),
        ),
    }
}

async fn get_attachments_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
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
    let scope_kind = query.get("scope_kind").map_or("session", String::as_str);
    let scope_id = query.get("scope_id").map_or("", String::as_str);
    match list_scoped_attachments(db.pool(), scope_kind, scope_id).await {
        Ok(ids) => Json(json!({
            "scope_kind": scope_kind,
            "scope_id": scope_id,
            "server_ids": ids
        }))
        .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn set_attachments_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<SetAttachmentsRequest>,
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
    match set_scoped_attachments(db.pool(), &req.scope_kind, &req.scope_id, &req.server_ids).await {
        Ok(saved) => Json(json!({
            "scope_kind": req.scope_kind,
            "scope_id": req.scope_id,
            "server_ids": saved
        }))
        .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

fn broadcast_hub_refresh(state: &RouterState) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": { "action": "refresh_mcp_hub" }
    });
    let _ = state.phone_action_tx.send(frame.to_string());
}

fn render_callback_html(ok: bool, title: &str, detail: &str) -> Html<String> {
    let accent = if ok { "#22c55e" } else { "#ef4444" };
    let markup = html! {
        (maud::DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) " — Redstart MCP Hub" }
                style {
                    "body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0b1220;color:#e2e8f0;font-family:-apple-system,BlinkMacSystemFont,system-ui,sans-serif;padding:1.25rem;}"
                    ".card{max-width:440px;width:100%;background:#111b2e;border:1px solid #1e293b;border-radius:14px;padding:1.5rem;box-shadow:0 12px 32px rgba(0,0,0,0.4);}"
                    ".badge{display:inline-block;padding:0.2rem 0.55rem;border-radius:999px;font-size:0.75rem;font-weight:600;margin-bottom:0.65rem;}"
                    "h1{margin:0 0 0.5rem;font-size:1.15rem;} p{margin:0;color:#94a3b8;font-size:0.9rem;line-height:1.45;}"
                }
            }
            body {
                div class="card" {
                    span class="badge" style=(format!("background:{accent}22;color:{accent};border:1px solid {accent}55;")) {
                        @if ok { "MCP Hub Connected" } @else { "MCP Hub OAuth" }
                    }
                    h1 { (title) }
                    p { (detail) }
                }
            }
        }
    };
    Html(markup.into_string())
}
