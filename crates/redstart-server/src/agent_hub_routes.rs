//! Axum HTTP JSON & HTMX partial endpoints for the Visual Session Tree & Live DAG Agent Hub.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use redstart_protocol::agent_hub::{AgentHubFilter, sanitize_hub_text};
use serde::Deserialize;
use serde_json::json;
use tracing::warn;

use crate::agent_hub::collect_agent_hub_snapshot;
use crate::auth::{CapabilitySet, RequestAuth};
use crate::db_session_lineage::record_session_lineage;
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

#[derive(Debug, Deserialize)]
struct ForkSessionRequest {
    session_id: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SteerSessionRequest {
    session_id: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    text: String,
}

#[allow(clippy::struct_field_names)]
#[derive(Debug, Deserialize)]
struct CancelTargetRequest {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
}

/// Returns Axum routes for `/api/agent-hub*` and `/partials/agent-hub` (mirrored under `/acp`).
pub(crate) fn routes() -> Router<RouterState> {
    let api = Router::new()
        .route("/", get(get_agent_hub_handler))
        .route("/fork", post(fork_session_handler))
        .route("/steer", post(steer_session_handler))
        .route("/cancel", post(cancel_target_handler))
        .layer(DefaultBodyLimit::max(AGENT_HUB_BODY_LIMIT));

    Router::new()
        .nest("/api/agent-hub", api.clone())
        .nest("/acp/api/agent-hub", api)
        .route("/partials/agent-hub", get(agent_hub_partial_handler))
        .route("/acp/partials/agent-hub", get(agent_hub_partial_handler))
}

async fn get_agent_hub_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let filter = AgentHubFilter::parse_lossy(query.get("filter").map(String::as_str));
    let cwd = query
        .get("cwd")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let snap = collect_agent_hub_snapshot(&state, filter, cwd).await;
    Json(snap).into_response()
}

async fn agent_hub_partial_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let filter = AgentHubFilter::parse_lossy(query.get("filter").map(String::as_str));
    let cwd = query
        .get("cwd")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let active_sid = query
        .get("session_id")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let snap = collect_agent_hub_snapshot(&state, filter, cwd).await;
    render_agent_hub_partial(&snap, filter, active_sid).into_response()
}

fn resolve_fork_agent(
    state: &RouterState,
    req_agent: Option<&str>,
    meta_agent: Option<&str>,
) -> Result<(String, crate::agent::AgentHandle), (StatusCode, String)> {
    let catalog = state.app.registry.list_agents();
    let requested = req_agent
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(meta_agent);
    if let Some(id) = requested {
        let handle = state
            .app
            .registry
            .get_or_spawn(id)
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Unknown ACP agent `{id}`")))?;
        Ok((id.to_owned(), handle))
    } else {
        let handle = state.app.registry.try_default_agent().ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Default ACP agent is unavailable".to_owned(),
            )
        })?;
        Ok((catalog.default, handle))
    }
}

async fn fork_session_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<ForkSessionRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let parent_sid = req.session_id.trim();
    if parent_sid.is_empty() || parent_sid.len() > 128 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "valid session_id is required" })),
        )
            .into_response();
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
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    };

    let (agent_id, agent_handle) = match resolve_fork_agent(
        &state,
        req.agent_id.as_deref(),
        db_meta.as_ref().and_then(|m| m.agent_id.as_deref()),
    ) {
        Ok(resolved) => resolved,
        Err((status, msg)) => return (status, Json(json!({ "error": msg }))).into_response(),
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
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("failed forking session: {err}") })),
            )
                .into_response();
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
        &state,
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

async fn persist_fork_metadata(
    state: &RouterState,
    session_id: &str,
    parent_sid: &str,
    agent_id: &str,
    cwd: &str,
    title: &str,
) {
    if let Some(db) = state.db().await {
        if let Err(err) = db
            .upsert_meta(session_id, None, None, Some(title), Some(cwd))
            .await
        {
            warn!(session_id = %session_id, error = %err, "Failed saving forked session metadata");
        }
        let _ = db.record_session_agent(session_id, agent_id).await;
        if let Err(err) = record_session_lineage(db.pool(), session_id, parent_sid, "fork").await {
            warn!(session_id = %session_id, error = %err, "Failed persisting session lineage edge");
        }
    }
    crate::catalog_rev::bump_and_broadcast_session_created(
        state.app.registry.catalog_rev(),
        &state.phone_action_tx,
        agent_id,
        session_id,
        Some(cwd),
        Some(title),
    );
}

async fn steer_session_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<SteerSessionRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
    }
    let sid = req.session_id.trim();
    let text = req.text.trim();
    if sid.is_empty() || sid.len() > 128 || text.is_empty() || text.len() > MAX_STEER_TEXT_BYTES {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_id and non-empty text (<= 16 KiB) required" })),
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
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({ "error": "Prompt queue limit reached" })),
                )
                    .into_response();
            }
            Err(EnqueueError::PayloadTooLarge) => {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(json!({ "error": "Prompt payload too large" })),
                )
                    .into_response();
            }
            Err(EnqueueError::Db(err)) => {
                warn!(error = %err, "Failed enqueueing agent-hub steer prompt");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "database error" })),
                )
                    .into_response();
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
    Json(req): Json<CancelTargetRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::SESSIONS) {
        return err.into_response();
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
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "run_id or session_id is required" })),
        )
            .into_response();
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

async fn cancel_session_if_needed(
    state: &RouterState,
    sid: &str,
    explicit_agent: Option<&str>,
    already_cancelled_sid: Option<&str>,
    require_active_turn: bool,
) -> bool {
    if already_cancelled_sid == Some(sid) {
        return true;
    }
    let active_agent = state
        .app
        .registry
        .active_turns()
        .into_iter()
        .find(|t| t.session_id == sid)
        .map(|t| t.agent_id);
    if require_active_turn && active_agent.is_none() {
        return false;
    }
    let handle = match explicit_agent.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => state.app.registry.get_running(id),
        None => active_agent
            .as_deref()
            .and_then(|id| state.app.registry.get_running(id))
            .or_else(|| state.app.registry.try_default_agent()),
    };
    let Some(agent) = handle else {
        return false;
    };
    let preempt_gen = agent.preempt_session(sid);
    agent.send_cancel_if_preempt_gen(sid, preempt_gen).await
}
