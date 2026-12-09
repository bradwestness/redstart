//! Authenticated HTTP routes for durable awakeables (`/api/runs/waits/*`) and
//! event webhooks (`/api/runs/events/{*topic}`).

use std::collections::HashMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::fleet_routes::require_auth;
use crate::run_coord::RunActionError;
use crate::run_routes::run_error_response;
use crate::run_waits_store::list_durable_waits;
use crate::run_waits_types::{DurableHumanResponse, MAX_LIST_WAITS, WaitKind, WaitStatus};
use crate::server::RouterState;

const WAIT_JSON_LIMIT: usize = 64 * 1024;

/// Returns sub-router mounted under `/api/runs` and `/acp/api/runs`.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/waits", get(list_waits_handler))
        .route("/waits/{wait_id}/respond", post(respond_wait_handler))
        .route("/waits/{wait_id}/wake", post(wake_wait_handler))
        .route("/waits/{wait_id}/cancel", post(cancel_wait_handler))
        .route("/events/{*topic}", post(publish_event_handler))
        .layer(DefaultBodyLimit::max(WAIT_JSON_LIMIT))
}

async fn list_waits_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return run_error_response(RunActionError::Unavailable(
            "database unavailable".to_owned(),
        ));
    };
    let status = match query.get("status").map(String::as_str) {
        Some(raw) if !raw.trim().is_empty() => match WaitStatus::parse(raw) {
            Ok(st) => Some(st),
            Err(err) => return run_error_response(RunActionError::BadRequest(err.to_string())),
        },
        _ => None,
    };
    let kind = match query.get("kind").map(String::as_str) {
        Some(raw) if !raw.trim().is_empty() => match WaitKind::parse(raw) {
            Ok(k) => Some(k),
            Err(err) => return run_error_response(RunActionError::BadRequest(err.to_string())),
        },
        _ => None,
    };
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(MAX_LIST_WAITS);
    match list_durable_waits(db.pool(), status, kind, limit).await {
        Ok(waits) => Json(json!({ "waits": waits })).into_response(),
        Err(err) => run_error_response(RunActionError::Internal(err.to_string())),
    }
}

async fn respond_wait_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(wait_id): AxumPath<String>,
    Json(req): Json<DurableHumanResponse>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match state.waits.respond_human_wait(&wait_id, req).await {
        Ok((wait, run)) => Json(json!({ "ok": true, "wait": wait, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn wake_wait_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(wait_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match state.waits.wake_wait_early(&wait_id).await {
        Ok((wait, run)) => Json(json!({ "ok": true, "wait": wait, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn cancel_wait_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(wait_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match state.waits.cancel_wait(&wait_id, "Cancelled by user").await {
        Ok((wait, run)) => Json(json!({ "ok": true, "wait": wait, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn publish_event_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(topic): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let payload: Option<Value> = if body.is_empty() {
        None
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(v) => Some(v),
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "event webhook body must be valid JSON" })),
                )
                    .into_response();
            }
        }
    };
    match state.waits.publish_event(&topic, payload, "webhook").await {
        Ok(res) => Json(json!({
            "ok": true,
            "topic": res.topic,
            "woken_count": res.woken_count,
            "run_ids": res.run_ids
        }))
        .into_response(),
        Err(err) => run_error_response(err),
    }
}
