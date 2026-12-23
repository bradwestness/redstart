use std::collections::HashMap;
use std::sync::atomic::Ordering;

use axum::Router;
use axum::extract::{Form, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{delete, get};
use serde::Serialize;

use crate::auth::{AuthPrincipal, RequestAuth, TailscaleAuthMode};
use crate::host_identity::{HostIdentity, current_host_identity};
use crate::host_peers::{
    HostsOverviewResponse, SelfHostOverview, UpsertSavedHostRequest, delete_saved_host,
    discover_tailnet_redstart_hosts, list_saved_hosts, upsert_saved_host,
};
use crate::server::RouterState;
pub use crate::web_hosts_partial::render_hosts_list_partial;

#[derive(Debug, Default, Serialize)]
pub(crate) struct HealthResponse {
    pub(crate) service: &'static str,
    pub(crate) status: &'static str,
    pub(crate) agent_running: bool,
    pub(crate) auth_required: bool,
    pub(crate) tailscale_auth: bool,
    pub(crate) connected_clients: usize,
    pub(crate) agents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) server_version: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) api_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) min_client_api_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) capabilities: Option<Vec<&'static str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) host_os: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) host_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) host_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tailnet_dns_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) public_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) web_url: Option<String>,
}

/// Returns the Axum routes for `/healthz`, `/api/hosts`, and `/partials/hosts` (root & `/acp`).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/healthz", get(health_handler))
        .route("/acp/healthz", get(health_handler))
        .route(
            "/api/hosts",
            get(list_hosts_handler).post(save_host_handler),
        )
        .route(
            "/acp/api/hosts",
            get(list_hosts_handler).post(save_host_handler),
        )
        .route("/api/hosts/{id}", delete(delete_host_handler))
        .route("/acp/api/hosts/{id}", delete(delete_host_handler))
        .route(
            "/partials/hosts",
            get(hosts_partial_root_handler).post(save_host_partial_root_handler),
        )
        .route(
            "/acp/partials/hosts",
            get(hosts_partial_acp_handler).post(save_host_partial_acp_handler),
        )
        .route(
            "/partials/hosts/{id}",
            delete(delete_host_partial_root_handler),
        )
        .route(
            "/acp/partials/hosts/{id}",
            delete(delete_host_partial_acp_handler),
        )
}

fn effective_self_identity(state: &RouterState) -> HostIdentity {
    let mut id = current_host_identity();
    if let Some(p) = state.app.pairing.as_ref() {
        if let Some(hid) = p.host_id.as_ref() {
            id.host_id.clone_from(hid);
        }
        if let Some(name) = p.name.as_ref() {
            id.host_name.clone_from(name);
        }
        id.public_url.clone_from(&p.url);
    }
    id
}

pub(crate) async fn health_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
) -> Json<HealthResponse> {
    let agent_running = state.app.registry.is_default_running();
    let auth_required = state.app.token.is_some();
    let tailscale_auth = state.tailscale_auth.mode != TailscaleAuthMode::Off;
    if !auth.is_authenticated() {
        return Json(HealthResponse {
            service: "redstart-server",
            status: "ok",
            agent_running,
            auth_required,
            tailscale_auth,
            ..HealthResponse::default()
        });
    }
    let catalog = state.app.registry.list_agents();
    let local_agents: Vec<String> = catalog
        .agents
        .into_iter()
        .filter(|a| a.remote_host_id.is_none() && !a.id.starts_with("remote_"))
        .map(|a| a.id)
        .collect();
    let identity = effective_self_identity(&state);
    Json(HealthResponse {
        service: "redstart-server",
        status: "ok",
        agent_running,
        auth_required,
        tailscale_auth,
        connected_clients: state.app.connected_clients.load(Ordering::Relaxed),
        agents: local_agents,
        server_version: Some(crate::SERVER_VERSION),
        api_version: Some(redstart_protocol::CURRENT_SERVER_API_VERSION),
        min_client_api_version: Some(redstart_protocol::CURRENT_MIN_CLIENT_API_VERSION),
        capabilities: Some(crate::self_update_guard::advertised_server_capabilities()),
        host_os: Some(std::env::consts::OS),
        host_id: Some(identity.host_id),
        host_name: Some(identity.host_name),
        tailnet_dns_name: identity.tailnet_dns_name,
        public_url: Some(identity.public_url),
        web_url: Some(identity.web_url),
    })
}

async fn collect_hosts_overview(state: &RouterState, force_refresh: bool) -> HostsOverviewResponse {
    let catalog = state.app.registry.list_agents();
    let local_agent_count = catalog
        .agents
        .iter()
        .filter(|a| a.remote_host_id.is_none() && !a.id.starts_with("remote_"))
        .count();
    let self_host =
        SelfHostOverview::from_identity(effective_self_identity(state), local_agent_count);
    let ((tailnet_name, tailscale_available, mut discovered_peers), mesh_peers) = if force_refresh {
        tokio::join!(
            discover_tailnet_redstart_hosts(true),
            state.mesh.refresh_now(true)
        )
    } else {
        (
            discover_tailnet_redstart_hosts(false).await,
            state.mesh.cached_peers(),
        )
    };
    if tailscale_available {
        for mp in mesh_peers {
            if mp.host_id == self_host.host_id {
                continue;
            }
            if let Some(existing) = discovered_peers
                .iter_mut()
                .find(|d| d.dns_name.eq_ignore_ascii_case(&mp.dns_name))
            {
                existing.tailscale_auth = mp.tailscale_auth;
                existing.host_id = Some(mp.host_id);
                existing.role = Some(mp.role);
                existing.tags = mp.tags;
                existing.mesh_verified = true;
            }
        }
    }
    let saved_hosts = match state.db().await {
        Some(db) => list_saved_hosts(db.pool()).await.unwrap_or_default(),
        None => Vec::new(),
    };
    HostsOverviewResponse {
        self_host,
        discovered_peers,
        saved_hosts,
        tailnet_name,
        tailscale_available,
    }
}

fn query_wants_refresh(query: &HashMap<String, String>) -> bool {
    query
        .get("refresh")
        .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
}

async fn list_hosts_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let overview = collect_hosts_overview(&state, query_wants_refresh(&query)).await;
    Json(overview).into_response()
}

async fn save_host_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Json(req): Json<UpsertSavedHostRequest>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response();
    };
    match upsert_saved_host(db.pool(), &req).await {
        Ok(saved) => (StatusCode::OK, Json(saved)).into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
    }
}

async fn delete_host_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response();
    };
    match delete_saved_host(db.pool(), &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
    }
}

async fn hosts_partial_root_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    serve_hosts_partial(&state, &auth, &query, "", None).await
}

async fn hosts_partial_acp_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    serve_hosts_partial(&state, &auth, &query, "/acp", None).await
}

async fn save_host_partial_root_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Form(req): Form<UpsertSavedHostRequest>,
) -> impl IntoResponse {
    handle_save_host_partial(&state, &auth, "", req).await
}

async fn save_host_partial_acp_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    Form(req): Form<UpsertSavedHostRequest>,
) -> impl IntoResponse {
    handle_save_host_partial(&state, &auth, "/acp", req).await
}

async fn delete_host_partial_root_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    handle_delete_host_partial(&state, &auth, "", &id).await
}

async fn delete_host_partial_acp_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    handle_delete_host_partial(&state, &auth, "/acp", &id).await
}

async fn serve_hosts_partial(
    state: &RouterState,
    auth: &AuthPrincipal,
    query: &HashMap<String, String>,
    base_prefix: &str,
    error_msg: Option<&str>,
) -> axum::response::Response {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let overview = collect_hosts_overview(state, query_wants_refresh(query)).await;
    Html(render_hosts_list_partial(&overview, base_prefix, error_msg).into_string()).into_response()
}

async fn handle_save_host_partial(
    state: &RouterState,
    auth: &AuthPrincipal,
    base_prefix: &str,
    req: UpsertSavedHostRequest,
) -> axum::response::Response {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let err_msg = match state.db().await {
        Some(db) => upsert_saved_host(db.pool(), &req)
            .await
            .err()
            .map(|e| e.to_string()),
        None => Some("Database unavailable".to_owned()),
    };
    let overview = collect_hosts_overview(state, false).await;
    Html(render_hosts_list_partial(&overview, base_prefix, err_msg.as_deref()).into_string())
        .into_response()
}

async fn handle_delete_host_partial(
    state: &RouterState,
    auth: &AuthPrincipal,
    base_prefix: &str,
    id: &str,
) -> axum::response::Response {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let err_msg = match state.db().await {
        Some(db) => delete_saved_host(db.pool(), id)
            .await
            .err()
            .map(|e| e.to_string()),
        None => Some("Database unavailable".to_owned()),
    };
    let overview = collect_hosts_overview(state, false).await;
    Html(render_hosts_list_partial(&overview, base_prefix, err_msg.as_deref()).into_string())
        .into_response()
}
