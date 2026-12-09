use std::collections::HashMap;

use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::attention::{
    AttentionResolveError, ResolveElicitationInput, ResolvePermissionInput,
    collect_attention_inbox, resolve_attention_elicitation, resolve_attention_permission,
};
use crate::db_attention::now_epoch_millis;
use crate::indexer_state::broadcast_attention_changed;
use crate::server::{RouterState, is_authorized};

const MAX_SESSION_ID_BYTES: usize = 256;
const MAX_ATTENTION_BODY_BYTES: usize = 64 * 1024;

/// Builds the Axum sub-router for the cross-agent Needs Attention Inbox JSON API.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/attention", get(get_attention_handler))
        .route("/acp/api/attention", get(get_attention_handler))
        .route(
            "/api/attention/permission",
            post(resolve_permission_handler),
        )
        .route(
            "/acp/api/attention/permission",
            post(resolve_permission_handler),
        )
        .route(
            "/api/attention/elicitation",
            post(resolve_elicitation_handler),
        )
        .route(
            "/acp/api/attention/elicitation",
            post(resolve_elicitation_handler),
        )
        .route("/api/attention/mark-all-read", post(mark_all_read_handler))
        .route(
            "/acp/api/attention/mark-all-read",
            post(mark_all_read_handler),
        )
        .route(
            "/api/attention/{session_id}/read",
            post(mark_session_read_handler),
        )
        .route(
            "/acp/api/attention/{session_id}/read",
            post(mark_session_read_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_ATTENTION_BODY_BYTES))
        .merge(crate::run_routes::routes())
}

async fn get_attention_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let inbox = collect_attention_inbox(&state).await;
    Json(inbox).into_response()
}

async fn resolve_permission_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<ResolvePermissionInput>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match resolve_attention_permission(&state, &body).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => resolve_error_response(err),
    }
}

async fn resolve_elicitation_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<ResolveElicitationInput>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match resolve_attention_elicitation(&state, &body).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => resolve_error_response(err),
    }
}

async fn mark_session_read_handler(
    State(state): State<RouterState>,
    AxumPath(raw_session_id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let session_id = raw_session_id.trim();
    if session_id.is_empty() || session_id.len() > MAX_SESSION_ID_BYTES {
        return (StatusCode::BAD_REQUEST, "invalid session_id").into_response();
    }
    let Some(db) = state.db().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response();
    };
    match db.mark_session_read(session_id, now_epoch_millis()).await {
        Ok(changed) => {
            if changed {
                broadcast_attention_changed(&state.phone_action_tx, None, Some(session_id));
            }
            Json(json!({ "ok": true, "changed": changed })).into_response()
        }
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

async fn mark_all_read_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response();
    };
    match db.mark_all_sessions_read(now_epoch_millis()).await {
        Ok(cleared) => {
            if cleared > 0 {
                broadcast_attention_changed(&state.phone_action_tx, None, None);
            }
            Json(json!({ "ok": true, "cleared": cleared })).into_response()
        }
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

fn resolve_error_response(err: AttentionResolveError) -> axum::response::Response {
    match err {
        AttentionResolveError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
        AttentionResolveError::NotFound(msg) => (StatusCode::NOT_FOUND, msg).into_response(),
        AttentionResolveError::AlreadyResolved => {
            (StatusCode::CONFLICT, "request already resolved").into_response()
        }
        AttentionResolveError::Transport(msg) => (StatusCode::BAD_GATEWAY, msg).into_response(),
    }
}
