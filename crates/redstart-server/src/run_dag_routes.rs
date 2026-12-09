//! Axum HTTP API routes for Durable Multi-Agent Run DAG inspection, early wake,
//! and tailnet-authenticated remote child settlement callbacks.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;

use crate::fleet_routes::require_auth;
use crate::run_coord::RunActionError;
use crate::run_dag::{on_child_run_settled, wake_parent_dag_early};
use crate::run_dag_store::list_dag_children;
use crate::run_routes::run_error_response;
use crate::run_types::RunStatus;
use crate::server::RouterState;

#[derive(Debug, Deserialize)]
struct ChildSettledCallback {
    child_id: String,
    status: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    reply_excerpt: Option<String>,
    #[serde(default)]
    blackboard_key: Option<String>,
}

/// Sub-router merged inside `/api/runs` & `/acp/api/runs`.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/{run_id}/children", get(list_children_handler))
        .route("/{run_id}/wake-dag", post(wake_dag_handler))
        .route("/dag/child-settled", post(child_settled_handler))
}

async fn list_children_handler(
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
    match list_dag_children(db.pool(), &run_id).await {
        Ok(children) => {
            Json(json!({ "parent_run_id": run_id, "children": children })).into_response()
        }
        Err(err) => run_error_response(RunActionError::BadRequest(err.to_string())),
    }
}

async fn wake_dag_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match wake_parent_dag_early(&state.runs, &run_id).await {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(err) => run_error_response(err),
    }
}

async fn child_settled_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<ChildSettledCallback>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let Some(db) = state.db().await else {
        return run_error_response(RunActionError::Unavailable(
            "database unavailable".to_owned(),
        ));
    };
    let status = match RunStatus::parse(&req.status) {
        Ok(st @ (RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled)) => st,
        Ok(other) => {
            return run_error_response(RunActionError::BadRequest(format!(
                "child settlement requires terminal status (got `{}`)",
                other.as_str()
            )));
        }
        Err(err) => return run_error_response(RunActionError::BadRequest(err.to_string())),
    };
    let parent_woken = on_child_run_settled(
        &state.runs,
        db,
        req.child_id.trim(),
        status,
        req.summary.as_deref(),
        req.reply_excerpt.as_deref(),
        req.blackboard_key.as_deref(),
    )
    .await;
    Json(json!({
        "ok": true,
        "child_id": req.child_id.trim(),
        "status": status.as_str(),
        "parent_woken": parent_woken
    }))
    .into_response()
}
