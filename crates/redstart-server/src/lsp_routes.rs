//! Axum HTTP routes for workspace LSP diagnostics and server pool status.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use redstart_protocol::lsp::LspSeverity;
use serde_json::json;

use crate::auth::{CapabilitySet, RequestAuth, TailscaleAuthConfig};
use crate::db::ServerDb;
use crate::lsp_manager::LspManager;
use crate::server::{AppState, RouterState, build_router_inner, resolve_query_cwd};
use crate::server_state::init_router_state_with_lsp;

/// Builds the Axum sub-router for `/api/workspace/diagnostics` and `/api/workspace/lsp/status`.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/api/workspace/diagnostics",
            get(workspace_diagnostics_handler),
        )
        .route(
            "/acp/api/workspace/diagnostics",
            get(workspace_diagnostics_handler),
        )
        .route(
            "/api/workspace/lsp/status",
            get(workspace_lsp_status_handler),
        )
        .route(
            "/acp/api/workspace/lsp/status",
            get(workspace_lsp_status_handler),
        )
}

/// Builds the live daemon router with Tailscale auth, background mesh discovery, and an
/// externally owned `LspManager` so `main` can await graceful `lsp.shutdown_all()` on exit.
pub fn build_router_with_auth_and_lsp(
    state: AppState,
    tailscale_auth: TailscaleAuthConfig,
    lsp: Arc<LspManager>,
) -> Router {
    let rs = init_router_state_with_lsp(
        state,
        None,
        Some(ServerDb::default_uploads_dir()),
        tailscale_auth,
        true,
        lsp,
    );
    build_router_inner(rs)
}

/// Builds a router backed by an explicit `ServerDb`, `TailscaleAuthConfig`, and custom
/// `LspManager` (used by deterministic mock-LSP integration tests).
pub fn build_router_with_db_auth_and_lsp(
    state: AppState,
    db: ServerDb,
    tailscale_auth: TailscaleAuthConfig,
    lsp: Arc<LspManager>,
) -> Router {
    let rs = init_router_state_with_lsp(state, Some(db), None, tailscale_auth, false, lsp);
    build_router_inner(rs)
}

async fn workspace_diagnostics_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::WORKSPACE) {
        return resp.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let path = query.get("path").map(String::as_str);
    let language = query.get("language").map(String::as_str);
    let severity = query
        .get("severity")
        .and_then(|s| LspSeverity::parse_filter(s));
    match state.lsp.diagnostics(&cwd, path, language, severity).await {
        Ok(snapshot) => Json(snapshot).into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, Json(json!({ "error": err }))).into_response(),
    }
}

async fn workspace_lsp_status_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::WORKSPACE) {
        return resp.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let status = state.lsp.workspace_status(&cwd);
    Json(status).into_response()
}
