//! Shared typed REST API clients and parsers for `/api/sessions/{id}/telemetry`,
//! `/api/worktrees`, `/workspace/worktrees`, and `/workspace/worktrees/cleanup`.

use serde_json::{Value, json};

use super::session_extras_models::{
    CoreTurnTelemetry, CoreWorktreeCleanupResult, CoreWorktreeInfo, CoreWorktreeListResult,
};
use crate::RedstartError;
use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, core_http_get_json, core_http_post_json_checked, encode_path_segment,
    percent_encode,
};
use crate::workspace_api_parse::{opt_bool, opt_i32, opt_i64};

const WORKTREE_READ_TIMEOUT_MS: u64 = 6_000;
const WORKTREE_WRITE_TIMEOUT_MS: u64 = 18_000;
const MAX_TELEMETRY_TURNS: usize = 200;
const MAX_SPARKLINE_POINTS: usize = 24;
const MAX_WORKTREES: usize = 512;

fn opt_trimmed(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

// --- Turn Telemetry API ---

fn parse_turn_telemetry_value(obj: &Value) -> Option<CoreTurnTelemetry> {
    let session_id = opt_trimmed(obj, "session_id")?;
    let duration_ms = obj.get("duration_ms").and_then(Value::as_i64)?;
    let output_tokens = obj.get("output_tokens").and_then(Value::as_i64)?;
    if duration_ms < 0 || output_tokens < 0 {
        return None;
    }
    let sparkline_tps_x10 = obj
        .get("sparkline_tps_x10")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_SPARKLINE_POINTS)
                .filter_map(Value::as_i64)
                .filter(|&v| v >= 0)
                .collect()
        });
    Some(CoreTurnTelemetry {
        id: opt_i64(obj, "id", 0),
        session_id,
        turn_index: opt_i32(obj, "turn_index", 0),
        agent_id: opt_trimmed(obj, "agent_id"),
        model_id: opt_trimmed(obj, "model_id"),
        stop_reason: opt_trimmed(obj, "stop_reason"),
        started_at_ms: opt_i64(obj, "started_at_ms", 0),
        completed_at_ms: opt_i64(obj, "completed_at_ms", 0),
        ttft_ms: obj.get("ttft_ms").and_then(Value::as_i64),
        duration_ms: duration_ms.max(1),
        thinking_ms: opt_i64(obj, "thinking_ms", 0).max(0),
        streaming_ms: opt_i64(obj, "streaming_ms", 0).max(0),
        tool_ms: opt_i64(obj, "tool_ms", 0).max(0),
        tool_count: opt_i32(obj, "tool_count", 0).max(0),
        input_tokens: obj.get("input_tokens").and_then(Value::as_i64),
        output_tokens,
        thought_tokens: opt_i64(obj, "thought_tokens", 0).max(0),
        cached_read_tokens: obj.get("cached_read_tokens").and_then(Value::as_i64),
        cached_write_tokens: obj.get("cached_write_tokens").and_then(Value::as_i64),
        cost_amount: obj
            .get("cost_amount")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite()),
        cost_currency: opt_trimmed(obj, "cost_currency"),
        is_estimated: opt_bool(obj, "is_estimated", true),
        active_tps_x10: obj.get("active_tps_x10").and_then(Value::as_i64),
        e2e_tps_x10: obj.get("e2e_tps_x10").and_then(Value::as_i64),
        sparkline_tps_x10,
    })
}

/// Parses a single turn telemetry JSON object.
#[uniffi::export]
#[must_use]
pub fn core_parse_turn_telemetry_record(raw_json: &str) -> Option<CoreTurnTelemetry> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    parse_turn_telemetry_value(&val)
}

/// Parses a `GET /api/sessions/{id}/telemetry` JSON payload.
#[uniffi::export]
#[must_use]
pub fn core_parse_turn_telemetry(raw_json: &str) -> Option<Vec<CoreTurnTelemetry>> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let turns = obj
        .get("turns")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_TELEMETRY_TURNS)
                .filter_map(parse_turn_telemetry_value)
                .collect()
        });
    Some(turns)
}

/// Fetches persisted turn telemetry for `session_id` via `GET /api/sessions/{id}/telemetry`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_turn_telemetry(
    ws_url: &str,
    token: Option<String>,
    session_id: &str,
) -> Option<Vec<CoreTurnTelemetry>> {
    let encoded_sid = encode_path_segment(session_id)?;
    let endpoint = format!("/api/sessions/{encoded_sid}/telemetry");
    let raw = core_http_get_json(ws_url, token, &endpoint, "", DEFAULT_READ_TIMEOUT_MS)?;
    core_parse_turn_telemetry(&raw)
}

// --- Git Worktrees API ---

fn parse_worktree_info_value(obj: &Value) -> Option<CoreWorktreeInfo> {
    let path = opt_trimmed(obj, "path")?;
    Some(CoreWorktreeInfo {
        path,
        main_repo_path: opt_trimmed(obj, "main_repo_path").unwrap_or_default(),
        branch: opt_trimmed(obj, "branch"),
        head_sha: opt_trimmed(obj, "head_sha").unwrap_or_default(),
        is_main: opt_bool(obj, "is_main", false),
        is_managed: opt_bool(obj, "is_managed", false),
        is_dirty: opt_bool(obj, "is_dirty", false),
        is_merged: opt_bool(obj, "is_merged", false),
        base_ref: opt_trimmed(obj, "base_ref"),
        ahead: opt_i32(obj, "ahead", 0),
        behind: opt_i32(obj, "behind", 0),
        locked: opt_bool(obj, "locked", false),
        prunable: opt_bool(obj, "prunable", false),
    })
}

fn parse_worktree_list(arr: Option<&Vec<Value>>) -> Vec<CoreWorktreeInfo> {
    arr.map_or_default(|items| {
        items
            .iter()
            .take(MAX_WORKTREES)
            .filter_map(parse_worktree_info_value)
            .collect()
    })
}

/// Parses a single Git worktree JSON object.
#[uniffi::export]
#[must_use]
pub fn core_parse_worktree_info(raw_json: &str) -> Option<CoreWorktreeInfo> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    parse_worktree_info_value(&val)
}

/// Parses a `GET /workspace/worktrees` JSON response.
#[uniffi::export]
#[must_use]
pub fn core_parse_worktree_list_result(raw_json: &str) -> Option<CoreWorktreeListResult> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(CoreWorktreeListResult {
        is_repo: opt_bool(&obj, "is_repo", false),
        main_repo_path: opt_trimmed(&obj, "main_repo_path"),
        default_base_ref: opt_trimmed(&obj, "default_base_ref"),
        worktrees: parse_worktree_list(obj.get("worktrees").and_then(Value::as_array)),
    })
}

/// Parses a `POST /workspace/worktrees/cleanup` JSON response.
#[uniffi::export]
#[must_use]
pub fn core_parse_worktree_cleanup_result(raw_json: &str) -> Option<CoreWorktreeCleanupResult> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(CoreWorktreeCleanupResult {
        removed_path: opt_trimmed(&obj, "removed_path").unwrap_or_default(),
        main_repo_path: opt_trimmed(&obj, "main_repo_path").unwrap_or_default(),
        deleted_branch: opt_trimmed(&obj, "deleted_branch"),
        pruned: opt_bool(&obj, "pruned", true),
        branch_delete_warning: opt_trimmed(&obj, "branch_delete_warning"),
    })
}

/// Lists non-main managed/linked worktrees across known repos via `GET /api/worktrees`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_all_worktrees(
    ws_url: &str,
    token: Option<String>,
    cwd: Option<String>,
) -> Option<Vec<CoreWorktreeInfo>> {
    let qs = cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_default(|c| format!("cwd={}", percent_encode(c)));
    let raw = core_http_get_json(
        ws_url,
        token,
        "/api/worktrees",
        &qs,
        WORKTREE_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(
        parse_worktree_list(obj.get("worktrees").and_then(Value::as_array))
            .into_iter()
            .filter(|w| !w.is_main)
            .collect(),
    )
}

/// Lists worktrees for a specific repository `cwd` via `GET /workspace/worktrees`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_repo_worktrees(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
) -> Option<CoreWorktreeListResult> {
    let qs = format!("cwd={}", percent_encode(cwd.trim()));
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/worktrees",
        &qs,
        WORKTREE_READ_TIMEOUT_MS,
    )?;
    core_parse_worktree_list_result(&raw)
}

/// Creates a new isolated Git worktree via `POST /workspace/worktrees`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_create_worktree(
    ws_url: &str,
    token: Option<String>,
    repo_cwd: &str,
    branch: Option<String>,
    base_ref: Option<String>,
) -> Result<CoreWorktreeInfo, RedstartError> {
    let mut payload = json!({ "cwd": repo_cwd.trim() });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(b) = branch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("branch".to_owned(), Value::String(b.to_owned()));
        }
        if let Some(r) = base_ref.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("base_ref".to_owned(), Value::String(r.to_owned()));
        }
    }
    let raw = core_http_post_json_checked(
        ws_url,
        token,
        "/workspace/worktrees",
        &payload.to_string(),
        WORKTREE_WRITE_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).map_err(|err| RedstartError::RequestFailed {
        reason: err.to_string(),
    })?;
    obj.get("worktree")
        .and_then(parse_worktree_info_value)
        .ok_or_else(|| RedstartError::RequestFailed {
            reason: "Server returned an empty worktree response".to_owned(),
        })
}

/// Removes/cleans up a Git worktree via `POST /workspace/worktrees/cleanup`.
#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_cleanup_worktree(
    ws_url: &str,
    token: Option<String>,
    path: &str,
    main_repo_path: Option<String>,
    delete_branch: bool,
    force: bool,
    archive_session_id: Option<String>,
) -> Result<CoreWorktreeCleanupResult, RedstartError> {
    let mut payload = json!({
        "path": path.trim(),
        "delete_branch": delete_branch,
        "force": force,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(m) = main_repo_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert("main_repo_path".to_owned(), Value::String(m.to_owned()));
        }
        if let Some(sid) = archive_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "archive_session_id".to_owned(),
                Value::String(sid.to_owned()),
            );
        }
    }
    let raw = core_http_post_json_checked(
        ws_url,
        token,
        "/workspace/worktrees/cleanup",
        &payload.to_string(),
        WORKTREE_WRITE_TIMEOUT_MS,
    )?;
    let normalized = if raw.trim().is_empty() { "{}" } else { &raw };
    core_parse_worktree_cleanup_result(normalized).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Invalid worktree cleanup response".to_owned(),
    })
}
