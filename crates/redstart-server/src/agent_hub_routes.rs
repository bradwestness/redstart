//! Axum HTTP JSON & HTMX partial endpoints for the Visual Session Tree & Live DAG Agent Hub.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use redstart_protocol::agent_hub::{AgentHubFilter, sanitize_hub_text};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::warn;

use crate::agent_hub::{cancel_session_if_needed, persist_fork_metadata, resolve_fork_agent};
use crate::auth::{CapabilitySet, RequestAuth};
use crate::fleet_agent_hub::{
    AgentHubScope, HubRunActionRequest, collect_fleet_agent_hub_snapshot, effective_fleet_hop,
    hub_run_action_handler, maybe_forward_hub_post,
};
use crate::fleet_aggregate::effective_self_identity;
use crate::prompt_queue_drain_guard::try_track_drain_dispatch;
use crate::prompt_queue_store::{
    EnqueueError, EnqueuePromptInput, MAX_QUEUED_GLOBAL, MAX_QUEUED_PER_SESSION, build_queue_label,
    enqueue_prompt_bounded,
};
use crate::run_recovery::RunActionError;
use crate::run_routes::run_error_response;
use crate::run_store::get_active_run_for_session;
use crate::scheduler_rpc::{SessionLoadPolicy, prepare_agent_session};
use crate::server::RouterState;
use crate::session_create::resolve_session_create_cwd;
use crate::web_agent_hub_partial::render_agent_hub_partial;

const AGENT_HUB_BODY_LIMIT: usize = 32 * 1024;
const MAX_STEER_TEXT_BYTES: usize = 16 * 1024;
static FORK_SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

fn json_err(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

#[derive(Debug, Deserialize, Serialize)]
struct ForkSessionRequest {
    session_id: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct SteerSessionRequest {
    session_id: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_id: Option<String>,
}

#[allow(clippy::struct_field_names)]
#[derive(Debug, Deserialize, Serialize)]
struct CancelTargetRequest {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_id: Option<String>,
}

/// Returns Axum routes for `/api/agent-hub*` and `/partials/agent-hub` (mirrored under `/acp`).
pub(crate) fn routes() -> Router<RouterState> {
    let api = Router::new()
        .route("/", get(get_agent_hub_handler))
        .route("/fork", post(fork_session_handler))
        .route("/steer", post(steer_session_handler))
        .route("/cancel", post(cancel_target_handler))
        .route("/run-action", post(post_hub_run_action_handler))
        .layer(DefaultBodyLimit::max(AGENT_HUB_BODY_LIMIT));

    Router::new()
        .nest("/api/agent-hub", api.clone())
        .nest("/acp/api/agent-hub", api)
        .route("/partials/agent-hub", get(agent_hub_partial_handler))
        .route("/acp/partials/agent-hub", get(agent_hub_partial_handler))
}

async fn load_hub_snapshot_for_request(
    state: &RouterState,
    auth: &crate::auth::AuthPrincipal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Result<
    (
        redstart_protocol::agent_hub::AgentHubSnapshot,
        AgentHubFilter,
        AgentHubScope,
    ),
    axum::response::Response,
> {
    let filter = AgentHubFilter::parse_lossy(query.get("filter").map(String::as_str));
    let scope = AgentHubScope::parse_lossy(query.get("scope").map(String::as_str));
    let hop = effective_fleet_hop(headers, query);
    let required = if scope == AgentHubScope::All && hop == 0 {
        CapabilitySet::SESSIONS.union(CapabilitySet::FLEET_READ)
    } else {
        CapabilitySet::SESSIONS
    };
    if let Err(err) = auth.require_json(required) {
        return Err(err.into_response());
    }
    let cwd = query
        .get("cwd")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let snap = collect_fleet_agent_hub_snapshot(state, filter, cwd, scope, hop).await;
    Ok((snap, filter, scope))
}

async fn get_agent_hub_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    match load_hub_snapshot_for_request(&state, &auth, &headers, &query).await {
        Ok((snap, _, _)) => Json(snap).into_response(),
        Err(resp) => resp,
    }
}

async fn agent_hub_partial_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let (snap, filter, scope) =
        match load_hub_snapshot_for_request(&state, &auth, &headers, &query).await {
            Ok(res) => res,
            Err(resp) => return resp,
        };
    let active_sid = query
        .get("session_id")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let self_host_id = effective_self_identity(&state).host_id;
    render_agent_hub_partial(&snap, filter, scope.as_str(), &self_host_id, active_sid)
        .into_response()
}

async fn post_hub_run_action_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<HubRunActionRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    hub_run_action_handler(&state, &auth, &headers, &query, &req).await
}

async fn fork_session_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(mut req): Json<ForkSessionRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let target_host = req.host_id.take();
    if let Some(resp) = maybe_forward_hub_post(
        &state,
        &auth,
        &headers,
        &query,
        target_host.as_deref(),
        "/api/agent-hub/fork",
        &req,
    )
    .await
    {
        return resp;
    }
    execute_local_fork(&state, &req).await
}

async fn execute_local_fork(
    state: &RouterState,
    req: &ForkSessionRequest,
) -> axum::response::Response {
    let parent_sid = req.session_id.trim();
    if parent_sid.is_empty() || parent_sid.len() > 128 {
        return json_err(StatusCode::BAD_REQUEST, "valid session_id is required");
    }
    let db_meta = if let Some(db) = state.db().await {
        db.list_meta()
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|m| m.session_id == parent_sid))
    } else {
        None
    };

    let fallback_cwd = std::env::current_dir()
        .ok()
        .map_or_else(|| "/".to_owned(), |p| p.to_string_lossy().into_owned());
    let requested_cwd = req
        .cwd
        .as_deref()
        .or_else(|| db_meta.as_ref().and_then(|m| m.cwd.as_deref()));
    let cwd = match resolve_session_create_cwd(requested_cwd, &fallback_cwd) {
        Ok(c) => c,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };

    let (agent_id, agent_handle) = match resolve_fork_agent(
        state,
        req.agent_id.as_deref(),
        db_meta.as_ref().and_then(|m| m.agent_id.as_deref()),
    ) {
        Ok(resolved) => resolved,
        Err((status, msg)) => return json_err(status, msg),
    };

    let seq = FORK_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let prefix = format!("rs-launch-fork-{seq}");
    let prepared = match prepare_agent_session(
        &agent_handle,
        None,
        &cwd,
        &prefix,
        SessionLoadPolicy::RequireExisting,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            return json_err(
                StatusCode::BAD_GATEWAY,
                format!("failed forking session: {err}"),
            );
        }
    };
    agent_handle.note_user_session_created(&prepared.session_id);

    let title = req
        .title
        .as_deref()
        .and_then(|t| sanitize_hub_text(t, 120))
        .unwrap_or_else(|| {
            let base = db_meta
                .as_ref()
                .and_then(|m| m.title.as_deref())
                .and_then(|t| sanitize_hub_text(t, 96))
                .unwrap_or_else(|| parent_sid.chars().take(12).collect());
            format!("Fork of {base}")
        });
    persist_fork_metadata(
        state,
        &prepared.session_id,
        parent_sid,
        &agent_id,
        &cwd,
        &title,
    )
    .await;
    Json(json!({
        "ok": true,
        "session_id": prepared.session_id,
        "parent_session_id": parent_sid,
        "agent_id": agent_id,
        "cwd": cwd,
        "title": title,
    }))
    .into_response()
}

async fn steer_session_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(mut req): Json<SteerSessionRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let target_host = req.host_id.take();
    if let Some(resp) = maybe_forward_hub_post(
        &state,
        &auth,
        &headers,
        &query,
        target_host.as_deref(),
        "/api/agent-hub/steer",
        &req,
    )
    .await
    {
        return resp;
    }
    execute_local_steer(&state, &req).await
}

async fn execute_local_steer(
    state: &RouterState,
    req: &SteerSessionRequest,
) -> axum::response::Response {
    let sid = req.session_id.trim();
    let text = req.text.trim();
    if sid.is_empty() || sid.len() > 128 || text.is_empty() || text.len() > MAX_STEER_TEXT_BYTES {
        return json_err(
            StatusCode::BAD_REQUEST,
            "session_id and non-empty text (<= 16 KiB) required",
        );
    }
    let Some(db) = state.db().await else {
        return json_err(StatusCode::SERVICE_UNAVAILABLE, "database unavailable");
    };
    let agent_id = req
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || state.app.registry.list_agents().default,
            ToOwned::to_owned,
        );
    let cwd = req.cwd.as_deref().map_or("", str::trim);
    let label = build_queue_label("", text, 0);
    let input = EnqueuePromptInput {
        session_id: sid,
        agent_id: &agent_id,
        cwd,
        text,
        blocks_json: "[]",
        display_label: &label,
        attachment_count: 0,
    };
    let rec =
        match enqueue_prompt_bounded(db.pool(), &input, MAX_QUEUED_PER_SESSION, MAX_QUEUED_GLOBAL)
            .await
        {
            Ok(rec) => rec,
            Err(EnqueueError::SessionLimitReached | EnqueueError::GlobalLimitReached) => {
                return json_err(StatusCode::TOO_MANY_REQUESTS, "Prompt queue limit reached");
            }
            Err(EnqueueError::PayloadTooLarge) => {
                return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Prompt payload too large");
            }
            Err(EnqueueError::Db(err)) => {
                warn!(error = %err, "Failed enqueueing agent-hub steer prompt");
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "database error");
            }
        };

    let mut mode = "queued";
    if let Some(inflight) = try_track_drain_dispatch() {
        let taken = crate::prompt_queue_store::take_queued_prompt(db.pool(), &rec.id)
            .await
            .ok()
            .flatten();
        if let Some(item) = taken {
            if state
                .prompt_queue
                .spawn_send_now(db.clone(), item.clone(), inflight)
                .is_ok()
            {
                mode = "steered";
            } else {
                let _ = crate::prompt_queue_store::requeue_prompt(db.pool(), &item).await;
            }
        }
    }
    state
        .prompt_queue
        .broadcast_queue_update_with_db(db, sid)
        .await;
    state.prompt_queue.notify_change();
    Json(json!({ "ok": true, "mode": mode, "queue_id": rec.id })).into_response()
}

async fn cancel_target_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(mut req): Json<CancelTargetRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let target_host = req.host_id.take();
    if let Some(resp) = maybe_forward_hub_post(
        &state,
        &auth,
        &headers,
        &query,
        target_host.as_deref(),
        "/api/agent-hub/cancel",
        &req,
    )
    .await
    {
        return resp;
    }
    let run_id = req
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let session_id = req
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if run_id.is_none() && session_id.is_none() {
        return json_err(StatusCode::BAD_REQUEST, "run_id or session_id is required");
    }
    let mut cancelled_run = false;
    let mut already_cancelled_sid: Option<String> = None;
    let mut deferred_run_err: Option<RunActionError> = None;
    if let Some(rid) = run_id {
        match state.runs.cancel_run_detailed(rid).await {
            Ok((run, sent_cancel)) => {
                cancelled_run = true;
                if sent_cancel {
                    already_cancelled_sid = Some(run.session_id);
                }
            }
            Err(err @ (RunActionError::Conflict(_) | RunActionError::NotFound(_)))
                if session_id.is_some() =>
            {
                deferred_run_err = Some(err);
            }
            Err(err) => return run_error_response(err),
        }
    }
    let mut cancelled_session = false;
    if let Some(sid) = session_id {
        if deferred_run_err.is_some()
            && let Some(db) = state.db().await
            && let Ok(Some(newer)) = get_active_run_for_session(db.pool(), sid).await
            && Some(newer.run_id.as_str()) != run_id
            && let Ok((run, sent_cancel)) = state.runs.cancel_run_detailed(&newer.run_id).await
        {
            cancelled_run = true;
            if sent_cancel {
                already_cancelled_sid = Some(run.session_id);
            }
        }
        cancelled_session = cancel_session_if_needed(
            &state,
            sid,
            req.agent_id.as_deref(),
            already_cancelled_sid.as_deref(),
            deferred_run_err.is_some() && !cancelled_run,
        )
        .await;
    }
    if !cancelled_run
        && !cancelled_session
        && let Some(err) = deferred_run_err
    {
        return run_error_response(err);
    }
    Json(json!({
        "ok": true,
        "cancelled_run": cancelled_run,
        "cancelled_session": cancelled_session,
    }))
    .into_response()
}
