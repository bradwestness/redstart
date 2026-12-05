use std::collections::HashMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::warn;

use crate::prompt_queue_store::{
    EnqueuePromptInput, build_queue_label, enqueue_prompt, list_queued_prompts, take_queued_prompt,
};
use crate::server::{RouterState, is_authorized};

const MAX_QUEUE_BODY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct EnqueueRequest {
    session_id: String,
    #[serde(default)]
    agent_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    blocks: Vec<Value>,
    #[serde(default)]
    display_label: String,
    #[serde(default)]
    attachment_count: i64,
}

/// Builds the Axum sub-router for host-side `SQLite` prompt queue APIs.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/api/queue",
            get(list_queue_handler)
                .post(enqueue_handler)
                .layer(DefaultBodyLimit::max(MAX_QUEUE_BODY_BYTES)),
        )
        .route(
            "/acp/api/queue",
            get(list_queue_handler)
                .post(enqueue_handler)
                .layer(DefaultBodyLimit::max(MAX_QUEUE_BODY_BYTES)),
        )
        .route("/api/queue/{id}", delete(delete_queue_handler))
        .route("/acp/api/queue/{id}", delete(delete_queue_handler))
        .route("/api/queue/{id}/send-now", post(send_now_handler))
        .route("/acp/api/queue/{id}/send-now", post(send_now_handler))
}

async fn list_queue_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let sid = query.get("session_id").map(String::as_str);
    match list_queued_prompts(db.pool(), sid).await {
        Ok(items) => Json(items).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed listing queued prompts");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn enqueue_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(req) = serde_json::from_slice::<EnqueueRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    let sid = req.session_id.trim();
    if sid.is_empty() || (req.text.trim().is_empty() && req.blocks.is_empty()) {
        return (
            StatusCode::BAD_REQUEST,
            "session_id and text/blocks required",
        )
            .into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let blocks_json = serde_json::to_string(&req.blocks).unwrap_or_else(|_| "[]".to_owned());
    let label = build_queue_label(&req.display_label, &req.text, req.attachment_count);
    let input = EnqueuePromptInput {
        session_id: sid,
        agent_id: &req.agent_id,
        cwd: &req.cwd,
        text: &req.text,
        blocks_json: &blocks_json,
        display_label: &label,
        attachment_count: req.attachment_count,
    };
    match enqueue_prompt(db.pool(), &input).await {
        Ok(rec) => {
            state
                .prompt_queue
                .broadcast_queue_update_with_db(db, sid)
                .await;
            state.prompt_queue.notify_change();
            Json(rec).into_response()
        }
        Err(err) => {
            warn!(error = %err, "Failed enqueueing prompt");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn delete_queue_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match take_queued_prompt(db.pool(), &id).await {
        Ok(Some(rec)) => {
            state
                .prompt_queue
                .broadcast_queue_update_with_db(db, &rec.session_id)
                .await;
            Json(rec).into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            warn!(error = %err, "Failed deleting queued prompt");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn send_now_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match take_queued_prompt(db.pool(), &id).await {
        Ok(Some(rec)) => {
            let sid = rec.session_id.clone();
            state
                .prompt_queue
                .broadcast_queue_update_with_db(db, &sid)
                .await;
            state.prompt_queue.spawn_send_now(db.clone(), rec);
            (
                StatusCode::ACCEPTED,
                Json(json!({ "status": "accepted", "id": id, "session_id": sid })),
            )
                .into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            warn!(error = %err, "Failed dispatching queued prompt immediately");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}
