//! Shared typed REST API client and parsers for worktree teleport & cross-OS matrix verification.

use serde_json::{Map, Value, json};

use super::teleport_models::{
    CoreMatrixCommandPreset, CoreMatrixLegResult, CoreMatrixRunSnapshot, CoreMatrixTargetHost,
    CoreMatrixTargetsSnapshot, CorePulledMatrixArtifact, CoreStartMatrixRunRequest,
    CoreTeleportResult, CoreTeleportWorktreeRequest,
};
use crate::RedstartError;
use crate::http_client::{
    encode_path_segment, get_json_checked_with_cap, percent_encode, post_json_checked_with_cap,
};
use crate::workspace_api_parse::{opt_bool, opt_i32, opt_i64, opt_str_or};

const TELEPORT_READ_TIMEOUT_MS: u64 = 120_000;
const MAX_TELEPORT_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_MATRIX_HOSTS: usize = 64;
const MAX_MATRIX_PRESETS: usize = 64;
const MAX_MATRIX_LEGS: usize = 64;
const MAX_MATRIX_ARTIFACTS: usize = 64;
const MAX_HOST_AGENTS: usize = 64;

fn opt_non_null_str(obj: &Value, key: &str) -> Option<String> {
    let raw = obj.get(key)?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        None
    } else {
        Some(raw.to_owned())
    }
}

fn parse_target_hosts(arr: Option<&Vec<Value>>) -> Vec<CoreMatrixTargetHost> {
    let Some(arr) = arr else {
        return Vec::new();
    };
    arr.iter()
        .take(MAX_MATRIX_HOSTS)
        .filter(|v| v.is_object())
        .map(|o| {
            let agents = o
                .get("agents")
                .and_then(Value::as_array)
                .map_or_default(|a| {
                    a.iter()
                        .take(MAX_HOST_AGENTS)
                        .filter_map(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(ToOwned::to_owned)
                        .collect()
                });
            CoreMatrixTargetHost {
                host_id: opt_str_or(o, "host_id", ""),
                host_name: opt_str_or(o, "host_name", ""),
                host_web_url: opt_str_or(o, "host_web_url", ""),
                is_self: opt_bool(o, "is_self", false),
                online: opt_bool(o, "online", false),
                os: opt_str_or(o, "os", "unknown"),
                arch: opt_str_or(o, "arch", "unknown"),
                has_repo: opt_bool(o, "has_repo", false),
                repo_path: opt_non_null_str(o, "repo_path"),
                agents,
            }
        })
        .collect()
}

fn parse_presets(arr: Option<&Vec<Value>>) -> Vec<CoreMatrixCommandPreset> {
    let Some(arr) = arr else {
        return Vec::new();
    };
    arr.iter()
        .take(MAX_MATRIX_PRESETS)
        .filter(|v| v.is_object())
        .filter_map(|o| {
            let label = opt_str_or(o, "label", "");
            let command = opt_str_or(o, "command", "");
            if label.trim().is_empty() || command.trim().is_empty() {
                return None;
            }
            Some(CoreMatrixCommandPreset { label, command })
        })
        .collect()
}

fn parse_artifacts(arr: Option<&Vec<Value>>) -> Vec<CorePulledMatrixArtifact> {
    let Some(arr) = arr else {
        return Vec::new();
    };
    arr.iter()
        .take(MAX_MATRIX_ARTIFACTS)
        .filter(|v| v.is_object())
        .map(|a| CorePulledMatrixArtifact {
            rel_path: opt_str_or(a, "rel_path", ""),
            local_path: opt_non_null_str(a, "local_path"),
            bytes: opt_i32(a, "bytes", 0),
            sha256: opt_non_null_str(a, "sha256"),
            verified: opt_bool(a, "verified", false),
            error: opt_non_null_str(a, "error"),
        })
        .collect()
}

fn parse_matrix_leg(o: &Value) -> CoreMatrixLegResult {
    CoreMatrixLegResult {
        leg_id: opt_str_or(o, "leg_id", ""),
        label: opt_str_or(o, "label", ""),
        host_id: opt_str_or(o, "host_id", ""),
        host_name: opt_str_or(o, "host_name", ""),
        host_web_url: opt_str_or(o, "host_web_url", ""),
        is_self: opt_bool(o, "is_self", false),
        os: opt_str_or(o, "os", "unknown"),
        arch: opt_str_or(o, "arch", "unknown"),
        mode: opt_str_or(o, "mode", "command"),
        command: opt_non_null_str(o, "command"),
        prompt: opt_non_null_str(o, "prompt"),
        status: opt_str_or(o, "status", "queued"),
        exit_code: o
            .get("exit_code")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok()),
        timed_out: opt_bool(o, "timed_out", false),
        duration_ms: opt_i64(o, "duration_ms", 0),
        stdout_tail: opt_str_or(o, "stdout_tail", ""),
        stderr_tail: opt_str_or(o, "stderr_tail", ""),
        error: opt_non_null_str(o, "error"),
        worktree_path: opt_non_null_str(o, "worktree_path"),
        worktree_cleaned: opt_bool(o, "worktree_cleaned", false),
        branch: opt_non_null_str(o, "branch"),
        bundle_bytes: opt_i32(o, "bundle_bytes", 0),
        artifacts: parse_artifacts(o.get("artifacts").and_then(Value::as_array)),
        session_id: opt_non_null_str(o, "session_id"),
        agent_id: opt_non_null_str(o, "agent_id"),
    }
}

/// Parses `GET /api/fleet/matrix/targets` JSON into a [`CoreMatrixTargetsSnapshot`].
#[uniffi::export]
#[must_use]
pub fn core_parse_matrix_targets(raw_json: &str) -> Option<CoreMatrixTargetsSnapshot> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(CoreMatrixTargetsSnapshot {
        self_host_id: opt_str_or(&obj, "self_host_id", ""),
        repo_name: opt_non_null_str(&obj, "repo_name"),
        branch: opt_non_null_str(&obj, "branch"),
        is_dirty: opt_bool(&obj, "is_dirty", false),
        hosts: parse_target_hosts(obj.get("hosts").and_then(Value::as_array)),
        presets: parse_presets(obj.get("presets").and_then(Value::as_array)),
    })
}

/// Parses `POST /api/fleet/teleport` JSON into a [`CoreTeleportResult`].
#[uniffi::export]
#[must_use]
pub fn core_parse_teleport_result(raw_json: &str) -> Option<CoreTeleportResult> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(CoreTeleportResult {
        host_id: opt_str_or(&obj, "host_id", ""),
        host_name: opt_str_or(&obj, "host_name", ""),
        host_web_url: opt_str_or(&obj, "host_web_url", ""),
        is_self: opt_bool(&obj, "is_self", false),
        agent_id: opt_non_null_str(&obj, "agent_id"),
        session_id: opt_non_null_str(&obj, "session_id"),
        draft_id: opt_non_null_str(&obj, "draft_id"),
        handoff_prompt: opt_non_null_str(&obj, "handoff_prompt"),
        worktree_path: opt_str_or(&obj, "worktree_path", ""),
        branch: opt_str_or(&obj, "branch", ""),
        head_sha: opt_str_or(&obj, "head_sha", ""),
        wip_applied: opt_bool(&obj, "wip_applied", false),
        imported_checkpoints: opt_i32(&obj, "imported_checkpoints", 0),
        bundle_bytes: opt_i32(&obj, "bundle_bytes", 0),
        files_changed_summary: opt_non_null_str(&obj, "files_changed_summary"),
    })
}

/// Parses `POST /api/fleet/matrix` or `GET /api/fleet/matrix/{id}` JSON.
#[uniffi::export]
#[must_use]
pub fn core_parse_matrix_run(raw_json: &str) -> Option<CoreMatrixRunSnapshot> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let legs = obj
        .get("legs")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_MATRIX_LEGS)
                .filter(|v| v.is_object())
                .map(parse_matrix_leg)
                .collect()
        });
    Some(CoreMatrixRunSnapshot {
        matrix_id: opt_str_or(&obj, "matrix_id", ""),
        repo_name: opt_str_or(&obj, "repo_name", ""),
        branch: opt_str_or(&obj, "branch", ""),
        head_sha: opt_str_or(&obj, "head_sha", ""),
        cwd: opt_str_or(&obj, "cwd", ""),
        status: opt_str_or(&obj, "status", "running"),
        created_at: opt_i64(&obj, "created_at", 0),
        finished_at: obj.get("finished_at").and_then(Value::as_i64),
        legs,
    })
}

/// Fetches teleport/matrix target hosts and command presets via `GET /api/fleet/matrix/targets`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_fetch_matrix_targets(
    ws_url: &str,
    token: Option<String>,
    cwd: Option<String>,
) -> Result<CoreMatrixTargetsSnapshot, RedstartError> {
    let qs = cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_default(|c| format!("cwd={}", percent_encode(c)));
    let raw = get_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/matrix/targets",
        &qs,
        TELEPORT_READ_TIMEOUT_MS,
        MAX_TELEPORT_RESPONSE_BYTES,
    )?;
    core_parse_matrix_targets(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed matrix targets response".to_owned(),
    })
}

/// Teleports a worktree to another fleet host via `POST /api/fleet/teleport`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_teleport_worktree(
    ws_url: &str,
    token: Option<String>,
    req: CoreTeleportWorktreeRequest,
) -> Result<CoreTeleportResult, RedstartError> {
    let mut map = Map::new();
    map.insert("target_host_id".to_owned(), json!(req.target_host_id));
    map.insert("cwd".to_owned(), json!(req.cwd));
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        map.insert("session_id".to_owned(), json!(sid));
    }
    if let Some(aid) = req
        .source_agent_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("source_agent_id".to_owned(), json!(aid));
    }
    if let Some(aid) = req
        .target_agent_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("target_agent_id".to_owned(), json!(aid));
    }
    map.insert("include_wip".to_owned(), json!(req.include_wip));
    map.insert(
        "include_checkpoints".to_owned(),
        json!(req.include_checkpoints),
    );
    map.insert("handoff_session".to_owned(), json!(true));
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/teleport",
        &Value::Object(map).to_string(),
        TELEPORT_READ_TIMEOUT_MS,
        MAX_TELEPORT_RESPONSE_BYTES,
    )?;
    core_parse_teleport_result(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed teleport response".to_owned(),
    })
}

/// Starts a cross-OS matrix verification run via `POST /api/fleet/matrix`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_start_matrix_run(
    ws_url: &str,
    token: Option<String>,
    req: CoreStartMatrixRunRequest,
) -> Result<CoreMatrixRunSnapshot, RedstartError> {
    let legs: Vec<Value> = req
        .host_ids
        .iter()
        .map(|hid| {
            json!({
                "host": hid,
                "command": req.command,
                "artifact_paths": req.artifact_paths,
            })
        })
        .collect();
    let payload = json!({
        "cwd": req.cwd,
        "legs": legs,
        "include_wip": req.include_wip,
        "keep_worktree": req.keep_worktree,
    });
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/matrix",
        &payload.to_string(),
        TELEPORT_READ_TIMEOUT_MS,
        MAX_TELEPORT_RESPONSE_BYTES,
    )?;
    core_parse_matrix_run(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed matrix run response".to_owned(),
    })
}

/// Polls a cross-OS matrix run via `GET /api/fleet/matrix/{matrix_id}`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_fetch_matrix_run(
    ws_url: &str,
    token: Option<String>,
    matrix_id: &str,
) -> Result<CoreMatrixRunSnapshot, RedstartError> {
    let Some(seg) = encode_path_segment(matrix_id) else {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid matrix ID".to_owned(),
        });
    };
    let endpoint = format!("/api/fleet/matrix/{seg}");
    let raw = get_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        &endpoint,
        "",
        TELEPORT_READ_TIMEOUT_MS,
        MAX_TELEPORT_RESPONSE_BYTES,
    )?;
    core_parse_matrix_run(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed matrix run response".to_owned(),
    })
}
