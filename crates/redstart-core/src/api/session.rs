//! Shared typed REST API client and parsers for `/api/sessions`, `/api/sessions/{id}/open`,
//! and `/api/sessions/{id}/snapshot`.

use serde_json::{Value, json};

use super::session_models::{
    CoreSessionCatalog, CoreSessionCatalogEntry, CoreSessionSnapshot, CoreSnapshotItem,
};
use crate::http_client::{
    core_http_get_json, core_http_post_json, encode_path_segment, percent_encode,
};
use crate::types::{
    ConfigOptionChoice, ConfigOptionInfo, McpServerConfig, PlanStep, SlashCommandInfo,
};
use crate::usage_parse::core_parse_context_usage;
use crate::workspace_api_models::CoreActiveTurn;
use crate::workspace_api_parse::{opt_bool, opt_i64, opt_non_blank, opt_str_or};

const CATALOG_READ_TIMEOUT_MS: u64 = 12_000;
const OPEN_READ_TIMEOUT_MS: u64 = 25_000;
const MAX_SNAPSHOT_ITEMS: usize = 20_000;
const MAX_CATALOG_SESSIONS: usize = 2_000;
const MAX_PLAN_STEPS: usize = 256;
const MAX_CONFIG_OPTIONS: usize = 128;
const MAX_SLASH_COMMANDS: usize = 512;

fn is_private_use_char(ch: char) -> bool {
    let cp = ch as u32;
    (0xE000..=0xF8FF).contains(&cp)
        || (0xF0000..=0xFFFFD).contains(&cp)
        || (0x0010_0000..=0x0010_FFFD).contains(&cp)
}

/// Strips leading Nerd Font / Private Use Area glyphs and variation selectors from a session title.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_sanitize_session_title(raw: Option<String>) -> Option<String> {
    let trimmed = raw.as_deref().map_or_default(str::trim);
    let first = trimmed.chars().next()?;
    if !is_private_use_char(first) {
        return Some(trimmed.to_owned());
    }
    let rest = trimmed.trim_start_matches(|ch: char| {
        let cp = ch as u32;
        is_private_use_char(ch)
            || (0xFE00..=0xFE0F).contains(&cp)
            || cp == 0x200D
            || ch.is_whitespace()
    });
    let cleaned = rest.trim();
    if cleaned.is_empty() {
        Some(trimmed.to_owned())
    } else {
        Some(cleaned.to_owned())
    }
}

fn opt_trimmed_non_blank(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn opt_pos_i64(val: &Value, key: &str) -> Option<i64> {
    val.get(key).and_then(Value::as_i64).filter(|&n| n > 0)
}

fn opt_pos_i32(val: &Value, key: &str) -> Option<i32> {
    val.get(key)
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .filter(|&n| n > 0)
}

fn opt_non_neg_u64(val: &Value, key: &str) -> u64 {
    val.get(key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        })
        .unwrap_or(0)
}

fn parse_active_turn(obj: &Value, fallback_sid: &str) -> Option<CoreActiveTurn> {
    let sid = opt_non_blank(obj, "session_id").unwrap_or_else(|| fallback_sid.to_owned());
    if sid.trim().is_empty() {
        return None;
    }
    Some(CoreActiveTurn {
        agent_id: opt_non_blank(obj, "agent_id").unwrap_or_default(),
        session_id: sid,
        label: opt_non_blank(obj, "label").unwrap_or_else(|| "Working…".to_owned()),
        started_at: opt_i64(obj, "started_at", 0),
    })
}

fn parse_snapshot_items(arr: Option<&Vec<Value>>) -> Vec<CoreSnapshotItem> {
    let Some(rows) = arr else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len().min(MAX_SNAPSHOT_ITEMS).min(256));
    for (idx, row) in rows.iter().take(MAX_SNAPSHOT_ITEMS).enumerate() {
        let Some(kind) = opt_non_blank(row, "kind") else {
            continue;
        };
        let id = opt_non_blank(row, "id").unwrap_or_else(|| format!("snap-{kind}-{idx}"));
        match kind.as_str() {
            "user" => {
                let attachments_json = row
                    .get("attachments")
                    .filter(|v| v.is_array())
                    .and_then(|v| serde_json::to_string(v).ok());
                out.push(CoreSnapshotItem {
                    kind,
                    id,
                    body: opt_str_or(row, "body", ""),
                    thought: String::new(),
                    tool_call_id: None,
                    title: None,
                    tool_kind: None,
                    status: None,
                    detail: None,
                    raw_json: opt_non_blank(row, "raw_json"),
                    attachments_json,
                });
            }
            "agent" => out.push(CoreSnapshotItem {
                kind,
                id,
                body: opt_str_or(row, "body", ""),
                thought: opt_str_or(row, "thought", ""),
                tool_call_id: None,
                title: None,
                tool_kind: None,
                status: None,
                detail: None,
                raw_json: None,
                attachments_json: None,
            }),
            "tool" => {
                let tcid = opt_non_blank(row, "tool_call_id").unwrap_or_else(|| id.clone());
                let detail = opt_non_blank(row, "detail").or_else(|| opt_non_blank(row, "body"));
                out.push(CoreSnapshotItem {
                    kind,
                    id,
                    body: String::new(),
                    thought: String::new(),
                    tool_call_id: Some(tcid),
                    title: Some(
                        opt_non_blank(row, "title").unwrap_or_else(|| "Tool call".to_owned()),
                    ),
                    tool_kind: opt_non_blank(row, "tool_kind"),
                    status: Some(
                        opt_non_blank(row, "status").unwrap_or_else(|| "completed".to_owned()),
                    ),
                    detail,
                    raw_json: None,
                    attachments_json: None,
                });
            }
            _ => {}
        }
    }
    out
}

fn parse_raw_object_list(arr: Option<&Vec<Value>>) -> Vec<String> {
    arr.map_or_default(|items| {
        items
            .iter()
            .take(MAX_CONFIG_OPTIONS)
            .filter(|v| v.is_object())
            .filter_map(|v| serde_json::to_string(v).ok())
            .collect()
    })
}

fn parse_plan_steps(arr: Option<&Vec<Value>>) -> Vec<PlanStep> {
    arr.map_or_default(|entries| {
        entries
            .iter()
            .take(MAX_PLAN_STEPS)
            .filter_map(|entry| {
                let content =
                    opt_non_blank(entry, "content").or_else(|| opt_non_blank(entry, "title"))?;
                let status = opt_non_blank(entry, "status").unwrap_or_else(|| "pending".to_owned());
                Some(PlanStep { content, status })
            })
            .collect()
    })
}

fn parse_config_options(arr: Option<&Vec<Value>>) -> Vec<ConfigOptionInfo> {
    arr.map_or_default(|opts| {
        opts.iter()
            .take(MAX_CONFIG_OPTIONS)
            .filter_map(|opt| {
                let id = opt_non_blank(opt, "id").or_else(|| opt_non_blank(opt, "configId"))?;
                let choices: Vec<ConfigOptionChoice> = opt
                    .get("options")
                    .and_then(Value::as_array)
                    .map_or_default(|chs| {
                        chs.iter()
                            .take(MAX_CONFIG_OPTIONS)
                            .filter_map(|ch| {
                                let value = opt_non_blank(ch, "value")?;
                                Some(ConfigOptionChoice {
                                    name: opt_non_blank(ch, "name")
                                        .unwrap_or_else(|| value.clone()),
                                    value,
                                    description: opt_non_blank(ch, "description"),
                                })
                            })
                            .collect()
                    });
                if choices.is_empty() {
                    return None;
                }
                Some(ConfigOptionInfo {
                    name: opt_non_blank(opt, "name").unwrap_or_else(|| id.clone()),
                    id,
                    category: opt_non_blank(opt, "category"),
                    current_value: opt_str_or(opt, "currentValue", ""),
                    options: choices,
                })
            })
            .collect()
    })
}

fn parse_slash_commands(arr: Option<&Vec<Value>>) -> Vec<SlashCommandInfo> {
    arr.map_or_default(|rows| {
        rows.iter()
            .take(MAX_SLASH_COMMANDS)
            .filter_map(|row| {
                let raw = opt_non_blank(row, "name")?;
                let name = if raw.starts_with('/') {
                    raw
                } else {
                    format!("/{raw}")
                };
                Some(SlashCommandInfo {
                    name,
                    description: opt_str_or(row, "description", ""),
                })
            })
            .collect()
    })
}

/// Parses a `GET /api/sessions` JSON payload into [`CoreSessionCatalog`].
#[uniffi::export]
#[must_use]
pub fn core_parse_session_catalog(raw_json: &str) -> Option<CoreSessionCatalog> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let agent_id = opt_non_blank(&obj, "agent_id").unwrap_or_default();
    let sessions = obj
        .get("sessions")
        .and_then(Value::as_array)
        .map_or_default(|rows| {
            rows.iter()
                .take(MAX_CATALOG_SESSIONS)
                .filter_map(|row| {
                    let sid = opt_non_blank(row, "session_id")?;
                    let active_turn = row
                        .get("active_turn")
                        .filter(|v| v.is_object())
                        .and_then(|t| parse_active_turn(t, &sid));
                    Some(CoreSessionCatalogEntry {
                        id: sid,
                        title: core_sanitize_session_title(opt_non_blank(row, "title")),
                        cwd: opt_non_blank(row, "cwd"),
                        pinned: opt_bool(row, "pinned", false),
                        archived: opt_bool(row, "archived", false),
                        active_turn,
                        updated_at: opt_i64(row, "updated_at", 0).max(0),
                        session_role: opt_trimmed_non_blank(row, "session_role"),
                        parent_session_id: opt_trimmed_non_blank(row, "parent_session_id"),
                        live_state: opt_trimmed_non_blank(row, "live_state"),
                        message_count: opt_pos_i64(row, "message_count"),
                        revision_count: opt_pos_i32(row, "revision_count"),
                    })
                })
                .collect()
        });
    let active_turns = obj
        .get("active_turns")
        .and_then(Value::as_array)
        .map_or_default(|rows| {
            rows.iter()
                .filter_map(|t| {
                    let sid = opt_non_blank(t, "session_id")?;
                    parse_active_turn(t, &sid)
                })
                .collect()
        });
    Some(CoreSessionCatalog {
        agent_id,
        sessions,
        active_turns,
        catalog_rev: opt_non_neg_u64(&obj, "catalog_rev"),
    })
}

/// Fetches the host-owned session catalog via `GET /api/sessions`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_session_catalog(
    ws_url: &str,
    token: Option<String>,
    agent_id: Option<String>,
) -> Option<CoreSessionCatalog> {
    if ws_url.trim().is_empty() {
        return None;
    }
    let qs = agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_default(|aid| format!("agent={}", percent_encode(aid)));
    let raw = core_http_get_json(ws_url, token, "/api/sessions", &qs, CATALOG_READ_TIMEOUT_MS)?;
    core_parse_session_catalog(&raw)
}

/// Parses a `POST /api/sessions/{id}/open` or `GET /api/sessions/{id}/snapshot` JSON payload.
#[uniffi::export]
#[must_use]
pub fn core_parse_session_snapshot(
    raw_json: &str,
    fallback_session_id: &str,
) -> Option<CoreSessionSnapshot> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let session_id =
        opt_non_blank(&obj, "session_id").unwrap_or_else(|| fallback_session_id.to_owned());
    let usage = obj
        .get("usage")
        .filter(|v| v.is_object())
        .and_then(|u| serde_json::to_string(u).ok())
        .and_then(|raw| core_parse_context_usage(&raw));
    Some(CoreSessionSnapshot {
        cwd: opt_non_blank(&obj, "cwd"),
        loaded_from_agent: opt_bool(&obj, "loaded_from_agent", false),
        short_circuited: opt_bool(&obj, "short_circuited", false),
        replay_seq: opt_i64(&obj, "replay_seq", 0),
        items: parse_snapshot_items(obj.get("items").and_then(Value::as_array)),
        pending_permissions_json: parse_raw_object_list(
            obj.get("pending_permissions").and_then(Value::as_array),
        ),
        pending_elicitations_json: parse_raw_object_list(
            obj.get("pending_elicitations").and_then(Value::as_array),
        ),
        plan: parse_plan_steps(obj.get("plan").and_then(Value::as_array)),
        config_options: parse_config_options(obj.get("config_options").and_then(Value::as_array)),
        available_commands: parse_slash_commands(
            obj.get("available_commands").and_then(Value::as_array),
        ),
        active_turn: obj
            .get("active_turn")
            .filter(|v| v.is_object())
            .and_then(|t| parse_active_turn(t, &session_id)),
        usage,
        catalog_rev: opt_non_neg_u64(&obj, "catalog_rev"),
        session_id,
    })
}

/// Opens and reconciles a session via `POST /api/sessions/{id}/open`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_open_session(
    ws_url: &str,
    token: Option<String>,
    session_id: &str,
    agent_id: Option<String>,
    cwd: &str,
    mcp_servers: Vec<McpServerConfig>,
) -> Option<CoreSessionSnapshot> {
    if ws_url.trim().is_empty() || session_id.trim().is_empty() {
        return None;
    }
    let mcp_arr: Vec<Value> = mcp_servers
        .iter()
        .map(|srv| {
            json!({
                "type": "http",
                "name": srv.name,
                "url": srv.url,
                "headers": [],
            })
        })
        .collect();
    let mut payload = json!({
        "cwd": cwd,
        "mcp_servers": mcp_arr,
    });
    if let Some(aid) = agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("agent_id".to_owned(), Value::String(aid.to_owned()));
    }
    let encoded_sid = encode_path_segment(session_id)?;
    let endpoint = format!("/api/sessions/{encoded_sid}/open");
    let raw = core_http_post_json(
        ws_url,
        token,
        &endpoint,
        &payload.to_string(),
        OPEN_READ_TIMEOUT_MS,
    )?;
    core_parse_session_snapshot(&raw, session_id)
}

/// Fetches a session's persisted snapshot via `GET /api/sessions/{id}/snapshot`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_session_snapshot(
    ws_url: &str,
    token: Option<String>,
    session_id: &str,
    agent_id: Option<String>,
) -> Option<CoreSessionSnapshot> {
    if ws_url.trim().is_empty() || session_id.trim().is_empty() {
        return None;
    }
    let qs = agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_default(|aid| format!("agent={}", percent_encode(aid)));
    let encoded_sid = encode_path_segment(session_id)?;
    let endpoint = format!("/api/sessions/{encoded_sid}/snapshot");
    let raw = core_http_get_json(ws_url, token, &endpoint, &qs, CATALOG_READ_TIMEOUT_MS)?;
    core_parse_session_snapshot(&raw, session_id)
}
