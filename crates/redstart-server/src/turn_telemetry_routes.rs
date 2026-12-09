//! Axum HTTP API routes for per-session turn performance telemetry.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use serde_json::json;

use crate::auth::RequestAuth;
use crate::fleet_routes::require_auth;
use crate::server::RouterState;
use crate::turn_telemetry_store::{MAX_TELEMETRY_TURNS_LIST, list_session_turn_telemetry};

/// Mounts `GET /api/sessions/{session_id}/telemetry` (and `/acp` mirror).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/api/sessions/{session_id}/telemetry",
            get(session_telemetry_handler),
        )
        .route(
            "/acp/api/sessions/{session_id}/telemetry",
            get(session_telemetry_handler),
        )
}

async fn session_telemetry_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(session_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&auth) {
        return resp.into_response();
    }
    let clean_sid = session_id.trim();
    if clean_sid.is_empty() || clean_sid.len() > 256 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid session_id" })),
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
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(MAX_TELEMETRY_TURNS_LIST);
    match list_session_turn_telemetry(db.pool(), clean_sid, limit).await {
        Ok(turns) => Json(json!({
            "session_id": clean_sid,
            "turns": turns
        }))
        .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("failed loading turn telemetry: {err}") })),
        )
            .into_response(),
    }
}
