//! Shared typed REST API client and parsers for the Needs Attention Inbox (`/api/attention*`).

use std::time::Duration;

use reqwest::header::ACCEPT;
use serde_json::{Map, Value, json};

use super::attention_models::{
    CoreAttentionActionOutcome, CoreAttentionCounts, CoreAttentionElicitation, CoreAttentionInbox,
    CoreAttentionInterruptedRun, CoreAttentionItem, CoreAttentionParkedWait,
    CoreAttentionPermission, CoreAttentionPermissionOption, CoreParkedWaitActionRequest,
};
use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, MAX_CONTROL_RESPONSE_BYTES, MAX_JSON_RESPONSE_BYTES, block_on_http,
    candidate_http_endpoints, encode_path_segment, get_json_with_cap, read_response_bounded_pub,
    request_bytes_async, shared_http_client,
};
use crate::workspace_api_parse::{opt_bool, opt_i32, opt_i64, opt_str_or, opt_trimmed};

const MAX_ATTENTION_ITEMS: usize = 64;
const MAX_ATTENTION_OPTIONS: usize = 32;

fn normalize_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "permission" => "permission",
        "elicitation" => "elicitation",
        "interrupted_run" => "interrupted_run",
        "parked_wait" => "parked_wait",
        _ => "unread_turn",
    }
}

fn parse_permission(obj: &Value) -> Option<CoreAttentionPermission> {
    let request_id_json = opt_trimmed(obj, "request_id_json")?;
    let options = obj
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_ATTENTION_OPTIONS)
                .filter(|v| v.is_object())
                .filter_map(|o| {
                    let option_id = opt_trimmed(o, "option_id")?;
                    let name = opt_trimmed(o, "name")?;
                    Some(CoreAttentionPermissionOption {
                        option_id,
                        name,
                        kind: opt_str_or(o, "kind", "").trim().to_owned(),
                    })
                })
                .collect()
        });
    Some(CoreAttentionPermission {
        request_id_json,
        title: opt_trimmed(obj, "title").unwrap_or_else(|| "Permission requested".to_owned()),
        options,
        has_questions: opt_bool(obj, "has_questions", false),
    })
}

fn parse_elicitation(obj: &Value) -> Option<CoreAttentionElicitation> {
    let request_id_json = opt_trimmed(obj, "request_id_json")?;
    Some(CoreAttentionElicitation {
        request_id_json,
        elicitation_id: opt_trimmed(obj, "elicitation_id"),
        mode: opt_trimmed(obj, "mode").unwrap_or_else(|| "form".to_owned()),
        message: opt_trimmed(obj, "message").unwrap_or_else(|| "Agent needs your input".to_owned()),
        url: opt_trimmed(obj, "url"),
        fields_count: opt_i32(obj, "fields_count", 0).max(0),
        required_fields_count: opt_i32(obj, "required_fields_count", 0).max(0),
    })
}

fn parse_interrupted_run(obj: &Value) -> Option<CoreAttentionInterruptedRun> {
    let run_id = opt_trimmed(obj, "run_id")?;
    Some(CoreAttentionInterruptedRun {
        run_id,
        last_tool_title: opt_trimmed(obj, "last_tool_title"),
        last_plan_step: opt_trimmed(obj, "last_plan_step"),
        diff_summary: opt_trimmed(obj, "diff_summary"),
        has_checkpoint: opt_bool(obj, "has_checkpoint", false),
        checkpoint_ref: opt_trimmed(obj, "checkpoint_ref"),
        interrupt_reason: opt_trimmed(obj, "interrupt_reason"),
        recovery_policy: opt_trimmed(obj, "recovery_policy").unwrap_or_else(|| "ask".to_owned()),
        worktree_path: opt_trimmed(obj, "worktree_path"),
        attempt_count: opt_i32(obj, "attempt_count", 1).max(1),
    })
}

fn parse_parked_wait(obj: &Value) -> Option<CoreAttentionParkedWait> {
    let wait_id = opt_trimmed(obj, "wait_id")?;
    let run_id = opt_trimmed(obj, "run_id")?;
    let options = obj
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_ATTENTION_OPTIONS)
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        });
    let wake_at_ms = obj
        .get("wake_at_ms")
        .and_then(Value::as_i64)
        .filter(|&v| v > 0);
    Some(CoreAttentionParkedWait {
        wait_id,
        run_id,
        wait_kind: opt_trimmed(obj, "wait_kind").unwrap_or_else(|| "human".to_owned()),
        title: opt_str_or(obj, "title", "").trim().to_owned(),
        prompt: opt_str_or(obj, "prompt", "").trim().to_owned(),
        input_kind: opt_trimmed(obj, "input_kind"),
        options,
        topic: opt_trimmed(obj, "topic"),
        wake_at_ms,
        hibernated: opt_bool(obj, "hibernated", false),
    })
}

pub(crate) fn parse_attention_item_value(obj: &Value) -> Option<CoreAttentionItem> {
    let id = opt_trimmed(obj, "id")?;
    let session_id = opt_trimmed(obj, "session_id")?;
    let agent_id = opt_trimmed(obj, "agent_id")?;
    let kind = normalize_kind(&opt_str_or(obj, "kind", "")).to_owned();
    let priority = opt_i32(obj, "priority", 3).clamp(1, 3);
    let agent_label = opt_trimmed(obj, "agent_label").unwrap_or_else(|| agent_id.clone());
    let session_title =
        opt_trimmed(obj, "session_title").unwrap_or_else(|| session_id.chars().take(12).collect());
    Some(CoreAttentionItem {
        id,
        kind,
        priority,
        agent_id,
        agent_label,
        session_id,
        session_title,
        cwd: opt_trimmed(obj, "cwd"),
        schedule_name: opt_trimmed(obj, "schedule_name"),
        summary: opt_str_or(obj, "summary", "").trim().to_owned(),
        status: opt_trimmed(obj, "status"),
        created_at_ms: opt_i64(obj, "created_at_ms", 0),
        permission: obj
            .get("permission")
            .filter(|v| v.is_object())
            .and_then(parse_permission),
        elicitation: obj
            .get("elicitation")
            .filter(|v| v.is_object())
            .and_then(parse_elicitation),
        interrupted_run: obj
            .get("interrupted_run")
            .filter(|v| v.is_object())
            .and_then(parse_interrupted_run),
        parked_wait: obj
            .get("parked_wait")
            .filter(|v| v.is_object())
            .and_then(parse_parked_wait),
    })
}

pub(crate) fn recompute_counts(items: &[CoreAttentionItem]) -> CoreAttentionCounts {
    let mut counts = CoreAttentionCounts {
        total: i32::try_from(items.len()).unwrap_or(i32::MAX),
        ..CoreAttentionCounts::default()
    };
    for item in items {
        match item.kind.as_str() {
            "permission" => counts.permissions += 1,
            "elicitation" => counts.elicitations += 1,
            "interrupted_run" => counts.interrupted_runs += 1,
            "parked_wait" => {
                counts.parked_waits += 1;
                if item.priority <= 2 {
                    counts.waiting_human += 1;
                }
            }
            _ => counts.unread_turns += 1,
        }
    }
    counts
}

/// Parses a `GET /api/attention` JSON payload.
#[uniffi::export]
#[must_use]
pub fn core_parse_attention_inbox(raw_json: &str) -> Option<CoreAttentionInbox> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let items: Vec<CoreAttentionItem> =
        root.get("items")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .take(MAX_ATTENTION_ITEMS)
                    .filter(|v| v.is_object())
                    .filter_map(parse_attention_item_value)
                    .collect()
            });
    let counts = root.get("counts").filter(|v| v.is_object()).map_or_else(
        || recompute_counts(&items),
        |c| {
            let fallback_total = i32::try_from(items.len()).unwrap_or(i32::MAX);
            CoreAttentionCounts {
                total: opt_i32(c, "total", fallback_total).max(0),
                permissions: opt_i32(c, "permissions", 0).max(0),
                elicitations: opt_i32(c, "elicitations", 0).max(0),
                interrupted_runs: opt_i32(c, "interrupted_runs", 0).max(0),
                parked_waits: opt_i32(c, "parked_waits", 0).max(0),
                waiting_human: opt_i32(c, "waiting_human", 0).max(0),
                unread_turns: opt_i32(c, "unread_turns", 0).max(0),
            }
        },
    );
    Some(CoreAttentionInbox { counts, items })
}

/// Async fetch for actor-owned `GET /api/attention` effect slots.
pub(crate) async fn fetch_attention_inbox_async(
    ws_url: String,
    token: Option<String>,
) -> Option<CoreAttentionInbox> {
    let bytes = request_bytes_async(
        ws_url,
        token,
        reqwest::Method::GET,
        "/api/attention".to_owned(),
        String::new(),
        None,
        DEFAULT_READ_TIMEOUT_MS,
        Some(MAX_JSON_RESPONSE_BYTES),
        false,
    )
    .await
    .ok()?;
    let raw = String::from_utf8(bytes).ok()?;
    core_parse_attention_inbox(&raw)
}

/// Fetches the Needs Attention Inbox via `GET /api/attention`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_attention_inbox(
    ws_url: &str,
    token: Option<String>,
) -> Option<CoreAttentionInbox> {
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/attention",
        "",
        DEFAULT_READ_TIMEOUT_MS,
        MAX_JSON_RESPONSE_BYTES,
    )?;
    core_parse_attention_inbox(&raw)
}

fn post_action_outcome(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    body_json: &str,
) -> CoreAttentionActionOutcome {
    let candidates = candidate_http_endpoints(ws_url, endpoint);
    if candidates.is_empty() {
        return CoreAttentionActionOutcome::Failed;
    }
    let token = token.map(ToOwned::to_owned);
    let body = body_json.to_owned();
    block_on_http(async move {
        for full_url in candidates {
            let mut req = shared_http_client()
                .post(&full_url)
                .timeout(Duration::from_millis(DEFAULT_READ_TIMEOUT_MS))
                .header(ACCEPT, "application/json")
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )
                .body(body.clone());
            if let Some(tok) = token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                req = req.bearer_auth(tok);
            }
            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) if err.is_connect() => continue,
                Err(_) => return CoreAttentionActionOutcome::Failed,
            };
            match resp.status().as_u16() {
                200..=299 => {
                    let Some(bytes) =
                        read_response_bounded_pub(resp, MAX_CONTROL_RESPONSE_BYTES).await
                    else {
                        return CoreAttentionActionOutcome::Failed;
                    };
                    let Ok(txt) = String::from_utf8(bytes) else {
                        return CoreAttentionActionOutcome::Failed;
                    };
                    let trimmed = txt.trim();
                    if trimmed.is_empty() {
                        return CoreAttentionActionOutcome::Resolved;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        return CoreAttentionActionOutcome::Failed;
                    };
                    if !val.is_object() {
                        return CoreAttentionActionOutcome::Failed;
                    }
                    let ok = val.get("ok").and_then(Value::as_bool).unwrap_or(true);
                    return if ok {
                        CoreAttentionActionOutcome::Resolved
                    } else {
                        CoreAttentionActionOutcome::Failed
                    };
                }
                409 => return CoreAttentionActionOutcome::AlreadyResolved,
                404 | 405 => {}
                _ => return CoreAttentionActionOutcome::Failed,
            }
        }
        CoreAttentionActionOutcome::Failed
    })
}

/// Resolves a pending permission card via `POST /api/attention/permission`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_attention_respond_permission(
    ws_url: &str,
    token: Option<String>,
    agent_id: &str,
    session_id: &str,
    request_id_json: &str,
    option_id: Option<String>,
    cancelled: bool,
) -> CoreAttentionActionOutcome {
    let mut map = Map::new();
    map.insert("agent_id".to_owned(), json!(agent_id));
    map.insert("session_id".to_owned(), json!(session_id));
    map.insert("request_id_json".to_owned(), json!(request_id_json));
    if !cancelled && let Some(opt) = option_id {
        map.insert("option_id".to_owned(), json!(opt));
    }
    map.insert("cancelled".to_owned(), json!(cancelled));
    post_action_outcome(
        ws_url,
        token.as_deref(),
        "/api/attention/permission",
        &Value::Object(map).to_string(),
    )
}

/// Resolves a pending elicitation card via `POST /api/attention/elicitation`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_attention_respond_elicitation(
    ws_url: &str,
    token: Option<String>,
    agent_id: &str,
    session_id: &str,
    request_id_json: &str,
    action: &str,
) -> CoreAttentionActionOutcome {
    let body = json!({
        "agent_id": agent_id,
        "session_id": session_id,
        "request_id_json": request_id_json,
        "action": action,
    });
    post_action_outcome(
        ws_url,
        token.as_deref(),
        "/api/attention/elicitation",
        &body.to_string(),
    )
}

/// Marks all unread attention turns for a session as read via `POST /api/attention/{id}/read`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_attention_mark_session_read(
    ws_url: &str,
    token: Option<String>,
    session_id: &str,
) -> bool {
    let Some(seg) = encode_path_segment(session_id) else {
        return false;
    };
    let endpoint = format!("/api/attention/{seg}/read");
    post_action_outcome(ws_url, token.as_deref(), &endpoint, "{}")
        == CoreAttentionActionOutcome::Resolved
}

/// Marks all attention items read via `POST /api/attention/mark-all-read`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_attention_mark_all_read(ws_url: &str, token: Option<String>) -> bool {
    post_action_outcome(
        ws_url,
        token.as_deref(),
        "/api/attention/mark-all-read",
        "{}",
    ) == CoreAttentionActionOutcome::Resolved
}

/// Resolves an interrupted durable run via `POST /api/runs/{run_id}/{action}`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_attention_resolve_interrupted_run(
    ws_url: &str,
    token: Option<String>,
    run_id: &str,
    action: &str,
) -> CoreAttentionActionOutcome {
    let clean = action.trim().to_ascii_lowercase();
    if !matches!(clean.as_str(), "resume" | "rewind-retry" | "cancel") {
        return CoreAttentionActionOutcome::Failed;
    }
    let Some(seg) = encode_path_segment(run_id) else {
        return CoreAttentionActionOutcome::Failed;
    };
    let endpoint = format!("/api/runs/{seg}/{clean}");
    post_action_outcome(ws_url, token.as_deref(), &endpoint, "{}")
}

/// Resolves a parked durable wait via `POST /api/runs/waits/{wait_id}/{action}`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_attention_resolve_parked_wait(
    ws_url: &str,
    token: Option<String>,
    wait_id: &str,
    request: CoreParkedWaitActionRequest,
) -> CoreAttentionActionOutcome {
    let clean = request.action.trim().to_ascii_lowercase();
    if !matches!(clean.as_str(), "respond" | "wake" | "cancel") {
        return CoreAttentionActionOutcome::Failed;
    }
    let Some(seg) = encode_path_segment(wait_id) else {
        return CoreAttentionActionOutcome::Failed;
    };
    let body = if clean == "respond" {
        let mut map = Map::new();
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
        Value::Object(map).to_string()
    } else {
        "{}".to_owned()
    };
    let endpoint = format!("/api/runs/waits/{seg}/{clean}");
    post_action_outcome(ws_url, token.as_deref(), &endpoint, &body)
}
