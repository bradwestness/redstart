use std::collections::HashMap;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Form, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{delete, get, post};
use maud::html;
use serde::Deserialize;

use crate::attention_resolve::{
    ResolveElicitationInput, ResolvePermissionInput, resolve_attention_elicitation,
    resolve_attention_permission,
};
use crate::fleet_aggregate::{
    collect_fleet_inbox, collect_fleet_schedules, collect_fleet_search, effective_self_identity,
};
use crate::fleet_client::{
    mark_peer_read, resolve_peer_elicitation, resolve_peer_permission, run_peer_schedule,
};
use crate::fleet_inbox_routes::{resolve_fleet_run, toggle_fleet_schedule};
use crate::fleet_inbox_waits::{FleetWaitActionRequest, resolve_fleet_wait};
use crate::fleet_routes::{is_self_target, resolve_target_peer};
use crate::server::{RouterState, is_authorized};
use crate::web_fleet_health_routes::{
    fleet_del_peer_html, fleet_health_html, fleet_save_peer_html, fleet_sync_html,
    fleet_update_html,
};
use crate::web_fleet_partial::{
    render_fleet_inbox_partial, render_fleet_schedules_partial, render_fleet_search_partial,
};

const FLEET_FORM_LIMIT: usize = 32 * 1024;

#[derive(Debug, Deserialize)]
struct PermForm {
    host_id: String,
    agent_id: String,
    session_id: String,
    request_id_json: String,
    #[serde(default)]
    option_id: Option<String>,
    #[serde(default)]
    cancelled: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ElicitForm {
    host_id: String,
    agent_id: String,
    session_id: String,
    request_id_json: String,
    action: String,
}

#[derive(Debug, Deserialize)]
struct ReadForm {
    host_id: String,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RunActionForm {
    host_id: String,
    run_id: String,
    action: String,
}

#[derive(Debug, Deserialize)]
struct WaitActionForm {
    host_id: String,
    wait_id: String,
    action: String,
    #[serde(default)]
    approved: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    selected_option: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ToggleForm {
    enabled: String,
}

/// Returns Axum HTMX partial routes for `/partials/fleet/*` (mirrored under `/acp/partials/fleet/*`).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .nest("/partials/fleet", sub_routes(""))
        .nest("/acp/partials/fleet", sub_routes("/acp"))
}

fn sub_routes(prefix: &'static str) -> Router<RouterState> {
    Router::new()
        .route(
            "/inbox",
            get(move |s, h, q| fleet_inbox_html(s, h, q, prefix)),
        )
        .route(
            "/inbox/permission",
            post(move |s, h, q, f| fleet_perm_html(s, h, q, f, prefix)),
        )
        .route(
            "/inbox/elicitation",
            post(move |s, h, q, f| fleet_elicit_html(s, h, q, f, prefix)),
        )
        .route(
            "/inbox/read",
            post(move |s, h, q, f| fleet_read_html(s, h, q, f, prefix)),
        )
        .route(
            "/inbox/run",
            post(move |s, h, q, f| fleet_run_html(s, h, q, f, prefix)),
        )
        .route(
            "/inbox/wait",
            post(move |s, h, q, f| fleet_wait_html(s, h, q, f, prefix)),
        )
        .route(
            "/health",
            get(move |s, h, q| fleet_health_html(s, h, q, prefix)),
        )
        .route(
            "/peers",
            post(move |s, h, q, f| fleet_save_peer_html(s, h, q, f, prefix)),
        )
        .route(
            "/peers/{id}",
            delete(move |s, h, q, p| fleet_del_peer_html(s, h, q, p, prefix)),
        )
        .route(
            "/update",
            post(move |s, h, q, f| fleet_update_html(s, h, q, f, prefix)),
        )
        .route("/sync", post(fleet_sync_html))
        .route(
            "/schedules",
            get(move |s, h, q| fleet_schedules_html(s, h, q, prefix)),
        )
        .route(
            "/schedules/{host_id}/{id}/run",
            post(move |s, h, q, p| fleet_sched_run_html(s, h, q, p, prefix)),
        )
        .route(
            "/schedules/{host_id}/{id}/toggle",
            post(move |s, h, q, p, f| fleet_sched_toggle_html(s, h, q, p, f, prefix)),
        )
        .route(
            "/search",
            get(move |s, h, q| fleet_search_html(s, h, q, prefix)),
        )
        .layer(DefaultBodyLimit::max(FLEET_FORM_LIMIT))
}

pub(crate) fn check_auth(
    state: &RouterState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Result<(), axum::response::Response> {
    if is_authorized(state.app.token.as_deref(), headers, query) {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Html(html! { div class="rs-host-error" { "Unauthorized" } }.into_string()),
        )
            .into_response())
    }
}

async fn fleet_inbox_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let inbox = collect_fleet_inbox(&state).await;
    Html(render_fleet_inbox_partial(&inbox, prefix, None).into_string()).into_response()
}

async fn fleet_perm_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<PermForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let input = ResolvePermissionInput {
        agent_id: form.agent_id,
        session_id: form.session_id,
        request_id_json: form.request_id_json,
        option_id: form.option_id.filter(|s| !s.is_empty()),
        cancelled: form
            .cancelled
            .as_deref()
            .is_some_and(|v| v == "true" || v == "1"),
    };
    let fb = if is_self_target(&state, &form.host_id) {
        match resolve_attention_permission(&state, &input).await {
            Ok(()) => "Permission decision sent.".to_owned(),
            Err(e) => format!("Permission failed: {e:?}"),
        }
    } else if let Ok(peer) = resolve_target_peer(&state, &form.host_id).await {
        let sid = effective_self_identity(&state).host_id;
        match resolve_peer_permission(&peer, &input, Some(&sid)).await {
            Ok(_) => format!("Sent decision to {}.", peer.name),
            Err(e) => format!("Failed on {}: {e}", peer.name),
        }
    } else {
        "Target host not found.".to_owned()
    };
    let inbox = collect_fleet_inbox(&state).await;
    Html(render_fleet_inbox_partial(&inbox, prefix, Some(&fb)).into_string()).into_response()
}

async fn fleet_elicit_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<ElicitForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let input = ResolveElicitationInput {
        agent_id: form.agent_id,
        session_id: form.session_id,
        request_id_json: form.request_id_json,
        action: form.action,
        content: None,
    };
    let fb = if is_self_target(&state, &form.host_id) {
        match resolve_attention_elicitation(&state, &input).await {
            Ok(()) => "Elicitation response sent.".to_owned(),
            Err(e) => format!("Failed: {e:?}"),
        }
    } else if let Ok(peer) = resolve_target_peer(&state, &form.host_id).await {
        let sid = effective_self_identity(&state).host_id;
        match resolve_peer_elicitation(&peer, &input, Some(&sid)).await {
            Ok(_) => format!("Sent response to {}.", peer.name),
            Err(e) => format!("Failed on {}: {e}", peer.name),
        }
    } else {
        "Target host not found.".to_owned()
    };
    let inbox = collect_fleet_inbox(&state).await;
    Html(render_fleet_inbox_partial(&inbox, prefix, Some(&fb)).into_string()).into_response()
}

async fn fleet_read_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<ReadForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    if is_self_target(&state, &form.host_id) {
        if let Some(db) = state.db.get() {
            let now_ms = chrono::Utc::now().timestamp_millis();
            if let Some(sid) = form.session_id.as_deref().filter(|s| !s.is_empty()) {
                let _ = db.mark_session_read(sid, now_ms).await;
            } else {
                let _ = db.mark_all_sessions_read(now_ms).await;
            }
        }
    } else if let Ok(peer) = resolve_target_peer(&state, &form.host_id).await {
        let self_id = effective_self_identity(&state).host_id;
        let _ = mark_peer_read(&peer, form.session_id.as_deref(), Some(&self_id)).await;
    }
    let inbox = collect_fleet_inbox(&state).await;
    Html(render_fleet_inbox_partial(&inbox, prefix, Some("Marked as read.")).into_string())
        .into_response()
}

async fn fleet_run_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<RunActionForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let fb = match resolve_fleet_run(&state, &form.host_id, &form.run_id, &form.action).await {
        Ok(msg) => msg,
        Err((_, axum::Json(val))) => val
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Interrupted run action failed.")
            .to_owned(),
    };
    let inbox = collect_fleet_inbox(&state).await;
    Html(render_fleet_inbox_partial(&inbox, prefix, Some(&fb)).into_string()).into_response()
}

async fn fleet_wait_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<WaitActionForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let approved = form.approved.as_deref().and_then(|v| {
        if v.eq_ignore_ascii_case("true") || v == "1" {
            Some(true)
        } else if v.eq_ignore_ascii_case("false") || v == "0" {
            Some(false)
        } else {
            None
        }
    });
    let req = FleetWaitActionRequest {
        host_id: form.host_id,
        wait_id: form.wait_id,
        action: form.action,
        approved,
        text: form.text.filter(|s| !s.trim().is_empty()),
        selected_option: form.selected_option.filter(|s| !s.trim().is_empty()),
    };
    let fb = match resolve_fleet_wait(&state, &req).await {
        Ok(msg) => msg,
        Err((_, axum::Json(val))) => val
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Parked run action failed.")
            .to_owned(),
    };
    let inbox = collect_fleet_inbox(&state).await;
    Html(render_fleet_inbox_partial(&inbox, prefix, Some(&fb)).into_string()).into_response()
}

async fn fleet_schedules_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let resp = collect_fleet_schedules(&state).await;
    Html(render_fleet_schedules_partial(&resp, prefix, None).into_string()).into_response()
}

async fn fleet_sched_run_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath((host_id, id)): AxumPath<(String, String)>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let fb = if is_self_target(&state, &host_id) {
        match state.scheduler.run_now(&id).await {
            Ok(_task) => "Triggered schedule run.".to_owned(),
            Err(e) => format!("Run failed: {e}"),
        }
    } else if let Ok(peer) = resolve_target_peer(&state, &host_id).await {
        let sid = effective_self_identity(&state).host_id;
        match run_peer_schedule(&peer, &id, Some(&sid)).await {
            Ok(_) => format!("Triggered schedule on {}.", peer.name),
            Err(e) => format!("Failed on {}: {e}", peer.name),
        }
    } else {
        "Target host not found.".to_owned()
    };
    let resp = collect_fleet_schedules(&state).await;
    Html(render_fleet_schedules_partial(&resp, prefix, Some(&fb)).into_string()).into_response()
}

async fn fleet_sched_toggle_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    AxumPath((host_id, id)): AxumPath<(String, String)>,
    Form(form): Form<ToggleForm>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let enabled = form.enabled == "true" || form.enabled == "1";
    let fb = match toggle_fleet_schedule(&state, &host_id, &id, enabled).await {
        Ok(_) => "Updated schedule.".to_owned(),
        Err(_) => "Could not update schedule.".to_owned(),
    };
    let resp = collect_fleet_schedules(&state).await;
    Html(render_fleet_schedules_partial(&resp, prefix, Some(&fb)).into_string()).into_response()
}

async fn fleet_search_html(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    prefix: &'static str,
) -> axum::response::Response {
    if let Err(r) = check_auth(&state, &headers, &query) {
        return r;
    }
    let q = query.get("q").map_or("", String::as_str);
    let resp = collect_fleet_search(&state, q, 12).await;
    Html(render_fleet_search_partial(&resp, prefix).into_string()).into_response()
}
