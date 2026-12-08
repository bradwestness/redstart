use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Form, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use serde::Deserialize;
use tracing::warn;

use crate::db::UpsertScheduledTask;
use crate::git_graph::git_history_graph;
use crate::mcp::{broadcast_client_refresh, generate_schedule_id};
use crate::scheduler::compute_next_run;
use crate::server::{RouterState, constant_time_eq, is_authorized, resolve_query_cwd};
use crate::web_assets;
use crate::web_auth::{
    apply_security_headers, build_clear_cookie, build_session_cookie, is_login_rate_limited,
    record_failed_login, render_unlock_page, revoke_all_sessions,
};
use crate::web_host_partial::{
    collect_host_stats_with_charts, query_metric_window, query_prefers_dark_theme,
};
use crate::web_partials::{
    render_dirs_partial, render_git_changes_panel, render_git_history_panel, render_host_panel,
};
use crate::web_schedules::{render_schedule_error, render_schedules_list};
use crate::workspace::{git_status_summary, list_host_directories};

#[derive(Debug, Deserialize)]
struct AuthLoginForm {
    token: String,
}

#[derive(Debug, Deserialize)]
struct ScheduleFormInput {
    #[serde(default)]
    id: String,
    name: String,
    prompt: String,
    cron_expr: String,
    #[serde(default)]
    agent_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    reuse_session: Option<String>,
}

/// Builds the Axum sub-router for fingerprinted static assets and HTMX Maud partials.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/auth/login", post(auth_login_handler))
        .route("/acp/auth/login", post(auth_login_handler))
        .route("/auth/logout", post(auth_logout_handler))
        .route("/acp/auth/logout", post(auth_logout_handler))
        .route("/assets/{file}", get(static_asset_handler))
        .route("/acp/assets/{file}", get(static_asset_handler))
        .route("/partials/host", get(partial_host_handler))
        .route("/acp/partials/host", get(partial_host_handler))
        .route("/partials/git-changes", get(partial_git_changes_handler))
        .route(
            "/acp/partials/git-changes",
            get(partial_git_changes_handler),
        )
        .route("/partials/git-history", get(partial_git_history_handler))
        .route(
            "/acp/partials/git-history",
            get(partial_git_history_handler),
        )
        .route("/partials/dirs", get(partial_dirs_handler))
        .route("/acp/partials/dirs", get(partial_dirs_handler))
        .route(
            "/partials/schedules",
            get(partial_list_schedules_handler).post(partial_upsert_schedule_handler),
        )
        .route(
            "/acp/partials/schedules",
            get(partial_list_schedules_handler).post(partial_upsert_schedule_handler),
        )
        .route(
            "/partials/schedules/{id}",
            delete(partial_delete_schedule_handler),
        )
        .route(
            "/acp/partials/schedules/{id}",
            delete(partial_delete_schedule_handler),
        )
        .route(
            "/partials/schedules/{id}/toggle",
            post(partial_toggle_schedule_handler),
        )
        .route(
            "/acp/partials/schedules/{id}/toggle",
            post(partial_toggle_schedule_handler),
        )
        .route(
            "/partials/schedules/{id}/run",
            post(partial_run_schedule_handler),
        )
        .route(
            "/acp/partials/schedules/{id}/run",
            post(partial_run_schedule_handler),
        )
}

fn prefix_from_uri(uri: &Uri) -> &'static str {
    if uri.path().starts_with("/acp/") {
        "/acp"
    } else {
        ""
    }
}

fn now_unix_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

async fn auth_login_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Form(form): Form<AuthLoginForm>,
) -> impl IntoResponse {
    let prefix = prefix_from_uri(&uri);
    let redirect_target = if prefix.is_empty() { "/" } else { "/acp/ui" };
    let public_url = state.app.pairing.as_ref().map(|p| p.url.as_str());
    let host_name = state
        .app
        .pairing
        .as_ref()
        .and_then(|p| p.name.as_deref())
        .unwrap_or("Redstart");

    let Some(expected) = state.app.token.as_deref() else {
        let mut resp =
            (StatusCode::SEE_OTHER, [(header::LOCATION, redirect_target)]).into_response();
        apply_security_headers(resp.headers_mut());
        return resp;
    };

    if is_login_rate_limited() {
        warn!("Rate-limited Web UI login attempt");
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            render_unlock_page(
                host_name,
                prefix,
                Some("Too many failed unlock attempts. Please wait a minute and try again."),
            ),
        )
            .into_response();
        apply_security_headers(resp.headers_mut());
        return resp;
    }

    let provided = form.token.trim();
    if constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        let cookie = build_session_cookie(expected, &headers, prefix, public_url);
        let mut resp = StatusCode::SEE_OTHER.into_response();
        resp.headers_mut()
            .insert(header::LOCATION, HeaderValue::from_static(redirect_target));
        if let Ok(ck) = HeaderValue::from_str(&cookie) {
            resp.headers_mut().insert(header::SET_COOKIE, ck);
        }
        apply_security_headers(resp.headers_mut());
        return resp;
    }

    record_failed_login();
    warn!("Rejected invalid Web UI access token login");
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        render_unlock_page(
            host_name,
            prefix,
            Some("Invalid access token. Run `redstart-server pair` on your host to view or scan your token."),
        ),
    )
        .into_response();
    apply_security_headers(resp.headers_mut());
    resp
}

async fn auth_logout_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &HashMap::new()) {
        let mut resp = StatusCode::UNAUTHORIZED.into_response();
        apply_security_headers(resp.headers_mut());
        return resp;
    }
    let prefix = prefix_from_uri(&uri);
    let redirect_target = if prefix.is_empty() { "/" } else { "/acp/ui" };
    let public_url = state.app.pairing.as_ref().map(|p| p.url.as_str());
    revoke_all_sessions();
    let cookie = build_clear_cookie(&headers, prefix, public_url);
    let mut resp = StatusCode::SEE_OTHER.into_response();
    resp.headers_mut()
        .insert(header::LOCATION, HeaderValue::from_static(redirect_target));
    if let Ok(ck) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, ck);
    }
    apply_security_headers(resp.headers_mut());
    resp
}

async fn static_asset_handler(AxumPath(file): AxumPath<String>) -> impl IntoResponse {
    let Some(asset) = web_assets::lookup(&file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let cache_control = if asset.immutable {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    (
        [
            (header::CONTENT_TYPE, asset.content_type),
            (header::CACHE_CONTROL, cache_control),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        asset.body,
    )
        .into_response()
}

async fn partial_host_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let dark = query_prefers_dark_theme(&query);
    let window = query_metric_window(&query);
    let host_stats = collect_host_stats_with_charts(&state, &cwd, dark, window).await;
    render_host_panel(&host_stats).into_response()
}

async fn partial_git_changes_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let status = git_status_summary(&cwd).await;
    render_git_changes_panel(&status).into_response()
}

async fn partial_git_history_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let cwd_str = cwd.to_string_lossy().into_owned();
    let path_filter = query.get("path").map(String::as_str);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok());
    let hist = git_history_graph(&cwd, path_filter, limit).await;
    render_git_history_panel(&hist, prefix_from_uri(&uri), &cwd_str).into_response()
}

async fn partial_dirs_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let fallback = resolve_query_cwd(&query);
    let cwd_str = fallback.to_string_lossy().into_owned();
    let path = query.get("path").map(String::as_str);
    let listing = list_host_directories(path, &fallback).await;
    render_dirs_partial(&listing, prefix_from_uri(&uri), &cwd_str).into_response()
}

async fn render_schedules_response(
    state: &RouterState,
    base_prefix: &str,
) -> axum::response::Response {
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match db.list_scheduled_tasks().await {
        Ok(items) => render_schedules_list(&items, base_prefix).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed listing scheduled tasks for HTMX partial");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn htmx_schedule_error_response(msg: &str) -> axum::response::Response {
    let mut resp = render_schedule_error(Some(msg)).into_response();
    resp.headers_mut()
        .insert("HX-Reswap", HeaderValue::from_static("none"));
    resp
}

async fn partial_list_schedules_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    render_schedules_response(&state, prefix_from_uri(&uri)).await
}

async fn partial_upsert_schedule_handler(
    State(state): State<RouterState>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<ScheduleFormInput>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let name = form.name.trim();
    let prompt = form.prompt.trim();
    let cron_expr = form.cron_expr.trim();
    if name.is_empty() || prompt.is_empty() || cron_expr.is_empty() {
        return htmx_schedule_error_response("Name, prompt, and cron expression are required.");
    }
    let next_run = match compute_next_run(cron_expr, now_unix_secs()) {
        Ok(ts) => ts,
        Err(msg) => return htmx_schedule_error_response(&msg),
    };
    let (id, enabled) = {
        let trimmed = form.id.trim();
        if trimmed.is_empty() {
            (generate_schedule_id(), true)
        } else {
            let existing_enabled = match db.get_scheduled_task(trimmed).await {
                Ok(Some(existing)) => existing.enabled,
                Ok(None) => true,
                Err(err) => {
                    warn!(error = %err, "Failed loading existing scheduled task for HTMX edit");
                    return htmx_schedule_error_response("Failed saving schedule.");
                }
            };
            (trimmed.to_owned(), existing_enabled)
        }
    };
    let cwd = {
        let trimmed = form.cwd.trim();
        if trimmed.is_empty() {
            resolve_query_cwd(&query).to_string_lossy().into_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let agent_id = {
        let trimmed = form.agent_id.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    };
    let input = UpsertScheduledTask {
        id,
        name: name.to_owned(),
        prompt: prompt.to_owned(),
        cron_expr: cron_expr.to_owned(),
        agent_id,
        cwd,
        reuse_session: form.reuse_session.is_some(),
        enabled,
        next_run_at: enabled.then_some(next_run),
    };
    if let Err(err) = db.upsert_scheduled_task(&input).await {
        warn!(error = %err, "Failed saving scheduled task via HTMX form");
        return htmx_schedule_error_response("Failed saving schedule.");
    }
    broadcast_client_refresh(&state.phone_action_tx, "refresh_schedules");
    let mut resp = render_schedules_response(&state, prefix_from_uri(&uri)).await;
    resp.headers_mut()
        .insert("HX-Trigger", HeaderValue::from_static("rsScheduleSaved"));
    resp
}

async fn partial_toggle_schedule_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(items) = db.list_scheduled_tasks().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Some(task) = items.into_iter().find(|t| t.id == id) {
        let next_enabled = !task.enabled;
        let next_run_at = if next_enabled {
            compute_next_run(&task.cron_expr, now_unix_secs()).ok()
        } else {
            None
        };
        let input = UpsertScheduledTask {
            id: task.id,
            name: task.name,
            prompt: task.prompt,
            cron_expr: task.cron_expr,
            agent_id: task.agent_id,
            cwd: task.cwd,
            reuse_session: task.reuse_session,
            enabled: next_enabled,
            next_run_at,
        };
        if let Err(err) = db.upsert_scheduled_task(&input).await {
            warn!(error = %err, "Failed toggling scheduled task");
        } else {
            broadcast_client_refresh(&state.phone_action_tx, "refresh_schedules");
        }
    }
    render_schedules_response(&state, prefix_from_uri(&uri)).await
}

async fn partial_delete_schedule_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match db.delete_scheduled_task(&id).await {
        Ok(true) => broadcast_client_refresh(&state.phone_action_tx, "refresh_schedules"),
        Ok(false) => {}
        Err(err) => warn!(error = %err, "Failed deleting scheduled task via HTMX"),
    }
    render_schedules_response(&state, prefix_from_uri(&uri)).await
}

async fn partial_run_schedule_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Err(msg) = state.scheduler.run_now(&id).await {
        return htmx_schedule_error_response(&msg);
    }
    render_schedules_response(&state, prefix_from_uri(&uri)).await
}
