use std::collections::HashMap;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;

use crate::fleet_routes::require_auth;
use crate::run_coord::{RunActionError, StartDurableRunRequest};
use crate::run_store::{
    MAX_LIST_RUNS, RecoveryPolicy, RunStatus, get_agent_run, list_agent_runs, list_run_steps,
};
use crate::server::RouterState;

const RUN_JSON_LIMIT: usize = 64 * 1024;

#[derive(Debug, Deserialize)]
struct UpdatePolicyRequest {
    recovery_policy: String,
}

/// Returns Axum JSON API routes for `/api/runs/*` (mirrored under `/acp/api/runs/*`).
pub(crate) fn routes() -> Router<RouterState> {
    let api = Router::new()
        .route("/", get(list_runs_handler))
        .route("/start", post(start_run_handler))
        .route("/{run_id}", get(get_run_handler))
        .route("/{run_id}/resume", post(resume_run_handler))
        .route("/{run_id}/rewind-retry", post(rewind_retry_run_handler))
        .route("/{run_id}/cancel", post(cancel_run_handler))
        .route("/{run_id}/policy", post(update_policy_handler))
        .merge(crate::run_waits_routes::routes())
        .merge(crate::run_dag_routes::routes())
        .layer(DefaultBodyLimit::max(RUN_JSON_LIMIT));

    Router::new()
        .nest("/api/runs", api.clone())
        .nest("/acp/api/runs", api)
}

pub(crate) fn run_error_response(err: RunActionError) -> axum::response::Response {
    let (status, msg) = match err {
        RunActionError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
        RunActionError::NotFound(m) => (StatusCode::NOT_FOUND, m),
        RunActionError::Conflict(m) => (StatusCode::CONFLICT, m),
        RunActionError::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
        RunActionError::Internal(m) => (StatusCode::INTERNAL_SERVER_ERROR, m),
    };
    (status, Json(json!({ "error": msg }))).into_response()
}

async fn list_runs_handler(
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
        Some(raw) if !raw.trim().is_empty() => match RunStatus::parse(raw) {
            Ok(st) => Some(st),
            Err(err) => return run_error_response(RunActionError::BadRequest(err.to_string())),
        },
        _ => None,
    };
    let session_id = query.get("session_id").map(String::as_str);
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(MAX_LIST_RUNS);
    match list_agent_runs(db.pool(), status, session_id, limit).await {
        Ok(runs) => Json(json!({ "runs": runs })).into_response(),
        Err(err) => run_error_response(RunActionError::Internal(err.to_string())),
    }
}

async fn start_run_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<StartDurableRunRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let default_cwd = state
        .app
        .registry
        .default_cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    match state.runs.start_background_run(&req, &default_cwd).await {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn get_run_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return run_error_response(RunActionError::Unavailable(
            "database unavailable".to_owned(),
        ));
    };
    let run = match get_agent_run(db.pool(), &run_id).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return run_error_response(RunActionError::NotFound(format!(
                "run `{run_id}` not found"
            )));
        }
        Err(err) => return run_error_response(RunActionError::BadRequest(err.to_string())),
    };
    let steps = list_run_steps(db.pool(), &run.run_id)
        .await
        .unwrap_or_default();
    Json(json!({ "run": run, "steps": steps })).into_response()
}

async fn resume_run_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match state.runs.resume_run(&run_id).await {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn rewind_retry_run_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match state.runs.rewind_and_retry_run(&run_id).await {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn cancel_run_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match state.runs.cancel_run(&run_id).await {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn update_policy_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(run_id): AxumPath<String>,
    Json(req): Json<UpdatePolicyRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let policy = match RecoveryPolicy::parse(&req.recovery_policy) {
        Ok(p) => p,
        Err(err) => return run_error_response(RunActionError::BadRequest(err.to_string())),
    };
    match state.runs.update_policy(&run_id, policy).await {
        Ok(()) => Json(json!({ "ok": true, "recovery_policy": policy.as_str() })).into_response(),
        Err(err) => run_error_response(err),
    }
}
