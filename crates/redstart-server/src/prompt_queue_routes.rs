use std::collections::HashMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::warn;

use crate::agent_prompt_queue_ext::build_queue_update_frame;
use crate::auth::RequestAuth;
use crate::db::{QueuedPromptRecord, ServerDb};
use crate::prompt_queue_drain_guard::{InflightQueueGuard, try_track_drain_dispatch};
use crate::prompt_queue_store::{
    EnqueueError, EnqueuePromptInput, MAX_QUEUE_SUMMARY_TEXT_CHARS, MAX_QUEUED_GLOBAL,
    MAX_QUEUED_PER_SESSION, build_queue_label, enqueue_prompt_bounded,
    list_queued_prompt_summaries, requeue_prompt, requeue_prompt_bounded, take_queued_prompt,
    truncate_chars,
};
use crate::server::RouterState;
use tokio::sync::broadcast;

const MAX_QUEUE_BODY_BYTES: usize = 17 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum SendNowErrorKind {
    Capacity,
    AgentUnavailable,
}

pub(crate) struct SendNowError {
    kind: SendNowErrorKind,
    _inflight: InflightQueueGuard,
}

impl SendNowError {
    pub(crate) fn capacity(inflight: InflightQueueGuard) -> Self {
        Self {
            kind: SendNowErrorKind::Capacity,
            _inflight: inflight,
        }
    }

    pub(crate) fn agent_unavailable(inflight: InflightQueueGuard) -> Self {
        Self {
            kind: SendNowErrorKind::AgentUnavailable,
            _inflight: inflight,
        }
    }

    pub(crate) fn status_and_message(&self, agent_id: &str) -> (StatusCode, String) {
        match self.kind {
            SendNowErrorKind::Capacity => (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many concurrent steer operations in progress.".to_owned(),
            ),
            SendNowErrorKind::AgentUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Agent {} is unavailable.", agent_id.trim()),
            ),
        }
    }
}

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
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let sid = query.get("session_id").map(String::as_str);
    match list_queued_prompt_summaries(db.pool(), sid).await {
        Ok(items) => Json(items).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed listing queued prompts");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn enqueue_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    body: Bytes,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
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
    match enqueue_prompt_bounded(db.pool(), &input, MAX_QUEUED_PER_SESSION, MAX_QUEUED_GLOBAL).await
    {
        Ok(rec) => {
            state
                .prompt_queue
                .broadcast_queue_update_with_db(db, sid)
                .await;
            state.prompt_queue.notify_change();
            Json(rec).into_response()
        }
        Err(EnqueueError::SessionLimitReached) => (
            StatusCode::TOO_MANY_REQUESTS,
            "Prompt queue limit reached for this session (max 50).",
        )
            .into_response(),
        Err(EnqueueError::GlobalLimitReached) => (
            StatusCode::TOO_MANY_REQUESTS,
            "Global prompt queue limit reached (max 200).",
        )
            .into_response(),
        Err(EnqueueError::PayloadTooLarge) => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "Queued prompt payload exceeds maximum allowed size.",
        )
            .into_response(),
        Err(EnqueueError::Db(err)) => {
            warn!(error = %err, "Failed enqueueing prompt");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn delete_queue_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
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
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(inflight) = try_track_drain_dispatch() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Server is shutting down; queued prompt preserved.",
        )
            .into_response();
    };
    match take_queued_prompt(db.pool(), &id).await {
        Ok(Some(rec)) => {
            let sid = rec.session_id.clone();
            if let Err(err) = state
                .prompt_queue
                .spawn_send_now(db.clone(), rec.clone(), inflight)
            {
                if let Err(db_err) = requeue_prompt(db.pool(), &rec).await {
                    warn!(queue_id = %rec.id, error = %db_err, "Failed requeueing prompt after send-now rejection");
                }
                let (status, msg) = err.status_and_message(&rec.agent_id);
                return (status, msg).into_response();
            }
            state
                .prompt_queue
                .broadcast_queue_update_with_db(db, &sid)
                .await;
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

pub(crate) fn send_queue_phone_action(tx: &broadcast::Sender<String>, params: &Value) {
    let frame = json!({ "jsonrpc": "2.0", "method": "redstart/phone_action", "params": params });
    let _ = tx.send(frame.to_string());
}

pub(crate) async fn broadcast_queue_state(
    tx: &broadcast::Sender<String>,
    db: &ServerDb,
    session_id: &str,
) {
    if let Ok(items) = list_queued_prompt_summaries(db.pool(), Some(session_id)).await {
        let _ = tx.send(build_queue_update_frame(session_id, &items));
    }
    send_queue_phone_action(
        tx,
        &json!({ "action": "refresh_queue", "sessionId": session_id }),
    );
}

pub(crate) fn broadcast_dispatched_turn(tx: &broadcast::Sender<String>, item: &QueuedPromptRecord) {
    let text = truncate_chars(&item.text, MAX_QUEUE_SUMMARY_TEXT_CHARS);
    let attachments = serde_json::from_str::<Vec<Value>>(&item.blocks_json)
        .map_or_default(|blocks| crate::user_attachments::extract_attachments_from_blocks(&blocks));
    let mut payload = serde_json::Map::new();
    payload.insert("action".to_owned(), json!("queued_dispatched"));
    payload.insert("queueId".to_owned(), json!(item.id));
    payload.insert("sessionId".to_owned(), json!(item.session_id));
    payload.insert("text".to_owned(), json!(text));
    payload.insert("displayLabel".to_owned(), json!(item.display_label));
    payload.insert("attachmentCount".to_owned(), json!(item.attachment_count));
    if !attachments.is_empty() {
        payload.insert("attachments".to_owned(), json!(attachments));
    }
    send_queue_phone_action(tx, &Value::Object(payload));
}

pub(crate) fn broadcast_steer_error(
    tx: &broadcast::Sender<String>,
    item: &QueuedPromptRecord,
    error: &str,
) {
    send_queue_phone_action(
        tx,
        &json!({
            "action": "steer_failed", "queueId": item.id, "sessionId": item.session_id, "error": error
        }),
    );
}

pub(crate) async fn persist_requeue_item(
    tx: &broadcast::Sender<String>,
    db: &ServerDb,
    item: &QueuedPromptRecord,
) -> bool {
    if !item.id.starts_with("steer-") {
        return match requeue_prompt(db.pool(), item).await {
            Ok(()) => true,
            Err(err) => {
                warn!(queue_id = %item.id, error = %err, "Failed re-persisting queued prompt");
                false
            }
        };
    }
    match requeue_prompt_bounded(db.pool(), item, MAX_QUEUED_PER_SESSION, MAX_QUEUED_GLOBAL).await {
        Ok(()) => true,
        Err(err) => {
            if let Some(msg) = err.client_message() {
                broadcast_steer_error(tx, item, msg);
            } else {
                warn!(queue_id = %item.id, ?err, "Failed bounded requeue of steer prompt");
            }
            false
        }
    }
}
