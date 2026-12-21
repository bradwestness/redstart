//! Axum JSON API & HTMX Maud partial routes for Dynamic Agent Panels.

use std::collections::HashMap;
use std::path::Path;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{delete, get, post};
use redstart_protocol::dynamic_panel::{SessionPanelRecord, is_valid_panel_id};
use serde_json::json;

use crate::auth::{AuthPrincipal, CapabilitySet, RequestAuth};
use crate::db::ServerDb;
use crate::db_panels::{broadcast_panels_changed, delete_session_panel, list_session_panels};
use crate::panels_actions::{PanelActionRequest, dispatch_panel_action};
use crate::panels_live::{LivePanelEvalContext, resolve_live_binding};
use crate::server::{RouterState, resolve_query_cwd};
use crate::web_host_partial::query_prefers_dark_theme;
use crate::web_panels_partial::render_panels_deck;

const MAX_PANEL_ACTION_BODY_BYTES: usize = 32 * 1024;
const MAX_SESSION_ID_BYTES: usize = 256;

/// Builds the Axum sub-router for `/api/sessions/{session_id}/panels*` and `/partials/panels`.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/api/sessions/{session_id}/panels",
            get(list_panels_handler),
        )
        .route(
            "/acp/api/sessions/{session_id}/panels",
            get(list_panels_handler),
        )
        .route(
            "/api/sessions/{session_id}/panels/{panel_id}",
            delete(delete_panel_handler),
        )
        .route(
            "/acp/api/sessions/{session_id}/panels/{panel_id}",
            delete(delete_panel_handler),
        )
        .route(
            "/api/sessions/{session_id}/panels/{panel_id}/action",
            post(panel_action_handler),
        )
        .route(
            "/acp/api/sessions/{session_id}/panels/{panel_id}/action",
            post(panel_action_handler),
        )
        .route("/partials/panels", get(partial_panels_handler))
        .route("/acp/partials/panels", get(partial_panels_handler))
        .layer(DefaultBodyLimit::max(MAX_PANEL_ACTION_BODY_BYTES))
}

fn validate_session_id(raw: &str) -> Result<&str, (StatusCode, Json<serde_json::Value>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SESSION_ID_BYTES || trimmed.contains('\0') {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid session_id" })),
        ));
    }
    Ok(trimmed)
}

async fn resolve_session_panels(
    state: &RouterState,
    auth: &AuthPrincipal,
    db: &ServerDb,
    session_id: &str,
    cwd: &Path,
) -> Result<Vec<SessionPanelRecord>, String> {
    let stored = list_session_panels(db.pool(), session_id)
        .await
        .map_err(|e| format!("failed loading panels: {e}"))?;
    let running_agents = state
        .app
        .registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.running)
        .map(|a| a.label)
        .collect();
    let eval_ctx = LivePanelEvalContext {
        auth,
        session_id,
        cwd,
        running_agents,
        host_metrics: Some(&state.host_metrics),
        db: Some(db),
        lsp: Some(&state.lsp),
    };
    let mut resolved = Vec::with_capacity(stored.len());
    for item in stored {
        let (live_blocks, live_error) = if let Some(binding) = item.spec.live_binding.as_ref() {
            resolve_live_binding(binding, &eval_ctx).await
        } else {
            (Vec::new(), None)
        };
        resolved.push(item.into_wire_record(live_blocks, live_error));
    }
    Ok(resolved)
}

async fn list_panels_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(session_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::SESSIONS) {
        return resp.into_response();
    }
    let sid = match validate_session_id(&session_id) {
        Ok(s) => s,
        Err(resp) => return resp.into_response(),
    };
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "database unavailable" })),
        )
            .into_response();
    };
    let cwd = resolve_query_cwd(&query);
    match resolve_session_panels(&state, &auth, db, sid, &cwd).await {
        Ok(panels) => Json(json!({
            "session_id": sid,
            "count": panels.len(),
            "panels": panels
        }))
        .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err })),
        )
            .into_response(),
    }
}

async fn partial_panels_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_html(CapabilitySet::SESSIONS) {
        return resp;
    }
    let sid = query
        .get("session_id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= MAX_SESSION_ID_BYTES && !s.contains('\0'));
    let dark = query_prefers_dark_theme(&query);
    let Some(session_id) = sid else {
        return Html(render_panels_deck("", &[], dark).into_string()).into_response();
    };
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Html("<div class=\"rs-muted\">Panels database unavailable.</div>".to_owned()),
        )
            .into_response();
    };
    let cwd = resolve_query_cwd(&query);
    match resolve_session_panels(&state, &auth, db, session_id, &cwd).await {
        Ok(panels) => {
            Html(render_panels_deck(session_id, &panels, dark).into_string()).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(
                maud::html! {
                    div class="rs-muted" { "Failed loading panels: " (err) }
                }
                .into_string(),
            ),
        )
            .into_response(),
    }
}

async fn delete_panel_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath((session_id, panel_id)): AxumPath<(String, String)>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::SESSIONS) {
        return resp.into_response();
    }
    let sid = match validate_session_id(&session_id) {
        Ok(s) => s,
        Err(resp) => return resp.into_response(),
    };
    if !is_valid_panel_id(&panel_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid panel_id" })),
        )
            .into_response();
    }
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "database unavailable" })),
        )
            .into_response();
    };
    match delete_session_panel(db.pool(), sid, &panel_id).await {
        Ok(removed) => {
            if removed {
                broadcast_panels_changed(&state.phone_action_tx, sid, Some(&panel_id), "removed");
            }
            Json(json!({ "ok": true, "removed": removed, "panel_id": panel_id })).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn panel_action_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath((session_id, panel_id)): AxumPath<(String, String)>,
    Json(req): Json<PanelActionRequest>,
) -> impl IntoResponse {
    if let Err(resp) = auth.require_json(CapabilitySet::SESSIONS) {
        return resp.into_response();
    }
    let sid = match validate_session_id(&session_id) {
        Ok(s) => s,
        Err(resp) => return resp.into_response(),
    };
    if !is_valid_panel_id(&panel_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid panel_id" })),
        )
            .into_response();
    }
    let Some(db) = state.db().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "database unavailable" })),
        )
            .into_response();
    };
    dispatch_panel_action(&state, db, sid, &panel_id, &req).await
}
