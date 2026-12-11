//! Shared typed REST API client for schedules, session metadata, client state, FTS5 search,
//! and active-turn polling endpoints.

use serde_json::{Value, json};

use crate::RedstartError;
use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, core_http_delete, core_http_get_json, core_http_post_json,
    core_http_post_json_checked, percent_encode,
};
use crate::workspace_api_models::{
    CoreActiveTurn, CoreClientState, CoreKeyValuePair, CoreScheduledTask, CoreSessionMetaLists,
};
use crate::workspace_api_parse::{opt_bool, opt_i64, opt_non_blank, parse_scheduled_task};

/// Fetches `/api/schedules`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_schedules(ws_url: &str, token: Option<String>) -> Option<Vec<CoreScheduledTask>> {
    let raw = core_http_get_json(ws_url, token, "/api/schedules", "", DEFAULT_READ_TIMEOUT_MS)?;
    let arr: Vec<Value> = serde_json::from_str(&raw).ok()?;
    Some(arr.iter().filter_map(parse_scheduled_task).collect())
}

/// Creates or updates a scheduled task via `POST /api/schedules`.
#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_save_schedule(
    ws_url: &str,
    token: Option<String>,
    id: Option<String>,
    name: &str,
    prompt: &str,
    cron_expr: &str,
    agent_id: Option<String>,
    cwd: &str,
    reuse_session: bool,
    enabled: bool,
) -> Result<CoreScheduledTask, RedstartError> {
    let mut payload = json!({
        "name": name,
        "prompt": prompt,
        "cron_expr": cron_expr,
        "cwd": cwd,
        "reuse_session": reuse_session,
        "enabled": enabled,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(id_val) = id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("id".to_owned(), Value::String(id_val.to_owned()));
        }
        if let Some(aid) = agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("agent_id".to_owned(), Value::String(aid.to_owned()));
        }
    }
    let raw = core_http_post_json_checked(
        ws_url,
        token,
        "/api/schedules",
        &payload.to_string(),
        DEFAULT_READ_TIMEOUT_MS,
    )?;
    let val: Value = serde_json::from_str(&raw).map_err(|err| RedstartError::RequestFailed {
        reason: err.to_string(),
    })?;
    parse_scheduled_task(&val).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Invalid schedule response".to_owned(),
    })
}

/// Deletes a scheduled task via `DELETE /api/schedules/{id}`.
#[uniffi::export]
#[must_use]
pub fn core_delete_schedule(ws_url: &str, token: Option<String>, id: &str) -> bool {
    let endpoint = format!("/api/schedules/{}", percent_encode(id));
    core_http_delete(ws_url, token, &endpoint)
}

/// Triggers an immediate scheduled task run via `POST /api/schedules/{id}/run`.
#[uniffi::export]
pub fn core_run_schedule_now(
    ws_url: &str,
    token: Option<String>,
    id: &str,
) -> Result<CoreScheduledTask, RedstartError> {
    let endpoint = format!("/api/schedules/{}/run", percent_encode(id));
    let raw = core_http_post_json_checked(ws_url, token, &endpoint, "{}", DEFAULT_READ_TIMEOUT_MS)?;
    let val: Value = serde_json::from_str(&raw).map_err(|err| RedstartError::RequestFailed {
        reason: err.to_string(),
    })?;
    parse_scheduled_task(&val).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Invalid schedule response".to_owned(),
    })
}

/// Fetches pinned and archived session ID lists from `/api/meta`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_session_meta(
    ws_url: &str,
    token: Option<String>,
) -> Option<CoreSessionMetaLists> {
    let raw = core_http_get_json(ws_url, token, "/api/meta", "", DEFAULT_READ_TIMEOUT_MS)?;
    let arr: Vec<Value> = serde_json::from_str(&raw).ok()?;
    let mut pinned = Vec::new();
    let mut archived = Vec::new();
    for o in &arr {
        let Some(sid) = opt_non_blank(o, "session_id") else {
            continue;
        };
        if opt_bool(o, "pinned", false) {
            pinned.push(sid.clone());
        }
        if opt_bool(o, "archived", false) {
            archived.push(sid);
        }
    }
    Some(CoreSessionMetaLists { pinned, archived })
}

/// Upserts session pin/archive/title metadata via `POST /api/meta`.
#[uniffi::export]
#[must_use]
pub fn core_upsert_session_meta(
    ws_url: &str,
    token: Option<String>,
    session_id: &str,
    pinned: Option<bool>,
    archived: Option<bool>,
    title: Option<String>,
) -> bool {
    let mut payload = json!({ "session_id": session_id });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(p) = pinned {
            obj.insert("pinned".to_owned(), Value::Bool(p));
        }
        if let Some(a) = archived {
            obj.insert("archived".to_owned(), Value::Bool(a));
        }
        if let Some(t) = title {
            obj.insert("title".to_owned(), Value::String(t));
        }
    }
    core_http_post_json(
        ws_url,
        token,
        "/api/meta",
        &payload.to_string(),
        DEFAULT_READ_TIMEOUT_MS,
    )
    .is_some()
}

/// Fetches persisted cross-client state from `/api/state`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_client_state(ws_url: &str, token: Option<String>) -> Option<CoreClientState> {
    let raw = core_http_get_json(ws_url, token, "/api/state", "", DEFAULT_READ_TIMEOUT_MS)?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let last_sessions_by_agent = obj
        .get("last_sessions_by_agent")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| {
                    let val = v.as_str().filter(|s| !s.trim().is_empty())?;
                    if k.trim().is_empty() {
                        None
                    } else {
                        Some(CoreKeyValuePair {
                            key: k.clone(),
                            value: val.to_owned(),
                        })
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CoreClientState {
        active_agent_id: opt_non_blank(&obj, "active_agent_id"),
        active_session_id: opt_non_blank(&obj, "active_session_id"),
        active_cwd: opt_non_blank(&obj, "active_cwd"),
        last_sessions_by_agent,
        busy_send_mode: opt_non_blank(&obj, "busy_send_mode"),
    })
}

/// Saves persisted cross-client state via `POST /api/state`.
#[uniffi::export]
#[must_use]
pub fn core_save_client_state(
    ws_url: &str,
    token: Option<String>,
    active_agent_id: Option<String>,
    active_session_id: Option<String>,
    active_cwd: Option<String>,
    busy_send_mode: Option<String>,
) -> bool {
    let mut map = serde_json::Map::new();
    if let Some(v) = active_agent_id.filter(|s| !s.trim().is_empty()) {
        map.insert("active_agent_id".to_owned(), Value::String(v));
    }
    if let Some(v) = active_session_id.filter(|s| !s.trim().is_empty()) {
        map.insert("active_session_id".to_owned(), Value::String(v));
    }
    if let Some(v) = active_cwd.filter(|s| !s.trim().is_empty()) {
        map.insert("active_cwd".to_owned(), Value::String(v));
    }
    if let Some(v) = busy_send_mode.filter(|s| !s.trim().is_empty()) {
        map.insert("busy_send_mode".to_owned(), Value::String(v));
    }
    core_http_post_json(
        ws_url,
        token,
        "/api/state",
        &Value::Object(map).to_string(),
        DEFAULT_READ_TIMEOUT_MS,
    )
    .is_some()
}

/// Searches server FTS5 session transcripts via `/api/search`.
#[uniffi::export]
#[must_use]
pub fn core_search_server_sessions(
    ws_url: &str,
    token: Option<String>,
    query: &str,
) -> Option<Vec<CoreKeyValuePair>> {
    let qs = format!("q={}", percent_encode(query));
    let raw = core_http_get_json(ws_url, token, "/api/search", &qs, DEFAULT_READ_TIMEOUT_MS)?;
    let arr: Vec<Value> = serde_json::from_str(&raw).ok()?;
    Some(
        arr.iter()
            .filter_map(|o| {
                let sid = opt_non_blank(o, "session_id")?;
                let snippet = opt_non_blank(o, "snippet")?;
                Some(CoreKeyValuePair {
                    key: sid,
                    value: snippet,
                })
            })
            .collect(),
    )
}

/// Fetches currently running turns from `/api/active-turns`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_active_turns(ws_url: &str, token: Option<String>) -> Option<Vec<CoreActiveTurn>> {
    let raw = core_http_get_json(
        ws_url,
        token,
        "/api/active-turns",
        "",
        DEFAULT_READ_TIMEOUT_MS,
    )?;
    let arr: Vec<Value> = serde_json::from_str(&raw).ok()?;
    Some(
        arr.iter()
            .filter_map(|o| {
                let session_id = opt_non_blank(o, "session_id")?;
                Some(CoreActiveTurn {
                    agent_id: opt_non_blank(o, "agent_id").unwrap_or_default(),
                    session_id,
                    label: opt_non_blank(o, "label").unwrap_or_else(|| "Working…".to_owned()),
                    started_at: opt_i64(o, "started_at", 0),
                })
            })
            .collect(),
    )
}
