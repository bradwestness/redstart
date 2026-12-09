use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;

use crate::attention_resolve::{
    AttentionResolveError, ResolveElicitationInput, ResolvePermissionInput,
    resolve_attention_elicitation, resolve_attention_permission,
};
use crate::fleet_aggregate::{
    collect_fleet_inbox, collect_fleet_schedules, collect_fleet_search, effective_self_identity,
};
use crate::fleet_client::{
    encode_uri_segment, fetch_peer_schedules, mark_peer_read, peer_post_json,
    resolve_peer_elicitation, resolve_peer_permission, run_peer_schedule, upsert_peer_schedule,
};
use crate::fleet_inbox_waits::{FleetWaitActionRequest, resolve_fleet_wait};
use crate::fleet_routes::{is_self_target, require_auth, resolve_target_peer};
use crate::run_coord::RunActionError;
use crate::run_types::validate_run_id;
use crate::scheduler_cron::CronSchedule;
use crate::server::RouterState;

#[derive(Debug, Deserialize)]
struct FleetPermissionRequest {
    host_id: String,
    #[serde(flatten)]
    input: ResolvePermissionInput,
}

#[derive(Debug, Deserialize)]
struct FleetElicitationRequest {
    host_id: String,
    #[serde(flatten)]
    input: ResolveElicitationInput,
}

#[derive(Debug, Deserialize)]
struct FleetReadRequest {
    host_id: String,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FleetRunActionRequest {
    host_id: String,
    run_id: String,
    action: String,
}

#[derive(Debug, Deserialize)]
struct FleetScheduleToggleRequest {
    enabled: bool,
}

pub(crate) fn inbox_and_schedule_routes() -> Router<RouterState> {
    Router::new()
        .route("/inbox", get(fleet_inbox_handler))
        .route("/inbox/permission", post(fleet_permission_handler))
        .route("/inbox/elicitation", post(fleet_elicitation_handler))
        .route("/inbox/read", post(fleet_read_handler))
        .route("/inbox/run", post(fleet_run_action_handler))
        .route("/inbox/wait", post(fleet_wait_action_handler))
        .route("/schedules", get(fleet_schedules_handler))
        .route(
            "/schedules/{host_id}/{id}/run",
            post(fleet_schedule_run_handler),
        )
        .route(
            "/schedules/{host_id}/{id}/toggle",
            post(fleet_schedule_toggle_handler),
        )
        .route("/search", get(fleet_search_handler))
}

async fn fleet_inbox_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    Json(collect_fleet_inbox(&state).await).into_response()
}

async fn fleet_permission_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<FleetPermissionRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    if is_self_target(&state, &req.host_id) {
        return match resolve_attention_permission(&state, &req.input).await {
            Ok(()) => Json(json!({"ok": true})).into_response(),
            Err(err) => map_resolve_error(err),
        };
    }
    let peer = match resolve_target_peer(&state, &req.host_id).await {
        Ok(p) => p,
        Err(resp) => return resp.into_response(),
    };
    let self_id = effective_self_identity(&state).host_id;
    match resolve_peer_permission(&peer, &req.input, Some(&self_id)).await {
        Ok(val) => Json(val).into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn fleet_elicitation_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<FleetElicitationRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    if is_self_target(&state, &req.host_id) {
        return match resolve_attention_elicitation(&state, &req.input).await {
            Ok(()) => Json(json!({"ok": true})).into_response(),
            Err(err) => map_resolve_error(err),
        };
    }
    let peer = match resolve_target_peer(&state, &req.host_id).await {
        Ok(p) => p,
        Err(resp) => return resp.into_response(),
    };
    let self_id = effective_self_identity(&state).host_id;
    match resolve_peer_elicitation(&peer, &req.input, Some(&self_id)).await {
        Ok(val) => Json(val).into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn fleet_read_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<FleetReadRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    if is_self_target(&state, &req.host_id) {
        let Some(db) = state.db.get() else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "database unavailable"})),
            )
                .into_response();
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let res = match req
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sid) => db.mark_session_read(sid, now_ms).await.map(usize::from),
            None => db
                .mark_all_sessions_read(now_ms)
                .await
                .map(|n| usize::try_from(n).unwrap_or(0)),
        };
        return match res {
            Ok(marked) => {
                let _ = state.phone_action_tx.send(
                    json!({
                        "jsonrpc": "2.0",
                        "method": "redstart/phone_action",
                        "params": { "action": "attention_changed" }
                    })
                    .to_string(),
                );
                Json(json!({"ok": true, "marked": marked})).into_response()
            }
            Err(err) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": err.to_string()})),
            )
                .into_response(),
        };
    }
    let peer = match resolve_target_peer(&state, &req.host_id).await {
        Ok(p) => p,
        Err(resp) => return resp.into_response(),
    };
    let self_id = effective_self_identity(&state).host_id;
    match mark_peer_read(&peer, req.session_id.as_deref(), Some(&self_id)).await {
        Ok(val) => Json(val).into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

pub(crate) async fn resolve_fleet_run(
    state: &RouterState,
    host_id: &str,
    run_id: &str,
    action: &str,
) -> Result<String, (StatusCode, Json<serde_json::Value>)> {
    let clean_id = validate_run_id(run_id).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let clean_action = action.trim().to_ascii_lowercase();
    if !matches!(clean_action.as_str(), "resume" | "rewind-retry" | "cancel") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "action must be resume, rewind-retry, or cancel"})),
        ));
    }
    let verb = match clean_action.as_str() {
        "resume" => "Resumed run",
        "rewind-retry" => "Rewound and retried run",
        _ => "Cancelled interrupted run",
    };
    if is_self_target(state, host_id) {
        let res = match clean_action.as_str() {
            "resume" => state.runs.resume_run(&clean_id).await,
            "rewind-retry" => state.runs.rewind_and_retry_run(&clean_id).await,
            _ => state.runs.cancel_run(&clean_id).await,
        };
        return res.map(|_| format!("{verb}.")).map_err(map_run_error);
    }
    let peer = resolve_target_peer(state, host_id).await?;
    let self_id = effective_self_identity(state).host_id;
    let path = format!("/api/runs/{}/{clean_action}", encode_uri_segment(&clean_id));
    peer_post_json::<serde_json::Value, serde_json::Value>(
        &peer,
        &path,
        &json!({}),
        Some(&self_id),
        None,
    )
    .await
    .map(|_| format!("{verb} on {}.", peer.name))
    .map_err(|err| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": err.to_string()})),
        )
    })
}

async fn fleet_run_action_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<FleetRunActionRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match resolve_fleet_run(&state, &req.host_id, &req.run_id, &req.action).await {
        Ok(msg) => Json(json!({"ok": true, "message": msg})).into_response(),
        Err(resp) => resp.into_response(),
    }
}

async fn fleet_wait_action_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<FleetWaitActionRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match resolve_fleet_wait(&state, &req).await {
        Ok(msg) => Json(json!({"ok": true, "message": msg})).into_response(),
        Err(resp) => resp.into_response(),
    }
}

pub(crate) fn map_run_error(err: RunActionError) -> (StatusCode, Json<serde_json::Value>) {
    match err {
        RunActionError::BadRequest(msg) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        RunActionError::NotFound(msg) => (StatusCode::NOT_FOUND, Json(json!({"error": msg}))),
        RunActionError::Conflict(msg) => (StatusCode::CONFLICT, Json(json!({"error": msg}))),
        RunActionError::Unavailable(msg) => {
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": msg})))
        }
        RunActionError::Internal(msg) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": msg})),
        ),
    }
}

async fn fleet_schedules_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    Json(collect_fleet_schedules(&state).await).into_response()
}

async fn fleet_schedule_run_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath((host_id, id)): AxumPath<(String, String)>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    if is_self_target(&state, &host_id) {
        return match state.scheduler.run_now(&id).await {
            Ok(_task) => Json(json!({"ok": true, "host_id": host_id, "id": id})).into_response(),
            Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
        };
    }
    let peer = match resolve_target_peer(&state, &host_id).await {
        Ok(p) => p,
        Err(resp) => return resp.into_response(),
    };
    let self_id = effective_self_identity(&state).host_id;
    match run_peer_schedule(&peer, &id, Some(&self_id)).await {
        Ok(val) => Json(val).into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

pub(crate) async fn toggle_fleet_schedule(
    state: &RouterState,
    host_id: &str,
    id: &str,
    enabled: bool,
) -> Result<serde_json::Value, (StatusCode, Json<serde_json::Value>)> {
    if is_self_target(state, host_id) {
        let Some(db) = state.db.get() else {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "database unavailable"})),
            ));
        };
        let Ok(Some(task)) = db.get_scheduled_task(id).await else {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({"error": "schedule not found"})),
            ));
        };
        let next_run_at = if enabled {
            CronSchedule::parse(&task.cron_expr)
                .ok()
                .and_then(|c| c.next_after(chrono::Local::now().timestamp()))
        } else {
            None
        };
        let upsert = crate::db_types::UpsertScheduledTask {
            id: task.id,
            name: task.name,
            prompt: task.prompt,
            cron_expr: task.cron_expr,
            agent_id: task.agent_id,
            cwd: task.cwd,
            reuse_session: task.reuse_session,
            enabled,
            next_run_at,
        };
        return match db.upsert_scheduled_task(&upsert).await {
            Ok(updated) => Ok(json!({"ok": true, "schedule": updated})),
            Err(err) => Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": err.to_string()})),
            )),
        };
    }
    let peer = resolve_target_peer(state, host_id).await?;
    let self_id = effective_self_identity(state).host_id;
    let tasks = fetch_peer_schedules(&peer, Some(&self_id))
        .await
        .map_err(|err| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": err.to_string()})),
            )
        })?;
    let Some(task) = tasks.into_iter().find(|t| t.id == id) else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "schedule not found on target host"})),
        ));
    };
    upsert_peer_schedule(&peer, &task, enabled, Some(&self_id))
        .await
        .map_err(|err| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": err.to_string()})),
            )
        })
}

async fn fleet_schedule_toggle_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath((host_id, id)): AxumPath<(String, String)>,
    Json(req): Json<FleetScheduleToggleRequest>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    match toggle_fleet_schedule(&state, &host_id, &id, req.enabled).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp.into_response(),
    }
}

async fn fleet_search_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(resp) = require_auth(&state, &headers, &query) {
        return resp.into_response();
    }
    let q = query.get("q").map_or("", String::as_str);
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(10);
    Json(collect_fleet_search(&state, q, limit).await).into_response()
}

fn map_resolve_error(err: AttentionResolveError) -> axum::response::Response {
    match err {
        AttentionResolveError::BadRequest(msg) => {
            (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))).into_response()
        }
        AttentionResolveError::NotFound(msg) => {
            (StatusCode::NOT_FOUND, Json(json!({"error": msg}))).into_response()
        }
        AttentionResolveError::AlreadyResolved => (
            StatusCode::CONFLICT,
            Json(json!({"error": "already resolved"})),
        )
            .into_response(),
        AttentionResolveError::Transport(msg) => {
            (StatusCode::BAD_GATEWAY, Json(json!({"error": msg}))).into_response()
        }
    }
}
