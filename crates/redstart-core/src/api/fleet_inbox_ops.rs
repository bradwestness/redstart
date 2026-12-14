//! Shared typed REST API client for Fleet Inbox, Schedules, and Search (`/api/fleet/*`).

use serde_json::{Map, Value, json};

use super::attention_models::CoreParkedWaitActionRequest;
use super::fleet_ops::{FLEET_READ_TIMEOUT_MS, MAX_FLEET_RESPONSE_BYTES, post_fleet_unit};
use super::fleet_ops_models::{
    CoreFleetInboxResult, CoreFleetPermissionPayload, CoreFleetSchedulesResult,
    CoreFleetSearchResult,
};
use super::fleet_ops_parse::{
    core_parse_fleet_inbox, core_parse_fleet_schedules, core_parse_fleet_search,
};
use crate::RedstartError;
use crate::http_client::{encode_path_segment, get_json_with_cap, percent_encode};

/// Fetches aggregated Needs Attention Inbox across the fleet via `GET /api/fleet/inbox`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_fleet_inbox(ws_url: &str, token: Option<String>) -> Option<CoreFleetInboxResult> {
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/inbox",
        "",
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    core_parse_fleet_inbox(&raw)
}

/// Proxies a permission decision to a fleet host via `POST /api/fleet/inbox/permission`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_respond_fleet_permission(
    ws_url: &str,
    token: Option<String>,
    payload: CoreFleetPermissionPayload,
) -> Result<(), RedstartError> {
    let mut map = Map::new();
    map.insert("host_id".to_owned(), json!(payload.host_id));
    map.insert("agent_id".to_owned(), json!(payload.agent_id));
    map.insert("session_id".to_owned(), json!(payload.session_id));
    map.insert("request_id_json".to_owned(), json!(payload.request_id_json));
    if let Some(opt) = payload
        .option_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("option_id".to_owned(), json!(opt));
    }
    map.insert("cancelled".to_owned(), json!(payload.cancelled));
    post_fleet_unit(
        ws_url,
        token.as_deref(),
        "/api/fleet/inbox/permission",
        &Value::Object(map).to_string(),
    )
}

/// Proxies an elicitation response to a fleet host via `POST /api/fleet/inbox/elicitation`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_respond_fleet_elicitation(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    agent_id: &str,
    session_id: &str,
    request_id_json: &str,
    action: &str,
) -> Result<(), RedstartError> {
    let body = json!({
        "host_id": host_id,
        "agent_id": agent_id,
        "session_id": session_id,
        "request_id_json": request_id_json,
        "action": action,
    });
    post_fleet_unit(
        ws_url,
        token.as_deref(),
        "/api/fleet/inbox/elicitation",
        &body.to_string(),
    )
}

/// Marks inbox items read on a fleet host via `POST /api/fleet/inbox/read`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_mark_fleet_read(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    session_id: Option<String>,
) -> Result<(), RedstartError> {
    let mut map = Map::new();
    map.insert("host_id".to_owned(), json!(host_id));
    if let Some(sid) = session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        map.insert("session_id".to_owned(), json!(sid));
    }
    post_fleet_unit(
        ws_url,
        token.as_deref(),
        "/api/fleet/inbox/read",
        &Value::Object(map).to_string(),
    )
}

/// Resolves an interrupted durable run on a fleet host via `POST /api/fleet/inbox/run`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_resolve_fleet_run(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    run_id: &str,
    action: &str,
) -> Result<(), RedstartError> {
    let clean = action.trim().to_ascii_lowercase();
    if !matches!(clean.as_str(), "resume" | "rewind-retry" | "cancel") {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid run action".to_owned(),
        });
    }
    let body = json!({
        "host_id": host_id,
        "run_id": run_id.trim(),
        "action": clean,
    });
    post_fleet_unit(
        ws_url,
        token.as_deref(),
        "/api/fleet/inbox/run",
        &body.to_string(),
    )
}

/// Resolves a parked durable wait on a fleet host via `POST /api/fleet/inbox/wait`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_resolve_fleet_wait(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    wait_id: &str,
    request: CoreParkedWaitActionRequest,
) -> Result<(), RedstartError> {
    let clean = request.action.trim().to_ascii_lowercase();
    if !matches!(clean.as_str(), "respond" | "wake" | "cancel") {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid wait action".to_owned(),
        });
    }
    let mut map = Map::new();
    map.insert("host_id".to_owned(), json!(host_id));
    map.insert("wait_id".to_owned(), json!(wait_id.trim()));
    map.insert("action".to_owned(), json!(clean));
    if clean == "respond" {
        if let Some(approved) = request.approved {
            map.insert("approved".to_owned(), json!(approved));
        }
        if let Some(text) = request.text.as_deref().filter(|s| !s.trim().is_empty()) {
            map.insert("text".to_owned(), json!(text));
        }
        if let Some(opt) = request
            .selected_option
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            map.insert("selected_option".to_owned(), json!(opt));
        }
    }
    post_fleet_unit(
        ws_url,
        token.as_deref(),
        "/api/fleet/inbox/wait",
        &Value::Object(map).to_string(),
    )
}

/// Fetches fleet-wide scheduled tasks via `GET /api/fleet/schedules`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_fleet_schedules(
    ws_url: &str,
    token: Option<String>,
) -> Option<CoreFleetSchedulesResult> {
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/schedules",
        "",
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    core_parse_fleet_schedules(&raw)
}

/// Triggers an immediate run of a scheduled task on a fleet host.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_run_fleet_schedule(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    schedule_id: &str,
) -> Result<(), RedstartError> {
    let (Some(h), Some(s)) = (
        encode_path_segment(host_id),
        encode_path_segment(schedule_id),
    ) else {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid host or schedule ID".to_owned(),
        });
    };
    let endpoint = format!("/api/fleet/schedules/{h}/{s}/run");
    post_fleet_unit(ws_url, token.as_deref(), &endpoint, "{}")
}

/// Toggles enabled state of a scheduled task on a fleet host.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_toggle_fleet_schedule(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    schedule_id: &str,
    enabled: bool,
) -> Result<(), RedstartError> {
    let (Some(h), Some(s)) = (
        encode_path_segment(host_id),
        encode_path_segment(schedule_id),
    ) else {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid host or schedule ID".to_owned(),
        });
    };
    let endpoint = format!("/api/fleet/schedules/{h}/{s}/toggle");
    let body = json!({ "enabled": enabled }).to_string();
    post_fleet_unit(ws_url, token.as_deref(), &endpoint, &body)
}

/// Searches session history across the fleet via `GET /api/fleet/search`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_search_fleet(
    ws_url: &str,
    token: Option<String>,
    query: &str,
) -> Option<CoreFleetSearchResult> {
    let q = query.trim();
    if q.chars().count() < 2 {
        return Some(CoreFleetSearchResult {
            hits: Vec::new(),
            searched_hosts: 0,
        });
    }
    let qs = format!("q={}&limit=12", percent_encode(q));
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/search",
        &qs,
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    core_parse_fleet_search(&raw)
}
