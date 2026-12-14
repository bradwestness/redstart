//! Pure JSON parsers for Fleet Command Center & peer operations (`/api/fleet/*`).

use serde_json::Value;

use super::attention::parse_attention_item_value;
use super::fleet_ops_models::{
    CoreFleetAttentionItem, CoreFleetHostHealth, CoreFleetInboxResult, CoreFleetPeer,
    CoreFleetScheduleItem, CoreFleetSchedulesResult, CoreFleetSearchHit, CoreFleetSearchResult,
    CoreFleetSyncResult, CoreFleetUpdateHostOutcome, CoreFleetUpdateResult, CoreFleetWakeResult,
};
use crate::workspace_api_models::{CoreKeyValuePair, CoreScheduledTask};
use crate::workspace_api_parse::{opt_bool, opt_i32, opt_str_or};

const MAX_FLEET_ITEMS: usize = 256;
const MAX_FLEET_TAGS: usize = 64;
const MAX_SYNCED_PREFS: usize = 256;

fn opt_non_null_str(o: &Value, key: &str) -> Option<String> {
    let raw = o.get(key)?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        None
    } else {
        Some(raw.to_owned())
    }
}

fn opt_i64_opt(o: &Value, key: &str) -> Option<i64> {
    o.get(key)?.as_i64()
}

fn opt_f64_opt(o: &Value, key: &str) -> Option<f64> {
    o.get(key)?.as_f64().filter(|v| v.is_finite())
}

fn parse_string_list(arr: Option<&Vec<Value>>) -> Vec<String> {
    let Some(arr) = arr else {
        return Vec::new();
    };
    arr.iter()
        .take(MAX_FLEET_TAGS)
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn parse_peer_value(o: &Value) -> CoreFleetPeer {
    CoreFleetPeer {
        id: opt_str_or(o, "id", ""),
        name: opt_str_or(o, "name", ""),
        web_url: opt_str_or(o, "web_url", ""),
        ws_url: opt_str_or(o, "ws_url", ""),
        host_id: opt_non_null_str(o, "host_id"),
        tailnet_dns_name: opt_non_null_str(o, "tailnet_dns_name"),
        has_token: opt_bool(o, "has_token", false),
        mac_address: opt_non_null_str(o, "mac_address"),
        wol_broadcast: opt_non_null_str(o, "wol_broadcast"),
        can_wake: opt_bool(o, "can_wake", false),
        enabled: opt_bool(o, "enabled", true),
        source: opt_non_null_str(o, "source").unwrap_or_else(|| "manual".to_owned()),
        role: opt_non_null_str(o, "role"),
        tailscale_tags: parse_string_list(o.get("tailscale_tags").and_then(Value::as_array)),
    }
}

/// Parses a single peer JSON object.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_peer(raw_json: &str) -> Option<CoreFleetPeer> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    Some(parse_peer_value(&obj))
}

/// Parses `GET /api/fleet/inbox` JSON.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_inbox(raw_json: &str) -> Option<CoreFleetInboxResult> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let items = root
        .get("items")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_ITEMS)
                .filter(|v| v.is_object())
                .filter_map(|o| {
                    let item = parse_attention_item_value(o)?;
                    let host_id = opt_str_or(o, "host_id", "").trim().to_owned();
                    let host_name_raw = opt_str_or(o, "host_name", "").trim().to_owned();
                    let host_name = if host_name_raw.is_empty() {
                        host_id.clone()
                    } else {
                        host_name_raw
                    };
                    Some(CoreFleetAttentionItem {
                        host_id,
                        host_name,
                        host_web_url: opt_str_or(o, "host_web_url", "").trim().to_owned(),
                        host_ws_url: opt_str_or(o, "host_ws_url", "").trim().to_owned(),
                        is_self: opt_bool(o, "is_self", false),
                        item,
                    })
                })
                .collect()
        });
    Some(CoreFleetInboxResult {
        items,
        host_count: opt_i32(&root, "host_count", 1),
        reachable_hosts: opt_i32(&root, "reachable_hosts", 1),
    })
}

/// Parses `GET /api/fleet/health` JSON.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_health(raw_json: &str) -> Option<Vec<CoreFleetHostHealth>> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let hosts = root
        .get("hosts")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_ITEMS)
                .filter(|v| v.is_object())
                .map(|o| {
                    let host_id = opt_str_or(o, "host_id", "");
                    let peer_id_raw = opt_str_or(o, "peer_id", "");
                    let peer_id = if peer_id_raw.trim().is_empty() {
                        host_id.clone()
                    } else {
                        peer_id_raw
                    };
                    let gpu = o.get("gpu").filter(|v| v.is_object());
                    CoreFleetHostHealth {
                        peer_id,
                        host_id,
                        host_name: opt_str_or(o, "host_name", "Host"),
                        web_url: opt_str_or(o, "web_url", ""),
                        ws_url: opt_str_or(o, "ws_url", ""),
                        is_self: opt_bool(o, "is_self", false),
                        online: opt_bool(o, "online", false),
                        latency_ms: opt_i64_opt(o, "latency_ms"),
                        server_version: opt_non_null_str(o, "server_version"),
                        latest_version: opt_non_null_str(o, "latest_version"),
                        update_available: opt_bool(o, "update_available", false),
                        can_self_update: opt_bool(o, "can_self_update", false),
                        host_os: opt_non_null_str(o, "host_os"),
                        cpu_usage_pct: opt_f64_opt(o, "cpu_usage_pct"),
                        mem_used_mb: opt_i64_opt(o, "mem_used_mb"),
                        mem_total_mb: opt_i64_opt(o, "mem_total_mb"),
                        gpu_name: gpu.and_then(|g| opt_non_null_str(g, "name")),
                        gpu_mem_used_mb: gpu.and_then(|g| opt_i64_opt(g, "mem_used_mb")),
                        gpu_mem_total_mb: gpu.and_then(|g| opt_i64_opt(g, "mem_total_mb")),
                        active_turns: opt_i32(o, "active_turns", 0),
                        installed_agents: parse_string_list(
                            o.get("installed_agents").and_then(Value::as_array),
                        ),
                        running_agents: parse_string_list(
                            o.get("running_agents").and_then(Value::as_array),
                        ),
                        can_wake: opt_bool(o, "can_wake", false),
                        mac_address: opt_non_null_str(o, "mac_address"),
                        error: opt_non_null_str(o, "error"),
                    }
                })
                .collect()
        });
    Some(hosts)
}

/// Parses `GET /api/fleet/peers` JSON.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_peers(raw_json: &str) -> Option<Vec<CoreFleetPeer>> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let peers = root
        .get("peers")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_ITEMS)
                .filter(|v| v.is_object())
                .map(parse_peer_value)
                .collect()
        });
    Some(peers)
}

/// Parses `GET /api/fleet/schedules` JSON.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_schedules(raw_json: &str) -> Option<CoreFleetSchedulesResult> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let schedules = root
        .get("schedules")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_ITEMS)
                .filter(|v| v.is_object())
                .map(|o| CoreFleetScheduleItem {
                    host_id: opt_str_or(o, "host_id", ""),
                    host_name: opt_str_or(o, "host_name", "Host"),
                    host_web_url: opt_str_or(o, "host_web_url", ""),
                    is_self: opt_bool(o, "is_self", false),
                    task: CoreScheduledTask {
                        id: opt_str_or(o, "id", ""),
                        name: opt_str_or(o, "name", ""),
                        prompt: opt_str_or(o, "prompt", ""),
                        cron_expr: opt_str_or(o, "cron_expr", ""),
                        agent_id: opt_non_null_str(o, "agent_id"),
                        cwd: opt_str_or(o, "cwd", "."),
                        reuse_session: opt_bool(o, "reuse_session", false),
                        enabled: opt_bool(o, "enabled", true),
                        last_run_at: opt_i64_opt(o, "last_run_at"),
                        last_status: opt_non_null_str(o, "last_status"),
                        last_error: opt_non_null_str(o, "last_error"),
                        last_session_id: opt_non_null_str(o, "last_session_id"),
                        last_preview: opt_non_null_str(o, "last_preview"),
                        next_run_at: opt_i64_opt(o, "next_run_at"),
                    },
                })
                .collect()
        });
    Some(CoreFleetSchedulesResult {
        schedules,
        host_count: opt_i32(&root, "host_count", 1),
        reachable_hosts: opt_i32(&root, "reachable_hosts", 1),
    })
}

/// Parses `GET /api/fleet/search` JSON.
#[uniffi::export]
#[must_use]
pub fn core_parse_fleet_search(raw_json: &str) -> Option<CoreFleetSearchResult> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let hits = root
        .get("hits")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_ITEMS)
                .filter(|v| v.is_object())
                .map(|o| CoreFleetSearchHit {
                    host_id: opt_str_or(o, "host_id", ""),
                    host_name: opt_str_or(o, "host_name", "Host"),
                    host_web_url: opt_str_or(o, "host_web_url", ""),
                    host_ws_url: opt_str_or(o, "host_ws_url", ""),
                    is_self: opt_bool(o, "is_self", false),
                    session_id: opt_str_or(o, "session_id", ""),
                    agent_id: opt_non_null_str(o, "agent_id"),
                    session_title: opt_non_null_str(o, "session_title"),
                    cwd: opt_non_null_str(o, "cwd"),
                    snippet: opt_str_or(o, "snippet", ""),
                })
                .collect()
        });
    Some(CoreFleetSearchResult {
        hits,
        searched_hosts: opt_i32(&root, "searched_hosts", 1),
    })
}

pub(crate) fn parse_fleet_update_result(raw_json: &str) -> Option<CoreFleetUpdateResult> {
    let root = parse_object_or_empty(raw_json)?;
    let results: Vec<CoreFleetUpdateHostOutcome> = root
        .get("results")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_FLEET_ITEMS)
                .filter(|v| v.is_object())
                .map(|o| CoreFleetUpdateHostOutcome {
                    host_id: opt_str_or(o, "host_id", ""),
                    host_name: opt_str_or(o, "host_name", ""),
                    ok: opt_bool(o, "ok", true),
                    status: opt_str_or(o, "status", ""),
                    detail: opt_str_or(o, "detail", ""),
                })
                .collect()
        });
    let summary = if results.is_empty() {
        "No updates triggered.".to_owned()
    } else {
        let joined: Vec<String> = results
            .iter()
            .map(|r| format!("{}: {}", r.host_name, r.status))
            .collect();
        let s = joined.join(" · ");
        if s.trim().is_empty() {
            "Update dispatched.".to_owned()
        } else {
            s
        }
    };
    Some(CoreFleetUpdateResult { summary, results })
}

pub(crate) fn parse_fleet_wake_result(raw_json: &str) -> Option<CoreFleetWakeResult> {
    let root = parse_object_or_empty(raw_json)?;
    Some(CoreFleetWakeResult {
        ok: opt_bool(&root, "ok", true),
        detail: opt_str_or(&root, "detail", "Wake-on-LAN sent"),
        relayed_via: opt_non_null_str(&root, "relayed_via"),
    })
}

pub(crate) fn parse_fleet_sync_result(raw_json: &str) -> Option<CoreFleetSyncResult> {
    let root = parse_object_or_empty(raw_json)?;
    Some(CoreFleetSyncResult {
        peers_synced: opt_i32(&root, "peers_synced", 0),
        peers_failed: opt_i32(&root, "peers_failed", 0),
    })
}

pub(crate) fn parse_synced_prefs(raw_json: &str) -> Option<Vec<CoreKeyValuePair>> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let map = root.get("prefs")?.as_object()?;
    Some(
        map.iter()
            .take(MAX_SYNCED_PREFS)
            .map(|(k, v)| CoreKeyValuePair {
                key: k.clone(),
                value: match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                },
            })
            .collect(),
    )
}

pub(crate) fn parse_object_or_empty(raw_json: &str) -> Option<Value> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Some(Value::Object(serde_json::Map::new()));
    }
    let val: Value = serde_json::from_str(trimmed).ok()?;
    val.is_object().then_some(val)
}
