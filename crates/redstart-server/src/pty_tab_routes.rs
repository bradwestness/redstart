//! Owner-scoped HTTPS/loopback-only REST routes for managing persistent multi-tab Private Shell
//! PTY sessions and authenticated cross-device E2EE handoff tokens.
//!
//! Security & privacy invariants:
//! - Enforces `auth.is_authenticated()`, `is_secure_pty_request`, `owner_key_from_auth`, and
//!   CSRF Origin checks on mutating endpoints.
//! - Strictly RAM-only; never exposes PTY stdout bytes or long-lived resume tokens in list responses.
//! - Handoff tokens are single-use, 30s TTL, owner-scoped, and returned with `Cache-Control: no-store`.

use std::net::SocketAddr;

use axum::Extension;
use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, patch, post};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{AuthPrincipal, RequestAuth};
use crate::pty_registry::{MAX_CONCURRENT_PTY_SESSIONS, PtyRegistryError, owner_key_from_auth};
use crate::pty_security::is_secure_pty_request;
use crate::server::{RouterState, is_allowed_ws_origin};

const MAX_PTY_TAB_BODY_BYTES: usize = 8 * 1024;
const MAX_PTY_SESSION_ID_CHARS: usize = 128;

/// Registers `/api/pty/tabs*` and `/acp/api/pty/tabs*` routes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/pty/tabs", get(list_pty_tabs_handler))
        .route("/acp/api/pty/tabs", get(list_pty_tabs_handler))
        .route(
            "/api/pty/tabs/{session_id}/handoff",
            post(handoff_pty_tab_handler),
        )
        .route(
            "/acp/api/pty/tabs/{session_id}/handoff",
            post(handoff_pty_tab_handler),
        )
        .route(
            "/api/pty/tabs/{session_id}",
            patch(update_pty_tab_handler).delete(delete_pty_tab_handler),
        )
        .route(
            "/acp/api/pty/tabs/{session_id}",
            patch(update_pty_tab_handler).delete(delete_pty_tab_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_PTY_TAB_BODY_BYTES))
}

#[derive(Debug, Deserialize)]
struct UpdatePtyTabRequest {
    label: Option<String>,
    persistent: Option<bool>,
}

fn require_secure_pty_owner(
    auth: &AuthPrincipal,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
    require_same_origin: bool,
) -> Result<String, Response> {
    if require_same_origin && !is_allowed_ws_origin(headers) {
        return Err(StatusCode::FORBIDDEN.into_response());
    }
    if !auth.is_authenticated() {
        return Err(StatusCode::UNAUTHORIZED.into_response());
    }
    let peer_addr = connect_info.map(|Extension(ConnectInfo(addr))| addr);
    if !is_secure_pty_request(peer_addr, headers) {
        return Err((
            StatusCode::UPGRADE_REQUIRED,
            Json(json!({
                "error": "Private Shell requires encrypted https/wss or local loopback."
            })),
        )
            .into_response());
    }
    owner_key_from_auth(auth).ok_or_else(|| StatusCode::FORBIDDEN.into_response())
}

fn validate_pty_session_id(raw: &str) -> Result<&str, Response> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_PTY_SESSION_ID_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid session_id" })),
        )
            .into_response());
    }
    Ok(trimmed)
}

async fn list_pty_tabs_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let owner_key = match require_secure_pty_owner(&auth, connect_info, &headers, false) {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let tabs = state.pty_registry.list_tabs_for_owner(&owner_key);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "tabs": tabs,
            "max_sessions": MAX_CONCURRENT_PTY_SESSIONS
        })),
    )
        .into_response()
}

async fn handoff_pty_tab_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
) -> Response {
    let owner_key = match require_secure_pty_owner(&auth, connect_info, &headers, true) {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let sid = match validate_pty_session_id(&session_id) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match state.pty_registry.issue_handoff_for_owner(sid, &owner_key) {
        Ok((token, summary)) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "session_id": summary.session_id,
                "resume_token": token.as_str(),
                "label": summary.label,
                "shell": summary.shell,
                "cwd": summary.cwd,
                "persistent": summary.persistent,
            })),
        )
            .into_response(),
        Err(PtyRegistryError::SessionExpired) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Private Shell tab not found or expired" })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed issuing handoff token" })),
        )
            .into_response(),
    }
}

async fn update_pty_tab_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
    Json(req): Json<UpdatePtyTabRequest>,
) -> Response {
    let owner_key = match require_secure_pty_owner(&auth, connect_info, &headers, true) {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let sid = match validate_pty_session_id(&session_id) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match state.pty_registry.update_tab_for_owner(
        sid,
        &owner_key,
        req.label.as_deref(),
        req.persistent,
    ) {
        Some(tab) => ([(header::CACHE_CONTROL, "no-store")], Json(tab)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Private Shell tab not found" })),
        )
            .into_response(),
    }
}

async fn delete_pty_tab_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
) -> Response {
    let owner_key = match require_secure_pty_owner(&auth, connect_info, &headers, true) {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let sid = match validate_pty_session_id(&session_id) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let removed = state.pty_registry.terminate_for_owner(sid, &owner_key);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "ok": true, "removed": removed, "session_id": sid })),
    )
        .into_response()
}
