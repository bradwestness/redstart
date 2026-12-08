use std::collections::HashMap;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde_json::json;

use crate::fleet_routes::require_auth;
use crate::fleet_transfer::{MAX_TRANSFER_BYTES, receive_workspace_file_handler};
use crate::mcp_ops::{HumanOpResponse, sanitize_human_op_response};
use crate::server::RouterState;

/// Sub-router mounted under `/api/fleet` and `/acp/api/fleet` for human ops & workspace transfer.
pub(crate) fn ops_and_transfer_routes() -> Router<RouterState> {
    let ops = Router::new()
        .route("/ops/pending", get(list_pending_ops_handler))
        .route("/ops/{id}/respond", post(respond_pending_op_handler));

    let transfer = Router::new()
        .route("/workspace/receive", post(receive_workspace_file_handler))
        .layer(DefaultBodyLimit::max(MAX_TRANSFER_BYTES));

    ops.merge(transfer)
}

async fn list_pending_ops_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = require_auth(&state, &headers, &query) {
        return err.into_response();
    }
    let pending = state.pending_ops.list_pending();
    Json(json!({ "pending": pending })).into_response()
}

async fn respond_pending_op_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    Json(payload): Json<HumanOpResponse>,
) -> impl IntoResponse {
    if let Err(err) = require_auth(&state, &headers, &query) {
        return err.into_response();
    }
    let sanitized = match sanitize_human_op_response(payload) {
        Ok(r) => r,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))).into_response();
        }
    };
    match state.pending_ops.resolve(id.trim(), sanitized) {
        Ok(resolved) => {
            let frame = json!({
                "jsonrpc": "2.0",
                "method": "redstart/phone_action",
                "params": {
                    "action": "human_op_resolved",
                    "id": resolved.id
                }
            });
            let _ = state.phone_action_tx.send(frame.to_string());
            Json(json!({ "ok": true, "id": resolved.id })).into_response()
        }
        Err(msg) => (StatusCode::NOT_FOUND, Json(json!({"error": msg}))).into_response(),
    }
}
