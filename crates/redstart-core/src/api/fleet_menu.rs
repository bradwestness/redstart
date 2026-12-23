//! Shared typed REST API client and parsers for the unified fleet menu endpoints.

use serde_json::{Value, json};

use super::fleet_menu_models::{
    CoreFleetLaunchResult, CoreFleetSessionAgent, CoreFleetSessionHost, CoreFleetSessionHostError,
    CoreFleetSessionsSnapshot, CoreLaunchAgent, CoreLaunchHost, CoreLaunchTargetsSnapshot,
    CoreRemoteSessionMetaResult, CoreRepoHostLocation, CoreUnifiedLaunchRepo, CoreUnifiedSession,
};
use crate::RedstartError;
use crate::http_client::{
    MAX_JSON_RESPONSE_BYTES, block_on_http, core_http_get_json, core_http_post_json_checked,
    percent_encode, request_bytes_async,
};
use crate::workspace_api_models::{CoreDirectoryEntry, CoreDirectoryList};
use crate::workspace_api_parse::{
    opt_bool, opt_i32, opt_i64, opt_non_blank, opt_str_or, parse_string_list,
};

const FLEET_READ_TIMEOUT_MS: u64 = 10_000;
const FLEET_LAUNCH_TIMEOUT_MS: u64 = 20_000;
const MAX_FLEET_LIST_ITEMS: usize = 2_000;

fn opt_trimmed(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn opt_non_neg_u64(val: &Value, key: &str) -> u64 {
    val.get(key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        })
        .unwrap_or(0)
}

fn parse_deduped_fleet_agents(obj: &Value) -> Vec<CoreFleetSessionAgent> {
    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_labels = std::collections::HashSet::new();
    obj.get("agents")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let id = opt_trimmed(a, "id")?;
                    if id.starts_with("remote_") || !seen_ids.insert(id.clone()) {
                        return None;
                    }
                    let label = opt_non_blank(a, "label").unwrap_or_else(|| id.clone());
                    let norm_label = label.trim().to_lowercase();
                    if !norm_label.is_empty() && !seen_labels.insert(norm_label) {
                        return None;
                    }
                    Some(CoreFleetSessionAgent { id, label })
                })
                .collect()
        })
}

/// Parses a `GET /api/fleet/sessions` JSON payload.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_sessions(raw_json: &str) -> Option<CoreFleetSessionsSnapshot> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let hosts: Vec<_> = obj
        .get("hosts")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|h| {
                    let id = opt_trimmed(h, "host_id")?;
                    Some(CoreFleetSessionHost {
                        host_name: opt_str_or(h, "host_name", &id),
                        host_id: id,
                        is_self: opt_bool(h, "is_self", false),
                        reachable: opt_bool(h, "reachable", true),
                    })
                })
                .collect()
        });
    let agents = parse_deduped_fleet_agents(&obj);
    let sessions = obj
        .get("sessions")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_LIST_ITEMS)
                .filter_map(|s| {
                    let sid = opt_trimmed(s, "session_id")?;
                    let agent_id = opt_str_or(s, "agent_id", "");
                    let agent_label =
                        opt_non_blank(s, "agent_label").unwrap_or_else(|| agent_id.clone());
                    let active_turn_label =
                        s.get("active_turn").and_then(|t| opt_non_blank(t, "label"));
                    Some(CoreUnifiedSession {
                        host_id: opt_str_or(s, "host_id", ""),
                        host_name: opt_str_or(s, "host_name", ""),
                        host_web_url: opt_str_or(s, "host_web_url", ""),
                        host_ws_url: opt_str_or(s, "host_ws_url", ""),
                        is_self: opt_bool(s, "is_self", false),
                        agent_id,
                        agent_label,
                        session_id: sid,
                        title: opt_non_blank(s, "title"),
                        cwd: opt_non_blank(s, "cwd"),
                        updated_at: opt_i64(s, "updated_at", 0),
                        pinned: opt_bool(s, "pinned", false),
                        archived: opt_bool(s, "archived", false),
                        active_turn_label,
                        live_state: opt_non_blank(s, "live_state"),
                    })
                })
                .collect()
        });
    let errors = obj
        .get("errors")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let host_id = opt_trimmed(e, "host_id").unwrap_or_default();
                    let host_name = opt_trimmed(e, "host_name").unwrap_or_else(|| host_id.clone());
                    let error = opt_trimmed(e, "error")?;
                    if host_name.is_empty() {
                        return None;
                    }
                    Some(CoreFleetSessionHostError {
                        host_id,
                        host_name,
                        error,
                    })
                })
                .collect()
        });
    let has_multiple_hosts = opt_bool(&obj, "has_multiple_hosts", hosts.len() > 1);
    Some(CoreFleetSessionsSnapshot {
        self_host_id: opt_str_or(&obj, "self_host_id", ""),
        self_host_name: opt_str_or(&obj, "self_host_name", ""),
        has_multiple_hosts,
        hosts,
        agents,
        sessions,
        errors,
        catalog_rev: opt_non_neg_u64(&obj, "catalog_rev"),
    })
}

/// Fetches unified fleet sessions via `GET /api/fleet/sessions?limit=60&include_archived=...`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_fleet_sessions(
    ws_url: &str,
    token: Option<String>,
    include_archived: bool,
) -> Option<CoreFleetSessionsSnapshot> {
    let qs = format!("limit=60&include_archived={include_archived}");
    let raw = core_http_get_json(
        ws_url,
        token,
        "/api/fleet/sessions",
        &qs,
        FLEET_READ_TIMEOUT_MS,
    )?;
    core_parse_fleet_sessions(&raw)
}

/// Parses a `GET /api/fleet/launch-targets` JSON payload.
#[uniffi::export]
#[must_use]
pub fn core_parse_launch_targets(raw_json: &str) -> Option<CoreLaunchTargetsSnapshot> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let hosts: Vec<_> = obj
        .get("hosts")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|h| {
                    let host_id = opt_trimmed(h, "host_id")?;
                    let agents =
                        h.get("agents")
                            .and_then(Value::as_array)
                            .map_or_default(|a_arr| {
                                a_arr
                                    .iter()
                                    .filter_map(|a| {
                                        let id = opt_trimmed(a, "id")?;
                                        Some(CoreLaunchAgent {
                                            name: opt_non_blank(a, "name")
                                                .unwrap_or_else(|| id.clone()),
                                            id,
                                            running: opt_bool(a, "running", false),
                                            is_default: opt_bool(a, "is_default", false),
                                            remote_host_id: opt_non_blank(a, "remote_host_id"),
                                            remote_host_name: opt_non_blank(a, "remote_host_name"),
                                            remote_agent_id: opt_non_blank(a, "remote_agent_id"),
                                        })
                                    })
                                    .collect()
                            });
                    Some(CoreLaunchHost {
                        host_name: opt_str_or(h, "host_name", &host_id),
                        host_id,
                        is_self: opt_bool(h, "is_self", false),
                        role: opt_str_or(h, "role", "host"),
                        online: opt_bool(h, "online", false),
                        can_wake: opt_bool(h, "can_wake", false),
                        web_url: opt_str_or(h, "web_url", ""),
                        ws_url: opt_str_or(h, "ws_url", ""),
                        default_cwd: opt_non_blank(h, "default_cwd"),
                        agents,
                    })
                })
                .collect()
        });
    let repos = obj
        .get("repos")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|r| {
                    let key = opt_trimmed(r, "key")?;
                    let locations: Vec<CoreRepoHostLocation> = r
                        .get("locations")
                        .and_then(Value::as_array)
                        .map_or_default(|l_arr| {
                            l_arr
                                .iter()
                                .filter_map(|l| {
                                    let host_id = opt_trimmed(l, "host_id")?;
                                    let path = opt_trimmed(l, "path")?;
                                    Some(CoreRepoHostLocation {
                                        host_name: opt_str_or(l, "host_name", &host_id),
                                        host_id,
                                        is_self: opt_bool(l, "is_self", false),
                                        path,
                                        branch: opt_non_blank(l, "branch"),
                                        online: opt_bool(l, "online", false),
                                        can_wake: opt_bool(l, "can_wake", false),
                                        score: opt_i32(l, "score", 0),
                                        agents: parse_string_list(l, "agents"),
                                    })
                                })
                                .collect()
                        });
                    let first_host_id = locations.first()?.host_id.clone();
                    Some(CoreUnifiedLaunchRepo {
                        name: opt_str_or(r, "name", &key),
                        key,
                        git_remote_url: opt_non_blank(r, "git_remote_url"),
                        recommended_host_id: opt_str_or(r, "recommended_host_id", &first_host_id),
                        locations,
                    })
                })
                .collect()
        });
    let has_multiple_hosts = opt_bool(&obj, "has_multiple_hosts", hosts.len() > 1);
    Some(CoreLaunchTargetsSnapshot {
        self_host_id: opt_str_or(&obj, "self_host_id", ""),
        self_host_name: opt_str_or(&obj, "self_host_name", ""),
        has_multiple_hosts,
        hosts,
        repos,
    })
}

/// Fetches fleet launch targets via `GET /api/fleet/launch-targets`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_launch_targets(
    ws_url: &str,
    token: Option<String>,
) -> Option<CoreLaunchTargetsSnapshot> {
    let raw = core_http_get_json(
        ws_url,
        token,
        "/api/fleet/launch-targets",
        "",
        FLEET_READ_TIMEOUT_MS,
    )?;
    core_parse_launch_targets(&raw)
}

/// Parses a `/api/fleet/dirs` or `/workspace/dirs` JSON payload into [`CoreDirectoryList`].
#[uniffi::export]
#[must_use]
pub fn core_parse_directory_list(raw_json: &str) -> Option<CoreDirectoryList> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let entries = obj
        .get("entries")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let name = opt_trimmed(e, "name")?;
                    let path = opt_trimmed(e, "path")?;
                    Some(CoreDirectoryEntry {
                        name,
                        path,
                        is_git_repo: opt_bool(e, "is_git_repo", false),
                    })
                })
                .collect()
        });
    Some(CoreDirectoryList {
        current_dir: opt_non_blank(&obj, "current_dir").unwrap_or_else(|| "/".to_owned()),
        parent_dir: opt_non_blank(&obj, "parent_dir"),
        filter: opt_str_or(&obj, "filter", ""),
        exists: opt_bool(&obj, "exists", false),
        entries,
    })
}

/// Browses directories on a self or remote fleet host via `GET /api/fleet/dirs`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_host_directories(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    path: Option<String>,
) -> Option<CoreDirectoryList> {
    let clean_host = host_id.trim();
    if clean_host.is_empty() {
        return None;
    }
    let mut qs = format!("host_id={}", percent_encode(clean_host));
    if let Some(p) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        qs.push_str("&path=");
        qs.push_str(&percent_encode(p));
    }
    let raw = core_http_get_json(ws_url, token, "/api/fleet/dirs", &qs, FLEET_READ_TIMEOUT_MS)?;
    core_parse_directory_list(&raw)
}

/// Parses a `POST /api/fleet/launch` JSON response.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_launch_result(raw_json: &str) -> Option<CoreFleetLaunchResult> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(CoreFleetLaunchResult {
        is_self: opt_bool(&obj, "is_self", false),
        host_id: opt_str_or(&obj, "host_id", ""),
        host_name: opt_str_or(&obj, "host_name", ""),
        host_web_url: opt_str_or(&obj, "host_web_url", ""),
        host_ws_url: opt_str_or(&obj, "host_ws_url", ""),
        agent_id: opt_str_or(&obj, "agent_id", ""),
        session_id: opt_non_blank(&obj, "session_id"),
        cwd: opt_str_or(&obj, "cwd", ""),
        waking: opt_bool(&obj, "waking", false),
    })
}

/// Launches (or wakes) a session on any fleet host via `POST /api/fleet/launch`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_launch_fleet_session(
    ws_url: &str,
    token: Option<String>,
    host_id: Option<String>,
    agent_id: Option<String>,
    cwd: Option<String>,
) -> Result<CoreFleetLaunchResult, RedstartError> {
    let mut payload = json!({ "wake_if_offline": true });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(v) = host_id.filter(|s| !s.trim().is_empty()) {
            obj.insert("host_id".to_owned(), Value::String(v));
        }
        if let Some(v) = agent_id.filter(|s| !s.trim().is_empty()) {
            obj.insert("agent_id".to_owned(), Value::String(v));
        }
        if let Some(v) = cwd.filter(|s| !s.trim().is_empty()) {
            obj.insert("cwd".to_owned(), Value::String(v));
        }
    }
    let raw = core_http_post_json_checked(
        ws_url,
        token,
        "/api/fleet/launch",
        &payload.to_string(),
        FLEET_LAUNCH_TIMEOUT_MS,
    )?;
    core_parse_fleet_launch_result(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Invalid launch response".to_owned(),
    })
}

/// Parses a `POST /api/fleet/sessions/meta` JSON response with requested fallback values.
#[uniffi::export]
#[must_use]
pub fn core_parse_remote_session_meta(
    raw_json: &str,
    requested_pinned: Option<bool>,
    requested_archived: Option<bool>,
) -> CoreRemoteSessionMetaResult {
    let obj = serde_json::from_str::<Value>(raw_json).ok();
    let pinned = obj
        .as_ref()
        .and_then(|v| v.get("pinned").and_then(Value::as_bool))
        .or(requested_pinned);
    let archived = obj
        .as_ref()
        .and_then(|v| v.get("archived").and_then(Value::as_bool))
        .or(requested_archived);
    CoreRemoteSessionMetaResult { pinned, archived }
}

/// Async `POST /api/fleet/sessions/meta` used by `ClientCoreActor`'s per-key FIFO runner.
pub(crate) async fn update_remote_session_meta_async(
    ws_url: String,
    token: Option<String>,
    host_id: String,
    session_id: String,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Result<CoreRemoteSessionMetaResult, RedstartError> {
    let clean_host = host_id.trim();
    let clean_sid = session_id.trim();
    if clean_host.is_empty() || clean_sid.is_empty() {
        return Err(RedstartError::RequestFailed {
            reason: "host_id and session_id are required".to_owned(),
        });
    }
    if pinned.is_none() && archived.is_none() {
        return Err(RedstartError::RequestFailed {
            reason: "at least one metadata field is required".to_owned(),
        });
    }
    let mut payload = json!({
        "host_id": clean_host,
        "session_id": clean_sid,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(p) = pinned {
            obj.insert("pinned".to_owned(), Value::Bool(p));
        }
        if let Some(a) = archived {
            obj.insert("archived".to_owned(), Value::Bool(a));
        }
    }
    let bytes = request_bytes_async(
        ws_url,
        token,
        reqwest::Method::POST,
        "/api/fleet/sessions/meta".to_owned(),
        String::new(),
        Some(payload.to_string()),
        FLEET_READ_TIMEOUT_MS,
        Some(MAX_JSON_RESPONSE_BYTES),
        true,
    )
    .await
    .map_err(RedstartError::from)?;
    let raw = String::from_utf8(bytes).map_err(|_| RedstartError::RequestFailed {
        reason: "Invalid UTF-8 response".to_owned(),
    })?;
    if !serde_json::from_str::<Value>(&raw).is_ok_and(|v| v.is_object()) {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid session metadata response".to_owned(),
        });
    }
    Ok(core_parse_remote_session_meta(&raw, pinned, archived))
}

/// Updates pin/archive metadata on a remote fleet host via `POST /api/fleet/sessions/meta`.
#[uniffi::export]
pub fn core_update_remote_session_meta(
    ws_url: &str,
    token: Option<String>,
    host_id: &str,
    session_id: &str,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Result<CoreRemoteSessionMetaResult, RedstartError> {
    block_on_http(update_remote_session_meta_async(
        ws_url.to_owned(),
        token,
        host_id.to_owned(),
        session_id.to_owned(),
        pinned,
        archived,
    ))
}
