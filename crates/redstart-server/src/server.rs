use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{delete, get, post};
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{normalize_inbound_message, try_handle_ping};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::OnceCell;
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, info, warn};

use crate::agent::{AgentHandle, PromptSendError};
use crate::agent_elicitation::inject_client_elicitation_capability;
use crate::agent_list_fanout::{
    collect_cwd_hints_for_agent, execute_session_list_fanout, parse_unscoped_session_list_id,
    plan_session_list_fanout_async,
};
use crate::agent_prompt_queue_ext::{
    QueuePromptIntercept, handle_queue_mode_prompt, parse_queue_mode_prompt,
    try_handle_redstart_queue_rpc,
};
use crate::agent_prompt_retry::{
    ClientLoadTracker, ClientPromptRecoveryCtx, build_prompt_busy_error,
    execute_client_prompt_with_recovery, parse_client_prompt_request, validate_client_rpc_metadata,
};
use crate::db::{ServerDb, UpsertScheduledTask};
use crate::git_graph::{git_commit_diff, git_history_graph};
use crate::mcp::{McpContext, broadcast_client_refresh, generate_schedule_id, handle_mcp_request};
use crate::pairing::{EMBEDDED_FAVICON_PNG, render_branded_svg_qr, render_pair_html};
use crate::prompt_queue::{self, PromptQueueHandle};
use crate::registry::AgentsResponse;
use crate::scheduler::compute_next_run;
pub use crate::server_state::AppState;
pub(crate) use crate::server_state::RouterState;
use crate::server_state::{get_or_init_db, init_router_state};
use crate::web_auth::{csrf_origin_guard, hardened_constant_time_eq, serve_web_ui_with_auth};
use crate::web_routes;
use crate::workspace::{
    git_file_diff, list_workspace_files_with_options, read_workspace_file_with_roots,
};

const WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Deserialize)]
struct UpsertMetaRequest {
    session_id: String,
    pinned: Option<bool>,
    archived: Option<bool>,
    title: Option<String>,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpsertScheduleRequest {
    id: Option<String>,
    name: String,
    prompt: String,
    cron_expr: String,
    agent_id: Option<String>,
    cwd: Option<String>,
    reuse_session: Option<bool>,
    enabled: Option<bool>,
}

/// Builds the Axum router serving WebSocket ACP upgrades, REST/MCP APIs, MASH Web UI, and `/pair`.
pub fn build_router(state: AppState) -> Router {
    build_router_inner(init_router_state(
        state,
        None,
        Some(ServerDb::default_uploads_dir()),
    ))
}

/// Builds the Axum router with explicit Tailscale identity auth configuration and background
/// auto-mesh discovery enabled (used by the live `redstart-server` daemon).
pub fn build_router_with_auth(
    state: AppState,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
) -> Router {
    build_router_inner(crate::server_state::init_router_state_with_auth(
        state,
        None,
        Some(ServerDb::default_uploads_dir()),
        tailscale_auth,
        true,
    ))
}

/// Builds the Axum router backed by an explicit `ServerDb` (e.g., in-memory DB for tests).
pub fn build_router_with_db(state: AppState, db: ServerDb) -> Router {
    build_router_inner(init_router_state(state, Some(db), None))
}

/// Builds the Axum router with explicit `ServerDb` and `TailscaleAuthConfig` (for tests).
pub fn build_router_with_db_and_auth(
    state: AppState,
    db: ServerDb,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
) -> Router {
    build_router_inner(crate::server_state::init_router_state_with_auth(
        state,
        Some(db),
        None,
        tailscale_auth,
        false,
    ))
}

/// Builds the Axum router with explicit `ServerDb` and `TailscaleAuthConfig`, also returning
/// its `MeshRegistry` handle so integration tests can inject verified sibling peers.
pub fn build_router_with_db_auth_and_mesh(
    state: AppState,
    db: ServerDb,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
) -> (Router, crate::mesh_registry::MeshRegistry) {
    let rs = crate::server_state::init_router_state_with_auth(
        state,
        Some(db),
        None,
        tailscale_auth,
        false,
    );
    let mesh = rs.mesh.clone();
    (build_router_inner(rs), mesh)
}

fn workspace_routes(prefix: &str) -> Router<RouterState> {
    Router::new()
        .route(
            &format!("{prefix}/workspace/git"),
            get(workspace_git_handler),
        )
        .route(
            &format!("{prefix}/workspace/history"),
            get(workspace_history_handler),
        )
        .route(
            &format!("{prefix}/workspace/commit"),
            get(workspace_commit_handler),
        )
        .route(
            &format!("{prefix}/workspace/diff"),
            get(workspace_diff_handler),
        )
        .route(
            &format!("{prefix}/workspace/files"),
            get(workspace_files_handler),
        )
        .route(
            &format!("{prefix}/workspace/dirs"),
            get(workspace_dirs_handler),
        )
        .route(
            &format!("{prefix}/workspace/file"),
            get(workspace_file_handler),
        )
        .route(
            &format!("{prefix}/workspace/raw"),
            get(workspace_raw_handler).head(workspace_raw_handler),
        )
        .route(
            &format!("{prefix}/workspace/download"),
            get(workspace_download_handler).head(workspace_download_handler),
        )
}

pub(crate) fn build_router_inner(router_state: RouterState) -> Router {
    Router::new()
        .route("/", get(root_or_ws_handler))
        .route("/ws", get(ws_default_handler))
        .route("/acp", get(acp_root_or_ws_handler))
        .route("/acp/ui", get(web_ui_acp_handler))
        .route("/acp/pair", get(pair_html_handler))
        .route("/acp/pair.svg", get(pair_svg_handler))
        .route("/acp/favicon.ico", get(favicon_handler))
        .route("/acp/agents", get(agents_handler))
        .route(
            "/acp/api/meta",
            get(list_meta_handler).post(upsert_meta_handler),
        )
        .route(
            "/acp/api/state",
            get(get_state_handler).post(update_state_handler),
        )
        .route(
            "/acp/api/uploads",
            post(upload_file_handler).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
        .route("/acp/api/search", get(search_handler))
        .route(
            "/acp/api/schedules",
            get(list_schedules_handler).post(upsert_schedule_handler),
        )
        .route("/acp/api/schedules/{id}", delete(delete_schedule_handler))
        .route("/acp/api/schedules/{id}/run", post(run_schedule_handler))
        .route("/acp/mcp", post(mcp_handler))
        .route("/acp/mcp/ctx/{ctx_token}", post(mcp_ctx_handler))
        .route("/acp/host/stats", get(host_stats_handler))
        .route("/acp/{agent}", get(ws_named_handler))
        .route("/ui", get(web_ui_root_handler))
        .route("/agents", get(agents_handler))
        .route(
            "/api/meta",
            get(list_meta_handler).post(upsert_meta_handler),
        )
        .route(
            "/api/state",
            get(get_state_handler).post(update_state_handler),
        )
        .route(
            "/api/uploads",
            post(upload_file_handler).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
        .route("/api/search", get(search_handler))
        .route(
            "/api/schedules",
            get(list_schedules_handler).post(upsert_schedule_handler),
        )
        .route("/api/schedules/{id}", delete(delete_schedule_handler))
        .route("/api/schedules/{id}/run", post(run_schedule_handler))
        .route("/mcp", post(mcp_handler))
        .route("/mcp/ctx/{ctx_token}", post(mcp_ctx_handler))
        .route("/host/stats", get(host_stats_handler))
        .route("/pair", get(pair_html_handler))
        .route("/pair.svg", get(pair_svg_handler))
        .route("/favicon.ico", get(favicon_handler))
        .route("/{agent}", get(ws_named_handler))
        .merge(workspace_routes("/acp"))
        .merge(workspace_routes(""))
        .merge(web_routes::routes())
        .merge(crate::host_routes::routes())
        .merge(crate::fleet_routes::routes())
        .merge(crate::fleet_teleport::routes())
        .merge(crate::fleet_matrix::routes())
        .merge(crate::remote_tunnel_host::routes())
        .merge(crate::session_handoff::routes())
        .merge(prompt_queue::routes())
        .merge(crate::session_catalog::routes())
        .merge(crate::session_snapshot::routes())
        .merge(crate::render_svg::routes())
        .merge(crate::highlight_routes::routes())
        .merge(crate::git_diff_context::routes())
        .merge(crate::self_update_routes::routes())
        .merge(crate::agent_env::routes())
        .merge(crate::agent_quota_routes::routes())
        .merge(crate::attention_routes::routes())
        .merge(crate::panels_routes::routes())
        .merge(crate::lsp_routes::routes())
        .merge(crate::agent_hub_routes::routes())
        .merge(crate::pty_routes::routes())
        .merge(crate::pty_tab_routes::routes())
        .merge(crate::vdisplay_routes::routes())
        .merge(crate::push_routes::routes())
        .merge(crate::speaker_routes::routes())
        .merge(crate::turn_telemetry_routes::routes())
        .merge(crate::web_attention::routes())
        .merge(crate::host_manifest::routes())
        .layer(axum::middleware::from_fn(csrf_origin_guard))
        .layer(axum::middleware::from_fn_with_state(
            router_state.clone(),
            crate::auth::auth_middleware,
        ))
        .with_state(router_state)
}

async fn web_ui_root_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    serve_web_ui_with_auth(&state, &auth, &headers, &query, "", "/")
}

async fn web_ui_acp_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    serve_web_ui_with_auth(&state, &auth, &headers, &query, "/acp", "/acp/ui")
}

async fn list_meta_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db.list_meta().await {
        Ok(items) => Json(items).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed listing session metadata");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal database error").into_response()
        }
    }
}

async fn upsert_meta_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    body: Bytes,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(req) = serde_json::from_slice::<UpsertMetaRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    if req.session_id.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "session_id must not be empty").into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db
        .upsert_meta(
            &req.session_id,
            req.pinned,
            req.archived,
            req.title.as_deref(),
            req.cwd.as_deref(),
        )
        .await
    {
        Ok(meta) => {
            crate::catalog_rev::bump_and_broadcast_meta_updated(
                state.app.registry.catalog_rev(),
                &state.phone_action_tx,
                None,
                &meta,
            );
            Json(meta).into_response()
        }
        Err(err) => {
            warn!(error = %err, "Failed upserting session metadata");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal database error").into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
#[allow(clippy::struct_field_names)]
struct UpdateStateRequest {
    active_agent_id: Option<String>,
    active_session_id: Option<String>,
    active_cwd: Option<String>,
    busy_send_mode: Option<String>,
}

async fn get_state_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db.get_client_state().await {
        Ok(mut st) => {
            let default_cwd = state
                .app
                .registry
                .try_default_agent()
                .and_then(|a| a.default_cwd());
            st.active_cwd =
                crate::session_cwd::sanitize_existing_cwd(st.active_cwd, default_cwd.as_deref());
            Json(st).into_response()
        }
        Err(err) => {
            warn!(error = %err, "Failed loading client state");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal database error").into_response()
        }
    }
}

async fn update_state_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    body: Bytes,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(req) = serde_json::from_slice::<UpdateStateRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db
        .update_client_state(
            req.active_agent_id.as_deref(),
            req.active_session_id.as_deref(),
            req.active_cwd.as_deref(),
            req.busy_send_mode.as_deref(),
        )
        .await
    {
        Ok(st) => {
            if req.busy_send_mode.is_some() {
                broadcast_client_refresh(&state.phone_action_tx, "refresh_state");
            }
            if let Some((aid, sid)) = crate::agent_auto_close::resolve_state_update_target(
                req.active_agent_id.as_deref(),
                req.active_session_id.as_deref(),
                st.active_agent_id.as_deref(),
            ) && let Some(agent) = state.app.registry.get_running(aid)
            {
                agent.schedule_close_idle_sessions(sid, Some(db.clone()));
            }
            Json(st).into_response()
        }
        Err(err) => {
            warn!(error = %err, "Failed updating client state");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal database error").into_response()
        }
    }
}

async fn search_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let q = query.get("q").map_or_default(String::as_str);
    let limit = query
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(30);
    match db.search(q, limit).await {
        Ok(hits) => Json(hits).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed running FTS5 search");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal search error").into_response()
        }
    }
}

async fn favicon_handler() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/png")], EMBEDDED_FAVICON_PNG)
}

async fn pair_html_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
) -> impl IntoResponse {
    if let Err(code) = auth.require_status(crate::auth::CapabilitySet::ALL) {
        return code.into_response();
    }
    let Some(pairing) = state.app.pairing.as_ref() else {
        return (
            StatusCode::NOT_FOUND,
            "Pairing metadata not configured on this server",
        )
            .into_response();
    };
    match render_pair_html(pairing) {
        Ok(html) => (
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::X_FRAME_OPTIONS, "DENY"),
                (header::REFERRER_POLICY, "no-referrer"),
            ],
            Html(html),
        )
            .into_response(),
        Err(err) => {
            warn!(error = %err, "Failed to render pairing page");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to render pairing page",
            )
                .into_response()
        }
    }
}

async fn pair_svg_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
) -> impl IntoResponse {
    if let Err(code) = auth.require_status(crate::auth::CapabilitySet::ALL) {
        return code.into_response();
    }
    let Some(pairing) = state.app.pairing.as_ref() else {
        return (
            StatusCode::NOT_FOUND,
            "Pairing metadata not configured on this server",
        )
            .into_response();
    };
    match render_branded_svg_qr(&pairing.to_uri_string()) {
        Ok(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            svg,
        )
            .into_response(),
        Err(err) => {
            warn!(error = %err, "Failed to render SVG QR");
            (StatusCode::INTERNAL_SERVER_ERROR, "Failed to render SVG QR").into_response()
        }
    }
}

async fn agents_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let payload: AgentsResponse = state.app.registry.list_agents();
    Json(payload).into_response()
}

async fn mcp_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    handle_mcp_http(&state, &auth, &headers, &query, &body, None).await
}

async fn mcp_ctx_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    AxumPath(ctx_token): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    let Some(corr) = state.ctx_tokens.resolve(&ctx_token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    handle_mcp_http(&state, &auth, &headers, &query, &body, Some(corr)).await
}

async fn handle_mcp_http(
    state: &RouterState,
    auth: &crate::auth::AuthPrincipal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    body: &Bytes,
    correlation: Option<crate::mcp_context_tokens::McpCorrelationContext>,
) -> axum::response::Response {
    // Reject cross-origin browser requests (DNS rebinding / CSRF protection per MCP spec).
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let is_direct_local_agent =
        auth.peer_is_loopback && is_strict_loopback_host(headers) && !has_proxy_headers(headers);
    if !is_direct_local_agent && !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(payload) = serde_json::from_slice::<Value>(body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    if !is_direct_local_agent && !auth.has(crate::auth::CapabilitySet::ALL) {
        let required = crate::auth::required_capability_for_mcp_payload(&payload);
        if !auth.has(required) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let default_cwd = correlation
        .as_ref()
        .map_or_else(|| resolve_query_cwd(query), |c| PathBuf::from(&c.cwd));
    let running_agents = state
        .app
        .registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.running)
        .map(|a| a.label)
        .collect();
    let db = if correlation.is_some() || crate::mcp_fleet::mcp_request_needs_db(&payload) {
        state.db().await
    } else {
        None
    };
    let mcp_ctx = McpContext {
        default_cwd: &default_cwd,
        running_agents,
        phone_action_tx: &state.phone_action_tx,
        db,
        scheduler: Some(&state.scheduler),
        registry: Some(&state.app.registry),
        host_metrics: Some(&state.host_metrics),
        fleet_hop: crate::mcp_fleet::parse_fleet_hop(headers),
        pending_ops: Some(&state.pending_ops),
        waits: Some(&state.waits),
        correlation,
        mesh: Some(&state.mesh),
        lsp: Some(&state.lsp),
        vdisplay: Some(&state.vdisplay),
    };
    match handle_mcp_request(&payload, &mcp_ctx).await {
        Some(resp) => Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

async fn list_schedules_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match db.list_scheduled_tasks().await {
        Ok(items) => Json(items).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed listing scheduled tasks");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn upsert_schedule_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<UpsertScheduleRequest>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let name = req.name.trim();
    let prompt = req.prompt.trim();
    let cron_expr = req.cron_expr.trim();
    if name.is_empty() || prompt.is_empty() || cron_expr.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "name, prompt, and cron_expr are required",
        )
            .into_response();
    }
    let now_secs = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0);
    let next_run = match compute_next_run(cron_expr, now_secs) {
        Ok(ts) => ts,
        Err(msg) => return (StatusCode::BAD_REQUEST, msg).into_response(),
    };
    let enabled = req.enabled.unwrap_or(true);
    let id = req
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(generate_schedule_id, ToOwned::to_owned);
    let cwd = req
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || resolve_query_cwd(&query).to_string_lossy().into_owned(),
            ToOwned::to_owned,
        );
    let agent_id = req
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let input = UpsertScheduledTask {
        id,
        name: name.to_owned(),
        prompt: prompt.to_owned(),
        cron_expr: cron_expr.to_owned(),
        agent_id,
        cwd,
        reuse_session: req.reuse_session.unwrap_or(false),
        enabled,
        next_run_at: if enabled { Some(next_run) } else { None },
    };
    match db.upsert_scheduled_task(&input).await {
        Ok(saved) => {
            broadcast_client_refresh(&state.phone_action_tx, "refresh_schedules");
            Json(saved).into_response()
        }
        Err(err) => {
            warn!(error = %err, "Failed saving scheduled task");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn delete_schedule_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match db.delete_scheduled_task(&id).await {
        Ok(true) => {
            broadcast_client_refresh(&state.phone_action_tx, "refresh_schedules");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            warn!(error = %err, "Failed deleting scheduled task");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn run_schedule_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match state.scheduler.run_now(&id).await {
        Ok(task) => Json(task).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

pub(crate) fn resolve_query_cwd(query: &HashMap<String, String>) -> PathBuf {
    query
        .get("cwd")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

async fn workspace_git_handler(
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    crate::git_status::git_status_json_response(&headers, &cwd).await
}

async fn workspace_history_handler(
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let path_filter = query.get("path").map(String::as_str);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok());
    let include_checkpoints = query
        .get("include_checkpoints")
        .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));
    Json(git_history_graph(&cwd, path_filter, limit, include_checkpoints).await).into_response()
}

async fn workspace_commit_handler(
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(hash) = query.get("hash").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing hash query param").into_response();
    };
    let path_filter = query.get("path").map(String::as_str);
    match git_commit_diff(&cwd, hash, path_filter).await {
        Ok(resp) => Json(resp).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn workspace_diff_handler(
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(path) = query.get("path").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    match git_file_diff(&cwd, path).await {
        Ok(resp) => Json(resp).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn workspace_files_handler(
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let needle = query.get("q").map(String::as_str);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok());
    let include_excluded = query
        .get("include_excluded")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    Json(list_workspace_files_with_options(&cwd, needle, limit, include_excluded).await)
        .into_response()
}

async fn workspace_dirs_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let fallback = resolve_query_cwd(&query);
    let host_id = query.get("host_id").map(String::as_str);
    let path = query.get("path").map(String::as_str);
    match crate::fleet_dirs::resolve_host_directories(
        &state, &auth, &headers, host_id, path, &fallback,
    )
    .await
    {
        Ok(listing) => Json(listing).into_response(),
        Err((status, msg)) => (status, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

async fn workspace_file_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(path) = query.get("path").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    let extra_roots =
        crate::workspace_path_roots::collect_known_workspace_roots(&state.app.registry);
    match read_workspace_file_with_roots(&cwd, path, &extra_roots).await {
        Ok(resp) => Json(resp).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn workspace_raw_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    method: axum::http::Method,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !crate::workspace_media::is_raw_media_fetch_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "cross-origin media fetch blocked").into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(path) = query.get("path").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    let sanitize_svg = query
        .get("sanitize")
        .is_some_and(|v| matches!(v.as_str(), "1" | "true"));
    let extra_roots =
        crate::workspace_path_roots::collect_known_workspace_roots(&state.app.registry);
    crate::workspace_media::handle_workspace_raw(
        &cwd,
        path,
        sanitize_svg,
        method == axum::http::Method::HEAD,
        &headers,
        &extra_roots,
    )
    .await
}

async fn workspace_download_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    method: axum::http::Method,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let extra_roots =
        crate::workspace_path_roots::collect_known_workspace_roots(&state.app.registry);
    crate::workspace_download::serve_workspace_download_with_roots(
        &method,
        &headers,
        &cwd,
        query.get("path").map(String::as_str),
        &extra_roots,
    )
    .await
}

async fn host_stats_handler(
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let dark = crate::web_host_partial::query_prefers_dark_theme(&query);
    let window = crate::web_host_partial::query_metric_window(&query);
    Json(crate::web_host_partial::collect_host_stats_with_charts(&state, &cwd, dark, window).await)
        .into_response()
}

async fn root_or_ws_handler(
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Ok(upgrade) = ws {
        return upgrade_for_agent(upgrade, state, &auth, None, &headers, &query);
    }
    serve_web_ui_with_auth(&state, &auth, &headers, &query, "", "/").into_response()
}

async fn acp_root_or_ws_handler(
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Ok(upgrade) = ws {
        return upgrade_for_agent(upgrade, state, &auth, None, &headers, &query);
    }
    serve_web_ui_with_auth(&state, &auth, &headers, &query, "/acp", "/acp/ui").into_response()
}

async fn ws_default_handler(
    ws: WebSocketUpgrade,
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    upgrade_for_agent(ws, state, &auth, None, &headers, &query)
}

async fn ws_named_handler(
    ws: WebSocketUpgrade,
    AxumPath(agent_id): AxumPath<String>,
    State(state): State<RouterState>,
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    upgrade_for_agent(ws, state, &auth, Some(&agent_id), &headers, &query)
}

fn upgrade_for_agent(
    ws: WebSocketUpgrade,
    state: RouterState,
    auth: &crate::auth::AuthPrincipal,
    requested_agent: Option<&str>,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> axum::response::Response {
    let agent_id_owned =
        requested_agent.map_or_else(|| state.app.registry.default_id().to_owned(), str::to_owned);
    if !is_allowed_ws_origin(headers) {
        warn!(
            agent = %agent_id_owned,
            "Rejected cross-origin WebSocket upgrade"
        );
        return StatusCode::FORBIDDEN.into_response();
    }
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let agent = if let Some(agent_id) = requested_agent {
        let Some(agent) = state.app.registry.get_or_spawn(agent_id) else {
            return (
                StatusCode::NOT_FOUND,
                format!("Unknown ACP agent `{agent_id}`"),
            )
                .into_response();
        };
        agent
    } else {
        let Some(agent) = state.app.registry.try_default_agent() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        agent
    };

    let requested_protocols: Vec<String> = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("<none>");

    info!(
        agent = %agent_id_owned,
        origin,
        protocols = ?requested_protocols,
        "Upgrading ACP WebSocket connection"
    );

    let ws = ws
        .max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES);
    let ws = if requested_protocols.is_empty() {
        ws
    } else {
        ws.protocols(requested_protocols)
    };

    let replay_after = query.get("after").and_then(|v| v.parse::<u64>().ok());

    let phone_events = crate::pty_registry::WsPhoneEventStream::new(
        state.phone_action_tx.subscribe(),
        state
            .pty_registry
            .subscribe_tab_events_for_ws(auth, headers),
    );
    let connected_clients = state.app.connected_clients;
    let db_cell = Arc::clone(&state.db);
    let prompt_queue = state.prompt_queue;

    ws.on_upgrade(move |socket| {
        handle_socket(
            socket,
            agent,
            agent_id_owned,
            prompt_queue,
            db_cell,
            connected_clients,
            replay_after,
            phone_events,
        )
    })
    .into_response()
}

pub(crate) fn is_strict_loopback_host(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host_only = extract_authority_host(raw.trim());
    host_only.eq_ignore_ascii_case("localhost") || host_only == "127.0.0.1" || host_only == "::1"
}

pub(crate) fn has_proxy_headers(headers: &HeaderMap) -> bool {
    [
        "x-forwarded-for",
        "x-forwarded-host",
        "x-real-ip",
        "forwarded",
        "tailscale-user-login",
    ]
    .iter()
    .any(|name| headers.contains_key(*name))
}

fn extract_authority_host(authority: &str) -> &str {
    if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    }
}

/// Validates browser `Origin` headers on WebSocket upgrades to prevent Cross-Site WebSocket
/// Hijacking (CSWSH). Native clients without an `Origin` header are allowed; browser requests
/// with an `Origin` must match the request's `Host` authority (or both be loopback).
pub(crate) fn is_allowed_ws_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let Some(host_hdr) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let trimmed = origin.trim();
    let (is_https_origin, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return false;
    };
    if crate::web_session::is_https_request(headers) && !is_https_origin {
        return false;
    }
    let origin_auth = rest.split('/').next().unwrap_or("");
    !origin_auth.is_empty() && origin_auth.eq_ignore_ascii_case(host_hdr.trim())
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    hardened_constant_time_eq(a, b)
}

async fn replay_missed_events(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    agent: &AgentHandle,
    replay_after: Option<u64>,
) -> Option<u64> {
    let Some(after_seq) = replay_after else {
        return Some(0);
    };
    let current_latest = agent.latest_seq();
    if after_seq > current_latest {
        return Some(0);
    }
    let missed = agent.replay_since(after_seq);
    if missed.is_empty() {
        return Some(after_seq);
    }
    info!(
        count = missed.len(),
        after_seq, "Replaying missed ACP events"
    );
    let mut last_seq = after_seq;
    for (seq, frame) in missed {
        if ws_tx.send(Message::Text(frame.into())).await.is_err() {
            return None;
        }
        last_seq = seq;
    }
    Some(last_seq)
}

#[allow(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    clippy::too_many_arguments
)]
async fn handle_socket(
    socket: WebSocket,
    agent: AgentHandle,
    agent_id: String,
    prompt_queue: PromptQueueHandle,
    db_cell: Arc<OnceCell<ServerDb>>,
    connected_clients: Arc<AtomicUsize>,
    replay_after: Option<u64>,
    mut phone_events: crate::pty_registry::WsPhoneEventStream,
) {
    let (ws_guard, active) =
        crate::ws_client_lease::WsClientGuard::new(agent.clone(), connected_clients);
    info!(
        connected_clients = active,
        ?replay_after,
        "ACP WebSocket client connected"
    );

    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut agent_rx = agent.subscribe();
    let mut gen_rx = agent.child_generation();
    let _ = gen_rx.borrow_and_update();
    let mut client_loads = ClientLoadTracker::default();

    let Some(replayed_up_to) = replay_missed_events(&mut ws_tx, &agent, replay_after).await else {
        return;
    };

    let mut ping_interval = tokio::time::interval(WS_PING_INTERVAL);
    ping_interval.tick().await;
    let mut awaiting_pong = false;
    let (host_reply_tx, mut host_reply_rx) = tokio::sync::mpsc::channel::<String>(32);
    let (disconnect_tx, disconnect_rx) = tokio::sync::watch::channel(false);

    loop {
        tokio::select! {
            inbound = ws_rx.next() => {
                match inbound {
                    Some(Ok(Message::Text(text))) => {
                        let Some(raw_line) = normalize_inbound_message(text.as_str()) else {
                            continue;
                        };
                        let line =
                            inject_client_elicitation_capability(agent.rewrite_session_cwd(raw_line));
                        if let Some(err_resp) = validate_client_rpc_metadata(&line) {
                            if ws_tx.send(Message::Text(err_resp.into())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if ws_guard.observe_inbound(&line)
                            == crate::ws_client_lease::WsLeaseAction::Consumed
                        {
                            continue;
                        }
                        if let Some(pong) = try_handle_ping(&line) {
                            debug!("Handled ACP $/ping locally");
                            if ws_tx.send(Message::Text(pong.into())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let Some(cached_init) =
                            agent.try_handle_initialize_coalesced(&line).await
                        {
                            debug!("Served cached ACP initialize response locally");
                            if ws_tx.send(Message::Text(cached_init.into())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let Some(active_load_resp) = agent.try_handle_active_session_load(&line)
                        {
                            info!(
                                "Short-circuited session/load for session with active in-flight turn"
                            );
                            if ws_tx
                                .send(Message::Text(active_load_resp.into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        if let Some(empty_load_resp) =
                            agent.try_handle_live_empty_session_load(&line)
                        {
                            info!(
                                "Short-circuited session/load for live empty session"
                            );
                            if ws_tx
                                .send(Message::Text(empty_load_resp.into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        if agent.is_per_cwd_lister()
                            && parse_unscoped_session_list_id(&line).is_some()
                        {
                            let hints = collect_cwd_hints_for_agent(&db_cell, Some(&agent_id)).await;
                            if let Some((req_id, extra_cwds)) =
                                plan_session_list_fanout_async(&agent, &line, hints).await
                            {
                                let a = agent.clone();
                                let reply_tx = host_reply_tx.clone();
                                tokio::spawn(async move {
                                    if let Some(merged_resp) =
                                        execute_session_list_fanout(&a, req_id, extra_cwds).await
                                    {
                                        let _ = reply_tx.send(merged_resp).await;
                                    }
                                });
                                continue;
                            }
                        }
                        if line.contains("\"_redstart/prompt_queue\"") {
                            let _ = get_or_init_db(&db_cell).await;
                            if let Some(q_resp) =
                                try_handle_redstart_queue_rpc(&line, &prompt_queue, &db_cell).await
                            {
                                if ws_tx.send(Message::Text(q_resp.into())).await.is_err() {
                                    break;
                                }
                                continue;
                            }
                        }
                        let line = if let Some(q_prompt) = parse_queue_mode_prompt(&line) {
                            let _ = get_or_init_db(&db_cell).await;
                            match handle_queue_mode_prompt(
                                &line,
                                q_prompt,
                                &agent,
                                &agent_id,
                                &prompt_queue,
                                &db_cell,
                            )
                            .await
                            {
                                QueuePromptIntercept::DirectReply(resp) => {
                                    if ws_tx.send(Message::Text(resp.into())).await.is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                QueuePromptIntercept::ForwardNativeSteer {
                                    req_id,
                                    session_id,
                                    line: steer_line,
                                    steer_guard,
                                } => {
                                    match agent
                                        .send_native_steer(steer_line, &session_id, steer_guard)
                                        .await
                                    {
                                        Ok(()) => {}
                                        Err(PromptSendError::Preempted) => {
                                            let cancelled = serde_json::json!({
                                                "jsonrpc": "2.0",
                                                "id": req_id,
                                                "result": { "stopReason": "cancelled" }
                                            })
                                            .to_string();
                                            if ws_tx
                                                .send(Message::Text(cancelled.into()))
                                                .await
                                                .is_err()
                                            {
                                                break;
                                            }
                                        }
                                        Err(PromptSendError::Transport(err)) => {
                                            warn!(error = %err, "Failed forwarding native steer to ACP agent");
                                            break;
                                        }
                                    }
                                    continue;
                                }
                                QueuePromptIntercept::PassThrough(cleaned) => cleaned,
                            }
                        } else {
                            line
                        };
                        if let Some((req_id, sid, req_val)) = parse_client_prompt_request(&line) {
                            let Some(prompt_permit) = agent.try_acquire_client_prompt_permit()
                            else {
                                let busy = build_prompt_busy_error(&req_id);
                                if ws_tx.send(Message::Text(busy.into())).await.is_err() {
                                    break;
                                }
                                continue;
                            };
                            let mut prompt_gen_rx = agent.child_generation();
                            let prompt_start_gen = *prompt_gen_rx.borrow_and_update();
                            let preempt = agent.subscribe_preempt(&sid);
                            let turn_guard = agent.begin_transition(&sid, false);
                            let reply_tx = host_reply_tx.clone();
                            let ctx = ClientPromptRecoveryCtx {
                                agent: agent.clone(),
                                db_cell: Arc::clone(&db_cell),
                                req_id,
                                session_id: sid,
                                orig_req: req_val,
                                disconnect_rx: disconnect_rx.clone(),
                                gen_rx: prompt_gen_rx,
                                start_gen: prompt_start_gen,
                                preempt,
                                turn_guard,
                            };
                            tokio::spawn(async move {
                                let _permit = prompt_permit;
                                if let Some(resp) = execute_client_prompt_with_recovery(ctx).await {
                                    let _ = reply_tx.send(resp).await;
                                }
                            });
                            continue;
                        }
                        if let Some(sid) =
                            crate::agent_rpc_waiter::extract_cancel_session_id(&line)
                        {
                            let _ = agent.preempt_session(&sid);
                        }
                        let line = match agent.try_intercept_inbound_set_config(line) {
                            crate::agent_dialect_config::InboundConfigAction::PassThrough(l)
                            | crate::agent_dialect_config::InboundConfigAction::RewriteToAgent(l) => l,
                            crate::agent_dialect_config::InboundConfigAction::DirectReply(resp) => {
                                crate::agent_rpc_waiter::sync_live_empty_from_direct_config_reply(
                                    &agent, &resp,
                                );
                                if ws_tx.send(Message::Text(resp.into())).await.is_err() {
                                    break;
                                }
                                continue;
                            }
                        };
                        let resolved_interactive =
                            agent.interactive().resolve_by_client_response(&line);
                        let line = client_loads.rewrite_inbound(line);
                        if let Err(err) = agent.send_line(line).await {
                            warn!(error = %err, "Failed forwarding message to ACP agent");
                            break;
                        }
                        if let Some(resolved) = resolved_interactive {
                            agent.broadcast_synthetic_frame(
                                crate::agent_interactive::build_interactive_resolved_frame(
                                    &resolved,
                                ),
                            );
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if ws_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        awaiting_pong = false;
                    }
                    Some(Ok(Message::Close(frame))) => {
                        info!(?frame, "ACP WebSocket client sent Close frame");
                        break;
                    }
                    Some(Err(err)) => {
                        warn!(error = %err, "ACP WebSocket receive error");
                        break;
                    }
                    None => {
                        break;
                    }
                    Some(Ok(Message::Binary(_))) => {
                        warn!("Ignoring unexpected binary WebSocket frame");
                    }
                }
            }
            outbound = agent_rx.recv() => {
                match outbound {
                    Ok(frame) => {
                        if gen_rx.has_changed().unwrap_or(false) {
                            let _ = gen_rx.borrow_and_update();
                            client_loads.clear();
                        }
                        let Some(out_line) = client_loads.transform_outbound(&frame) else {
                            continue;
                        };
                        if frame.seq.is_some_and(|s| s <= replayed_up_to) {
                            continue;
                        }
                        if ws_tx.send(Message::Text(out_line.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(skipped, "WebSocket client lagged behind ACP stdout stream");
                    }
                    Err(RecvError::Closed) => {
                        break;
                    }
                }
            }
            Some(host_reply) = host_reply_rx.recv() => {
                // Flush any already-queued agent stdout frames (e.g., final text chunks)
                // before delivering the host-managed session/prompt completion reply.
                let mut send_failed = false;
                loop {
                    match agent_rx.try_recv() {
                        Ok(frame) => {
                            let Some(out_line) = client_loads.transform_outbound(&frame) else {
                                continue;
                            };
                            if frame.seq.is_some_and(|s| s <= replayed_up_to) {
                                continue;
                            }
                            if ws_tx.send(Message::Text(out_line.into())).await.is_err() {
                                send_failed = true;
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                            warn!(
                                skipped,
                                "WebSocket client lagged while flushing stdout frames before host reply"
                            );
                        }
                        Err(
                            tokio::sync::broadcast::error::TryRecvError::Empty
                            | tokio::sync::broadcast::error::TryRecvError::Closed,
                        ) => break,
                    }
                }
                if send_failed || ws_tx.send(Message::Text(host_reply.into())).await.is_err() {
                    break;
                }
            }
            Some(frame) = phone_events.next_frame() => {
                if ws_tx.send(Message::Text(frame.into())).await.is_err() {
                    break;
                }
            }
            _ = ping_interval.tick() => {
                if awaiting_pong {
                    warn!("Closing unresponsive ACP WebSocket client after missed Pong");
                    break;
                }
                if ws_tx.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
                awaiting_pong = true;
            }
        }
    }
    let _ = disconnect_tx.send(true);
}

#[derive(Debug, Serialize)]
struct UploadFileResponse {
    path: String,
    name: String,
    mime_type: String,
    bytes: usize,
}

fn sanitize_upload_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.').trim_matches('_');
    if trimmed.is_empty() {
        return "upload.bin".to_owned();
    }
    if trimmed.len() <= 120 {
        return trimmed.to_owned();
    }
    if let Some((stem, ext)) = trimmed.rsplit_once('.')
        && !ext.is_empty()
        && ext.len() <= 12
    {
        let max_stem = 119usize.saturating_sub(ext.len());
        let short_stem: String = stem.chars().take(max_stem).collect();
        return format!("{short_stem}.{ext}");
    }
    trimmed.chars().take(120).collect()
}

async fn upload_file_handler(
    crate::auth::RequestAuth(auth): crate::auth::RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if body.is_empty() {
        return (StatusCode::BAD_REQUEST, "empty upload body").into_response();
    }
    if body.len() > MAX_UPLOAD_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "file exceeds 50 MB limit").into_response();
    }
    let raw_name = query
        .get("filename")
        .map(String::as_str)
        .or_else(|| headers.get("x-filename").and_then(|v| v.to_str().ok()))
        .unwrap_or("upload.bin");
    let safe_name = sanitize_upload_filename(raw_name);
    let mime_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("application/octet-stream")
        .to_owned();

    let base_dir = ServerDb::default_uploads_dir();
    if let Err(err) = tokio::fs::create_dir_all(&base_dir).await {
        warn!(error = %err, dir = %base_dir.display(), "Failed creating uploads directory");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed creating uploads directory",
        )
            .into_response();
    }
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let seq = UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    let dest = base_dir.join(format!("{ts_ms}-{seq}-{safe_name}"));
    if let Err(err) = tokio::fs::write(&dest, &body).await {
        warn!(error = %err, path = %dest.display(), "Failed writing uploaded attachment");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed saving uploaded file",
        )
            .into_response();
    }
    let bytes = body.len();
    info!(path = %dest.display(), bytes, mime = %mime_type, "Saved uploaded attachment");
    Json(UploadFileResponse {
        path: dest.to_string_lossy().into_owned(),
        name: safe_name,
        mime_type,
        bytes,
    })
    .into_response()
}

#[cfg(test)]
mod upload_tests {
    use super::sanitize_upload_filename;

    #[test]
    fn sanitizes_macos_mov_and_traversal_filenames() {
        assert_eq!(
            sanitize_upload_filename("Screen Recording 2026-12-03 at 1.05.23\u{202F}PM.mov"),
            "Screen_Recording_2026-12-03_at_1.05.23_PM.mov"
        );
        assert_eq!(sanitize_upload_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_upload_filename(".."), "upload.bin");
        assert_eq!(sanitize_upload_filename(""), "upload.bin");
    }
}
