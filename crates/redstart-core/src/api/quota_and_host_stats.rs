//! Shared typed REST API clients and parsers for `/api/agents/quota` and `/host/stats`.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::ACCEPT;
use serde_json::Value;

use crate::http_client::{
    CoreCancelToken, DEFAULT_READ_TIMEOUT_MS, MAX_JSON_RESPONSE_BYTES, block_on_http_cancellable,
    candidate_http_endpoints, get_json_with_cap, percent_encode, read_response_bounded_pub,
    shared_http_client,
};
use crate::workspace_api_parse::{opt_bool, opt_i32, opt_i64, opt_str_or, opt_trimmed};

const QUOTA_READ_TIMEOUT_MS: u64 = 10_000;
const FLEET_QUOTA_READ_TIMEOUT_MS: u64 = 20_000;
const MAX_QUOTA_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_QUOTA_AGENTS: usize = 64;
const MAX_QUOTA_GROUPS: usize = 32;
const MAX_QUOTA_BUCKETS: usize = 64;

const MAX_LOAD_AVG: usize = 16;
const MAX_GPUS: usize = 32;
const MAX_RUNNING_AGENTS: usize = 64;
const MAX_HOST_CHART_CANDIDATES: usize = 64;

/// A single rate-limit / quota bucket for an agent model family or window.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentQuotaBucket {
    pub id: String,
    pub label: String,
    pub window: Option<String>,
    pub remaining_fraction: Option<f64>,
    pub used_fraction: Option<f64>,
    pub reset_time: Option<String>,
    pub description: Option<String>,
}

/// Logical grouping of quota buckets for an agent.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentQuotaGroup {
    pub name: String,
    pub description: Option<String>,
    pub buckets: Vec<CoreAgentQuotaBucket>,
}

/// Quota snapshot entry for a single configured agent.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentQuotaEntry {
    pub agent_id: String,
    pub label: String,
    pub status: String,
    pub source: String,
    pub plan_type: Option<String>,
    pub description: Option<String>,
    pub groups: Vec<CoreAgentQuotaGroup>,
    pub error: Option<String>,
    pub fetched_at: i64,
    pub cached: bool,
    pub host_id: Option<String>,
    pub host_name: Option<String>,
}

/// Response from `GET /api/agents/quota`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentQuotaSnapshot {
    pub fetched_at: i64,
    pub agents: Vec<CoreAgentQuotaEntry>,
    pub host_count: u32,
}

/// GPU telemetry entry inside `/host/stats`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGpuStats {
    pub name: String,
    pub temp_c: Option<i32>,
    pub util_pct: Option<i32>,
    pub mem_used_mb: Option<i64>,
    pub mem_total_mb: Option<i64>,
}

/// Candidate SVG chart entry inside `/host/stats`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreHostChartSvg {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub svg: String,
}

/// Response from `GET /host/stats`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreHostStats {
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub uptime_secs: Option<i64>,
    pub load_avg: Vec<f64>,
    pub cpu_cores: i32,
    pub cpu_usage_pct: Option<f64>,
    pub mem_used_mb: Option<i64>,
    pub mem_total_mb: Option<i64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    pub gpu: Option<CoreGpuStats>,
    pub gpus: Vec<CoreGpuStats>,
    pub running_agents: Vec<String>,
    pub sample_interval_secs: Option<i32>,
    pub window: String,
    pub charts: Vec<CoreHostChartSvg>,
}

fn opt_finite_fraction(val: &Value, key: &str) -> Option<f64> {
    let v = val.get(key)?.as_f64()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some(v.clamp(0.0, 1.0))
}

fn opt_finite_f64(val: &Value, key: &str) -> Option<f64> {
    val.get(key)?.as_f64().filter(|v| v.is_finite())
}

fn opt_i32_opt(val: &Value, key: &str) -> Option<i32> {
    val.get(key)?.as_i64().and_then(|v| i32::try_from(v).ok())
}

fn opt_i64_opt(val: &Value, key: &str) -> Option<i64> {
    val.get(key)?.as_i64()
}

fn parse_quota_bucket(obj: &Value) -> CoreAgentQuotaBucket {
    let id = opt_trimmed(obj, "id").unwrap_or_else(|| "bucket".to_owned());
    let label = opt_trimmed(obj, "label").unwrap_or_else(|| id.clone());
    let rem = opt_finite_fraction(obj, "remaining_fraction");
    let used = opt_finite_fraction(obj, "used_fraction")
        .or_else(|| rem.map(|r| (1.0 - r).clamp(0.0, 1.0)));
    let remaining_fraction = rem.or_else(|| used.map(|u| (1.0 - u).clamp(0.0, 1.0)));
    CoreAgentQuotaBucket {
        id,
        label,
        window: opt_trimmed(obj, "window"),
        remaining_fraction,
        used_fraction: used,
        reset_time: opt_trimmed(obj, "reset_time"),
        description: opt_trimmed(obj, "description"),
    }
}

fn parse_quota_group(obj: &Value) -> CoreAgentQuotaGroup {
    let buckets = obj
        .get("buckets")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_QUOTA_BUCKETS)
                .filter(|v| v.is_object())
                .map(parse_quota_bucket)
                .collect()
        });
    CoreAgentQuotaGroup {
        name: opt_trimmed(obj, "name").unwrap_or_else(|| "Quota".to_owned()),
        description: opt_trimmed(obj, "description"),
        buckets,
    }
}

fn parse_quota_entry(obj: &Value) -> Option<CoreAgentQuotaEntry> {
    let agent_id = opt_trimmed(obj, "agent_id")?;
    let label = opt_trimmed(obj, "label").unwrap_or_else(|| agent_id.clone());
    let status = opt_trimmed(obj, "status").unwrap_or_else(|| "unknown".to_owned());
    let source = opt_trimmed(obj, "source").unwrap_or_else(|| "none".to_owned());
    let groups = obj
        .get("groups")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_QUOTA_GROUPS)
                .filter(|v| v.is_object())
                .map(parse_quota_group)
                .collect()
        });
    Some(CoreAgentQuotaEntry {
        agent_id,
        label,
        status,
        source,
        plan_type: opt_trimmed(obj, "plan_type"),
        description: opt_trimmed(obj, "description"),
        groups,
        error: opt_trimmed(obj, "error"),
        fetched_at: opt_i64(obj, "fetched_at", 0),
        cached: opt_bool(obj, "cached", false),
        host_id: opt_trimmed(obj, "host_id"),
        host_name: opt_trimmed(obj, "host_name"),
    })
}

/// Parses a `GET /api/agents/quota` JSON response body.
#[uniffi::export]
#[must_use]
pub fn core_parse_agent_quota(raw_json: &str) -> Option<CoreAgentQuotaSnapshot> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let agents = root
        .get("agents")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_QUOTA_AGENTS)
                .filter(|v| v.is_object())
                .filter_map(parse_quota_entry)
                .collect()
        });
    let host_count = u32::try_from(opt_i64(&root, "host_count", 1).max(1)).unwrap_or(1);
    Some(CoreAgentQuotaSnapshot {
        fetched_at: opt_i64(&root, "fetched_at", 0),
        agents,
        host_count,
    })
}

fn quota_read_timeout_ms(scope: Option<&str>) -> u64 {
    if scope
        .map(str::trim)
        .is_some_and(|s| s.eq_ignore_ascii_case("all") || s.eq_ignore_ascii_case("fleet"))
    {
        FLEET_QUOTA_READ_TIMEOUT_MS
    } else {
        QUOTA_READ_TIMEOUT_MS
    }
}

/// Fetches agent quota data via `GET /api/agents/quota` with optional cooperative cancellation.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_agent_quota(
    ws_url: &str,
    token: Option<String>,
    agent_id: Option<String>,
    force_refresh: bool,
    scope: Option<String>,
    cancel_token: Option<Arc<CoreCancelToken>>,
) -> Option<CoreAgentQuotaSnapshot> {
    let read_timeout_ms = quota_read_timeout_ms(scope.as_deref());
    let mut query_parts = Vec::new();
    if let Some(sc) = scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query_parts.push(format!("scope={}", percent_encode(sc)));
    }
    if let Some(aid) = agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query_parts.push(format!("agent={}", percent_encode(aid)));
    }
    if force_refresh {
        query_parts.push("refresh=1".to_owned());
    }
    let candidates = candidate_http_endpoints(ws_url, "/api/agents/quota");
    if candidates.is_empty() {
        return None;
    }
    let qs = query_parts.join("&");
    block_on_http_cancellable(cancel_token, async move {
        for base in candidates {
            let full_url = if qs.is_empty() {
                base
            } else {
                format!("{base}?{qs}")
            };
            let mut req = shared_http_client()
                .get(&full_url)
                .timeout(Duration::from_millis(read_timeout_ms))
                .header(ACCEPT, "application/json");
            if let Some(tok) = token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                req = req.bearer_auth(tok);
            }
            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) if err.is_connect() => continue,
                Err(_) => return None,
            };
            let status = resp.status().as_u16();
            if status == 404 {
                continue;
            }
            if !(200..=299).contains(&status) {
                return None;
            }
            let bytes = read_response_bounded_pub(resp, MAX_QUOTA_RESPONSE_BYTES).await?;
            let text = String::from_utf8(bytes).ok()?;
            return core_parse_agent_quota(&text);
        }
        None
    })
    .flatten()
}

fn parse_gpu_stats(obj: &Value) -> CoreGpuStats {
    CoreGpuStats {
        name: opt_str_or(obj, "name", "GPU"),
        temp_c: opt_i32_opt(obj, "temp_c"),
        util_pct: opt_i32_opt(obj, "util_pct"),
        mem_used_mb: opt_i64_opt(obj, "mem_used_mb"),
        mem_total_mb: opt_i64_opt(obj, "mem_total_mb"),
    }
}

/// Parses a `GET /host/stats` JSON response body.
#[uniffi::export]
#[must_use]
pub fn core_parse_host_stats(raw_json: &str) -> Option<CoreHostStats> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let load_avg = root
        .get("load_avg")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_LOAD_AVG)
                .map(|v| v.as_f64().filter(|n| n.is_finite()).unwrap_or(0.0))
                .collect()
        });
    let mut gpus: Vec<CoreGpuStats> =
        root.get("gpus")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .take(MAX_GPUS)
                    .filter(|v| v.is_object())
                    .map(parse_gpu_stats)
                    .collect()
            });
    let gpu = gpus.first().cloned().or_else(|| {
        root.get("gpu")
            .filter(|v| v.is_object())
            .map(parse_gpu_stats)
    });
    if gpus.is_empty()
        && let Some(single) = &gpu
    {
        gpus.push(single.clone());
    }
    let running_agents = root
        .get("running_agents")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_RUNNING_AGENTS)
                .filter_map(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
                .collect()
        });
    let window = opt_trimmed(&root, "window")
        .filter(|w| matches!(w.as_str(), "3m" | "15m" | "1h" | "24h"))
        .unwrap_or_else(|| "3m".to_owned());
    let charts = root
        .get("charts")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_HOST_CHART_CANDIDATES)
                .filter(|v| v.is_object())
                .filter_map(|obj| {
                    let id = opt_trimmed(obj, "id")?;
                    Some(CoreHostChartSvg {
                        title: opt_str_or(obj, "title", &id),
                        subtitle: opt_str_or(obj, "subtitle", ""),
                        svg: opt_str_or(obj, "svg", ""),
                        id,
                    })
                })
                .collect()
        });

    Some(CoreHostStats {
        hostname: opt_str_or(&root, "hostname", "workstation"),
        os: opt_str_or(&root, "os", ""),
        arch: opt_str_or(&root, "arch", ""),
        uptime_secs: opt_i64_opt(&root, "uptime_secs"),
        load_avg,
        cpu_cores: opt_i32(&root, "cpu_cores", 1),
        cpu_usage_pct: opt_finite_f64(&root, "cpu_usage_pct"),
        mem_used_mb: opt_i64_opt(&root, "mem_used_mb"),
        mem_total_mb: opt_i64_opt(&root, "mem_total_mb"),
        disk_used_gb: opt_finite_f64(&root, "disk_used_gb"),
        disk_total_gb: opt_finite_f64(&root, "disk_total_gb"),
        gpu,
        gpus,
        running_agents,
        sample_interval_secs: opt_i32_opt(&root, "sample_interval_secs"),
        window,
        charts,
    })
}

/// Fetches host telemetry and chart SVGs via `GET /host/stats`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_host_stats(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    is_dark: bool,
    window: &str,
) -> Option<CoreHostStats> {
    let theme = if is_dark { "dark" } else { "light" };
    let qs = format!(
        "cwd={}&theme={theme}&window={}",
        percent_encode(cwd),
        percent_encode(window)
    );
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/host/stats",
        &qs,
        DEFAULT_READ_TIMEOUT_MS,
        MAX_JSON_RESPONSE_BYTES,
    )?;
    core_parse_host_stats(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_scope_uses_extended_quota_read_timeout() {
        assert_eq!(quota_read_timeout_ms(None), QUOTA_READ_TIMEOUT_MS);
        assert_eq!(quota_read_timeout_ms(Some("local")), QUOTA_READ_TIMEOUT_MS);
        assert_eq!(quota_read_timeout_ms(Some("")), QUOTA_READ_TIMEOUT_MS);
        assert_eq!(
            quota_read_timeout_ms(Some("all")),
            FLEET_QUOTA_READ_TIMEOUT_MS
        );
        assert_eq!(
            quota_read_timeout_ms(Some(" ALL ")),
            FLEET_QUOTA_READ_TIMEOUT_MS
        );
        assert_eq!(
            quota_read_timeout_ms(Some("fleet")),
            FLEET_QUOTA_READ_TIMEOUT_MS
        );
    }
}
