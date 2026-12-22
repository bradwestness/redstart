//! Axum HTTP and E2EE WebSocket routes for Redstart's sandboxed virtual browser viewport:
//! - `GET/POST /api/vdisplay/sessions`
//! - `POST /api/vdisplay/sessions/{id}/control`
//! - `DELETE /api/vdisplay/sessions/{id}`
//! - `GET /ws/vdisplay` (P-256 ECDH + HKDF-SHA256 + AES-256-GCM binary live stream)

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Extension;
use axum::Router;
use axum::extract::{ConnectInfo, Path as AxumPath, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post};
use redstart_protocol::virtual_display::{DisplayControlMode, MAX_VDISPLAY_WIRE_FRAME_BYTES};
use serde::Deserialize;
use serde_json::json;
use tracing::warn;

use crate::auth::{CapabilitySet, RequestAuth, TailscaleAuthConfig};
use crate::db::ServerDb;
use crate::lsp_manager::LspManager;
use crate::pty_security::is_secure_pty_request;
use crate::server::{AppState, RouterState, build_router_inner, is_allowed_ws_origin};
use crate::server_state::init_router_state_full;
use crate::vdisplay_backend::discover_chromium_binary;
use crate::vdisplay_manager::VirtualDisplayManager;
use crate::vdisplay_ws::handle_vdisplay_socket;

const MAX_VDISPLAY_WS_BYTES: usize = MAX_VDISPLAY_WIRE_FRAME_BYTES + 1024;

#[derive(Debug, Deserialize)]
struct CreateDisplayRequest {
    url: Option<String>,
    width: Option<u16>,
    height: Option<u16>,
    control_mode: Option<DisplayControlMode>,
}

#[derive(Debug, Deserialize)]
struct SetControlRequest {
    mode: DisplayControlMode,
    reason: Option<String>,
}

/// Registers `/api/vdisplay/*` and `/ws/vdisplay` routes (and `/acp` mirrors).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/api/vdisplay/sessions",
            get(list_displays_handler).post(create_display_handler),
        )
        .route(
            "/acp/api/vdisplay/sessions",
            get(list_displays_handler).post(create_display_handler),
        )
        .route(
            "/api/vdisplay/sessions/{id}/control",
            post(set_control_handler),
        )
        .route(
            "/acp/api/vdisplay/sessions/{id}/control",
            post(set_control_handler),
        )
        .route("/api/vdisplay/sessions/{id}", delete(close_display_handler))
        .route(
            "/acp/api/vdisplay/sessions/{id}",
            delete(close_display_handler),
        )
        .route("/ws/vdisplay", get(vdisplay_ws_handler))
        .route("/acp/ws/vdisplay", get(vdisplay_ws_handler))
}

/// Builds the live daemon router with externally owned `LspManager` and `VirtualDisplayManager`
/// so `main` can await graceful shutdown on exit.
pub fn build_router_with_runtime(
    state: AppState,
    tailscale_auth: TailscaleAuthConfig,
    lsp: Arc<LspManager>,
    vdisplay: Arc<VirtualDisplayManager>,
) -> Router {
    let rs = init_router_state_full(
        state,
        None,
        Some(ServerDb::default_uploads_dir()),
        tailscale_auth,
        true,
        lsp,
        vdisplay,
    );
    build_router_inner(rs)
}

/// Builds a router backed by an explicit `ServerDb`, `TailscaleAuthConfig`, and custom
/// `VirtualDisplayManager` (used by deterministic mock-CDP integration tests).
pub fn build_router_with_db_auth_and_vdisplay(
    state: AppState,
    db: ServerDb,
    tailscale_auth: TailscaleAuthConfig,
    vdisplay: Arc<VirtualDisplayManager>,
) -> Router {
    let rs = init_router_state_full(
        state,
        Some(db),
        None,
        tailscale_auth,
        false,
        Arc::new(LspManager::new()),
        vdisplay,
    );
    build_router_inner(rs)
}

async fn list_displays_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::DESKTOP) {
        return resp.into_response();
    }
    let sessions = state.vdisplay.list_sessions();
    let browser_available = discover_chromium_binary().is_some();
    Json(json!({
        "computer_use_enabled": state.vdisplay.computer_use_enabled(),
        "browser_available": browser_available,
        "sessions": sessions,
    }))
    .into_response()
}

async fn create_display_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<CreateDisplayRequest>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::DESKTOP) {
        return resp.into_response();
    }
    // Human-initiated sessions default to HumanControl so users can browse immediately.
    let initial_mode = req.control_mode.unwrap_or(DisplayControlMode::HumanControl);
    match state
        .vdisplay
        .create_session(req.url.as_deref(), req.width, req.height, initial_mode)
        .await
    {
        Ok(summary) => (StatusCode::CREATED, Json(summary)).into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, Json(json!({ "error": err }))).into_response(),
    }
}

async fn set_control_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SetControlRequest>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::DESKTOP) {
        return resp.into_response();
    }
    match state
        .vdisplay
        .set_control_mode(&id, req.mode, req.reason)
        .await
    {
        Ok(summary) => Json(summary).into_response(),
        Err(err) => (StatusCode::NOT_FOUND, Json(json!({ "error": err }))).into_response(),
    }
}

async fn close_display_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::DESKTOP) {
        return resp.into_response();
    }
    if state.vdisplay.close_session(&id, "closed by user").await {
        StatusCode::NO_CONTENT.into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("virtual display `{id}` not found") })),
        )
            .into_response()
    }
}

async fn vdisplay_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    if !is_allowed_ws_origin(&headers) {
        warn!("Rejected cross-origin /ws/vdisplay upgrade");
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(code) = auth.require_status(CapabilitySet::DESKTOP) {
        return code.into_response();
    }
    let peer_addr = connect_info.map(|Extension(ConnectInfo(addr))| addr);
    if !is_secure_pty_request(peer_addr, &headers) {
        warn!("Rejected plaintext or non-loopback /ws/vdisplay request");
        return (
            StatusCode::UPGRADE_REQUIRED,
            "Virtual Display requires encrypted wss:// (e.g. tailscale serve) or localhost.",
        )
            .into_response();
    }

    let mgr = Arc::clone(&state.vdisplay);
    ws.max_message_size(MAX_VDISPLAY_WS_BYTES)
        .max_frame_size(MAX_VDISPLAY_WS_BYTES)
        .on_upgrade(move |socket| handle_vdisplay_socket(socket, mgr))
}
