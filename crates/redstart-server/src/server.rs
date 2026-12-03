use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path as AxumPath, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    PairingUri, normalize_inbound_message, parse_session_info_update, parse_session_text_delta,
    parse_user_text_delta, try_handle_ping,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OnceCell, broadcast};
use tracing::{debug, info, warn};

use crate::agent::AgentHandle;
use crate::db::ServerDb;
use crate::git_graph::{git_commit_diff, git_history_graph};
use crate::mcp::handle_mcp_request;
use crate::pairing::{EMBEDDED_FAVICON_PNG, render_branded_svg_qr, render_pair_html};
use crate::registry::{AgentRegistry, AgentsResponse};
use crate::web::{HTMX_JS, PICO_CSS, render_web_ui};
use crate::workspace::{
    collect_host_stats, git_file_diff, git_status_summary, list_host_directories,
    list_workspace_files, read_workspace_file, read_workspace_raw_file,
};

const WS_PING_INTERVAL: Duration = Duration::from_secs(30);

/// Shared application state for the HTTP/WebSocket server.
#[derive(Clone)]
pub struct AppState {
    pub registry: AgentRegistry,
    pub token: Option<Arc<String>>,
    pub connected_clients: Arc<AtomicUsize>,
    pub pairing: Option<PairingUri>,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    agent_running: bool,
    connected_clients: usize,
    agents: Vec<String>,
}

#[derive(Clone)]
struct RouterState {
    app: AppState,
    phone_action_tx: broadcast::Sender<String>,
    db: Arc<OnceCell<ServerDb>>,
}

impl RouterState {
    async fn db(&self) -> Option<&ServerDb> {
        self.db
            .get_or_try_init(|| async {
                let path = ServerDb::default_path();
                match ServerDb::open(&path).await {
                    Ok(db) => Ok(db),
                    Err(err) => {
                        warn!(error = %err, "Failed opening persistent SQLite DB; falling back to in-memory");
                        ServerDb::open_in_memory().await
                    }
                }
            })
            .await
            .ok()
    }
}

#[derive(Debug, Deserialize)]
struct UpsertMetaRequest {
    session_id: String,
    pinned: Option<bool>,
    archived: Option<bool>,
    title: Option<String>,
    cwd: Option<String>,
}

/// Builds the Axum router serving WebSocket ACP upgrades on `/`, `/ws`, `/acp`, and `/acp/{agent}`,
/// a JSON agent catalog on `/agents`, workspace & host inspection endpoints, a built-in MCP
/// Streamable HTTP server on `/mcp`, a MASH + Pico CSS Web UI on `/` & `/ui`, server-owned `SQLite`
/// metadata/search endpoints on `/api/meta` and `/api/search`, a JSON health check on `/healthz`,
/// and branded pairing QR endpoints on `/pair` and `/pair.svg`.
pub fn build_router(state: AppState) -> Router {
    let (phone_action_tx, _) = broadcast::channel::<String>(32);
    let router_state = RouterState {
        app: state,
        phone_action_tx,
        db: Arc::new(OnceCell::new()),
    };
    Router::new()
        .route("/", get(root_or_ws_handler))
        .route("/ws", get(ws_default_handler))
        .route("/acp", get(acp_root_or_ws_handler))
        .route("/acp/ui", get(web_ui_acp_handler))
        .route("/acp/pair", get(pair_html_handler))
        .route("/acp/pair.svg", get(pair_svg_handler))
        .route("/acp/assets/pico.min.css", get(pico_css_handler))
        .route("/acp/assets/htmx.min.js", get(htmx_js_handler))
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
        .route("/acp/api/search", get(search_handler))
        .route("/acp/mcp", post(mcp_handler))
        .route("/acp/workspace/git", get(workspace_git_handler))
        .route("/acp/workspace/history", get(workspace_history_handler))
        .route("/acp/workspace/commit", get(workspace_commit_handler))
        .route("/acp/workspace/diff", get(workspace_diff_handler))
        .route("/acp/workspace/files", get(workspace_files_handler))
        .route("/acp/workspace/dirs", get(workspace_dirs_handler))
        .route("/acp/workspace/file", get(workspace_file_handler))
        .route("/acp/workspace/raw", get(workspace_raw_handler))
        .route("/acp/host/stats", get(host_stats_handler))
        .route("/acp/{agent}", get(ws_named_handler))
        .route("/ui", get(web_ui_root_handler))
        .route("/assets/pico.min.css", get(pico_css_handler))
        .route("/assets/htmx.min.js", get(htmx_js_handler))
        .route("/agents", get(agents_handler))
        .route(
            "/api/meta",
            get(list_meta_handler).post(upsert_meta_handler),
        )
        .route(
            "/api/state",
            get(get_state_handler).post(update_state_handler),
        )
        .route("/api/search", get(search_handler))
        .route("/mcp", post(mcp_handler))
        .route("/workspace/git", get(workspace_git_handler))
        .route("/workspace/history", get(workspace_history_handler))
        .route("/workspace/commit", get(workspace_commit_handler))
        .route("/workspace/diff", get(workspace_diff_handler))
        .route("/workspace/files", get(workspace_files_handler))
        .route("/workspace/dirs", get(workspace_dirs_handler))
        .route("/workspace/file", get(workspace_file_handler))
        .route("/workspace/raw", get(workspace_raw_handler))
        .route("/host/stats", get(host_stats_handler))
        .route("/healthz", get(health_handler))
        .route("/pair", get(pair_html_handler))
        .route("/pair.svg", get(pair_svg_handler))
        .route("/favicon.ico", get(favicon_handler))
        .route("/{agent}", get(ws_named_handler))
        .with_state(router_state)
}

async fn pico_css_handler() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        PICO_CSS,
    )
}

async fn htmx_js_handler() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        HTMX_JS,
    )
}

async fn web_ui_root_handler(State(state): State<RouterState>) -> impl IntoResponse {
    let host_name = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.name.as_deref())
        .unwrap_or("Redstart");
    let default_cwd = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.cwd.as_deref())
        .unwrap_or(".");
    render_web_ui(host_name, default_cwd, "")
}

async fn web_ui_acp_handler(State(state): State<RouterState>) -> impl IntoResponse {
    let host_name = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.name.as_deref())
        .unwrap_or("Redstart");
    let default_cwd = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.cwd.as_deref())
        .unwrap_or(".");
    render_web_ui(host_name, default_cwd, "/acp")
}

async fn list_meta_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db.list_meta().await {
        Ok(items) => Json(items).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

async fn upsert_meta_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<UpsertMetaRequest>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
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
        Ok(meta) => Json(meta).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

#[derive(Debug, Deserialize)]
#[allow(clippy::struct_field_names)]
struct UpdateStateRequest {
    active_agent_id: Option<String>,
    active_session_id: Option<String>,
    active_cwd: Option<String>,
}

async fn get_state_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db.get_client_state().await {
        Ok(st) => Json(st).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

async fn update_state_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<UpdateStateRequest>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match db
        .update_client_state(
            req.active_agent_id.as_deref(),
            req.active_session_id.as_deref(),
            req.active_cwd.as_deref(),
        )
        .await
    {
        Ok(st) => Json(st).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

async fn search_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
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
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

async fn favicon_handler() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/png")], EMBEDDED_FAVICON_PNG)
}

async fn pair_html_handler(State(state): State<RouterState>) -> impl IntoResponse {
    let Some(pairing) = state.app.pairing.as_ref() else {
        return (
            StatusCode::NOT_FOUND,
            "Pairing metadata not configured on this server",
        )
            .into_response();
    };
    match render_pair_html(pairing) {
        Ok(html) => Html(html).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render pairing page: {err}"),
        )
            .into_response(),
    }
}

async fn pair_svg_handler(State(state): State<RouterState>) -> impl IntoResponse {
    let Some(pairing) = state.app.pairing.as_ref() else {
        return (
            StatusCode::NOT_FOUND,
            "Pairing metadata not configured on this server",
        )
            .into_response();
    };
    match render_branded_svg_qr(&pairing.to_uri_string()) {
        Ok(svg) => (
            [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
            svg,
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render SVG QR: {err}"),
        )
            .into_response(),
    }
}

async fn agents_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let payload: AgentsResponse = state.app.registry.list_agents();
    Json(payload).into_response()
}

async fn mcp_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let is_local_agent = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| h.starts_with("127.0.0.1") || h.starts_with("localhost"));
    if !is_local_agent && !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let default_cwd = resolve_query_cwd(&query);
    let running_agents = state
        .app
        .registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.running)
        .map(|a| a.label)
        .collect();
    match handle_mcp_request(
        &payload,
        &default_cwd,
        running_agents,
        &state.phone_action_tx,
    )
    .await
    {
        Some(resp) => Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn resolve_query_cwd(query: &HashMap<String, String>) -> PathBuf {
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
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    Json(git_status_summary(&cwd).await).into_response()
}

async fn workspace_history_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let path_filter = query.get("path").map(String::as_str);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok());
    Json(git_history_graph(&cwd, path_filter, limit).await).into_response()
}

async fn workspace_commit_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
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
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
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
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let needle = query.get("q").map(String::as_str);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok());
    Json(list_workspace_files(&cwd, needle, limit).await).into_response()
}

async fn workspace_dirs_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let fallback = resolve_query_cwd(&query);
    let path = query.get("path").map(String::as_str);
    Json(list_host_directories(path, &fallback).await).into_response()
}

async fn workspace_file_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(path) = query.get("path").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    match read_workspace_file(&cwd, path).await {
        Ok(resp) => Json(resp).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn workspace_raw_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(path) = query.get("path").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    match read_workspace_raw_file(&cwd, path).await {
        Ok((bytes, mime)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn host_stats_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let running_agents = state
        .app
        .registry
        .list_agents()
        .agents
        .into_iter()
        .filter(|a| a.running)
        .map(|a| a.label)
        .collect();
    Json(collect_host_stats(&cwd, running_agents).await).into_response()
}

async fn health_handler(State(state): State<RouterState>) -> Json<HealthResponse> {
    let catalog = state.app.registry.list_agents();
    Json(HealthResponse {
        status: "ok",
        agent_running: state.app.registry.is_default_running(),
        connected_clients: state.app.connected_clients.load(Ordering::Relaxed),
        agents: catalog.agents.into_iter().map(|a| a.id).collect(),
    })
}

async fn root_or_ws_handler(
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Ok(upgrade) = ws {
        let agent = state.app.registry.default_agent();
        return upgrade_for_agent(upgrade, state, agent, "default", &headers, &query);
    }
    web_ui_root_handler(State(state)).await.into_response()
}

async fn acp_root_or_ws_handler(
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Ok(upgrade) = ws {
        let agent = state.app.registry.default_agent();
        return upgrade_for_agent(upgrade, state, agent, "default", &headers, &query);
    }
    web_ui_acp_handler(State(state)).await.into_response()
}

async fn ws_default_handler(
    ws: WebSocketUpgrade,
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let agent = state.app.registry.default_agent();
    upgrade_for_agent(ws, state, agent, "default", &headers, &query)
}

async fn ws_named_handler(
    ws: WebSocketUpgrade,
    AxumPath(agent_id): AxumPath<String>,
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(agent) = state.app.registry.get_or_spawn(&agent_id) else {
        return (
            StatusCode::NOT_FOUND,
            format!("Unknown ACP agent `{agent_id}`"),
        )
            .into_response();
    };
    upgrade_for_agent(ws, state, agent, &agent_id, &headers, &query)
}

fn upgrade_for_agent(
    ws: WebSocketUpgrade,
    state: RouterState,
    agent: AgentHandle,
    agent_label: &str,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> axum::response::Response {
    if !is_authorized(state.app.token.as_deref(), headers, query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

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
        agent = agent_label,
        origin,
        protocols = ?requested_protocols,
        "Upgrading ACP WebSocket connection"
    );

    let ws = if requested_protocols.is_empty() {
        ws
    } else {
        ws.protocols(requested_protocols)
    };

    let replay_after = query.get("after").and_then(|v| v.parse::<u64>().ok());

    let phone_action_rx = state.phone_action_tx.subscribe();
    let connected_clients = state.app.connected_clients;
    let db_cell = Arc::clone(&state.db);

    ws.on_upgrade(move |socket| {
        handle_socket(
            socket,
            agent,
            connected_clients,
            replay_after,
            phone_action_rx,
            db_cell,
        )
    })
    .into_response()
}

fn is_authorized(
    expected_token: Option<&String>,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> bool {
    let Some(expected) = expected_token else {
        return true;
    };

    if let Some(auth_value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth_value.strip_prefix("Bearer ")
        && bearer == expected.as_str()
    {
        return true;
    }

    query
        .get("token")
        .is_some_and(|provided| provided == expected)
}

async fn replay_missed_events(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    agent: &AgentHandle,
    replay_after: Option<u64>,
) -> bool {
    let Some(after_seq) = replay_after else {
        return true;
    };
    let missed = agent.replay_since(after_seq);
    if missed.is_empty() {
        return true;
    }
    info!(
        count = missed.len(),
        after_seq, "Replaying missed ACP events"
    );
    for (_, frame) in missed {
        if ws_tx.send(Message::Text(frame.into())).await.is_err() {
            return false;
        }
    }
    true
}

async fn handle_socket(
    socket: WebSocket,
    agent: AgentHandle,
    connected_clients: Arc<AtomicUsize>,
    replay_after: Option<u64>,
    mut phone_action_rx: broadcast::Receiver<String>,
    db_cell: Arc<OnceCell<ServerDb>>,
) {
    let active = connected_clients.fetch_add(1, Ordering::Relaxed) + 1;
    info!(
        connected_clients = active,
        ?replay_after,
        "ACP WebSocket client connected"
    );

    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut agent_rx = agent.subscribe();

    if !replay_missed_events(&mut ws_tx, &agent, replay_after).await {
        let _ = connected_clients.fetch_sub(1, Ordering::Relaxed);
        return;
    }

    let mut ping_interval = tokio::time::interval(WS_PING_INTERVAL);
    ping_interval.tick().await;

    loop {
        tokio::select! {
            inbound = ws_rx.next() => {
                match inbound {
                    Some(Ok(Message::Text(text))) => {
                        let Some(line) = normalize_inbound_message(text.as_str()) else {
                            continue;
                        };
                        if let Some(pong) = try_handle_ping(&line) {
                            debug!("Handled ACP $/ping locally");
                            if ws_tx.send(Message::Text(pong.into())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let Some(cached_init) = agent.try_handle_initialize(&line) {
                            debug!("Served cached ACP initialize response locally");
                            if ws_tx.send(Message::Text(cached_init.into())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let Err(err) = agent.send_line(line).await {
                            warn!(error = %err, "Failed forwarding message to ACP agent");
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if ws_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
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
                    Ok(line) => {
                        index_outbound_frame(&db_cell, &line).await;
                        if ws_tx.send(Message::Text(line.into())).await.is_err() {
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
            phone_action = phone_action_rx.recv() => {
                if let Ok(frame) = phone_action
                    && ws_tx.send(Message::Text(frame.into())).await.is_err()
                {
                    break;
                }
            }
            _ = ping_interval.tick() => {
                if ws_tx.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }

    let remaining = connected_clients.fetch_sub(1, Ordering::Relaxed) - 1;
    info!(
        connected_clients = remaining,
        "ACP WebSocket client disconnected (agent remains running)"
    );
}

async fn index_outbound_frame(db_cell: &Arc<OnceCell<ServerDb>>, raw: &str) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(db) = db_cell.get() else {
        return;
    };
    if let Some((sid, title)) = parse_session_info_update(&val) {
        let _ = db.upsert_meta(&sid, None, None, Some(&title), None).await;
        return;
    }
    if let Some((sid, text)) = parse_user_text_delta(&val)
        && text.trim().len() >= 4
    {
        let _ = db.index_turn(&sid, "You", &text).await;
        return;
    }
    if let Some((sid, text)) = parse_session_text_delta(&val)
        && text.trim().len() >= 4
    {
        let _ = db.index_turn(&sid, "Agent", &text).await;
    }
}
