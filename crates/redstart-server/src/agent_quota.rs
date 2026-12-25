use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::agent_quota_cache::{
    CACHE_TTL_ERR, CACHE_TTL_OK, key_lock_for, read_cached, read_stale_cached, write_cached,
};
use crate::agent_quota_codex::{codex_sessions_dir, probe_codex_from_dir};
use crate::agent_quota_omp::{omp_not_running_entry, probe_omp};
use crate::registry::{AgentRegistry, AgentSpec};
use crate::workspace_cmd::run_command_stdout_bounded;

const QUOTA_CMD_TIMEOUT: Duration = Duration::from_secs(8);
const QUOTA_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_QUOTA_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_CONCURRENT_PROBES: usize = 4;

static PROBE_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_PROBES);

/// A single rolling or fixed quota window bucket (e.g. 5-hour or weekly limit).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AgentQuotaBucket {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Logical model group sharing one or more quota buckets.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AgentQuotaGroup {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub buckets: Vec<AgentQuotaBucket>,
}

/// Normalized account quota snapshot for a single configured/discovered ACP agent.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AgentQuotaEntry {
    pub agent_id: String,
    pub label: String,
    pub status: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub groups: Vec<AgentQuotaGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub fetched_at: u64,
    pub cached: bool,
}

/// Response payload for `GET /api/agents/quota` and the `agent_quota` MCP tool.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AgentQuotaResponse {
    pub fetched_at: u64,
    pub agents: Vec<AgentQuotaEntry>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn cache_key(spec: &AgentSpec) -> String {
    format!("{}:{}", spec.id, spec.command)
}

fn command_stem_lower(command: &str) -> String {
    Path::new(command)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(command)
        .to_ascii_lowercase()
}

fn is_agy_spec(spec: &AgentSpec) -> bool {
    command_stem_lower(&spec.command) == "agy"
}

fn is_codex_spec(spec: &AgentSpec) -> bool {
    let stem = command_stem_lower(&spec.command);
    spec.id == "codex" || stem == "codex" || stem == "codex-acp"
}

fn is_omp_spec(spec: &AgentSpec) -> bool {
    spec.id == "omp" || command_stem_lower(&spec.command) == "omp"
}

/// Normalizes a reset timestamp, dropping Unix epoch sentinel values (`1970-01-01` / `1969-12-31`
/// or numeric values `<= 86400`) emitted for untouched quota windows.
#[must_use]
pub(crate) fn sanitize_reset_time(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("1970-01-01") || trimmed.starts_with("1969-12-31") {
        return None;
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        let secs = if n > 1_000_000_000_000 { n / 1000 } else { n };
        if secs <= 86_400 {
            return None;
        }
        return Some(secs.to_string());
    }
    Some(trimmed.to_owned())
}

/// Clamps a unit-interval quota fraction (such as `remaining_fraction` or `used_fraction`) into
/// `[0.0, 1.0]`, rejecting non-finite or negative values without misinterpreting small overshoots
/// above `1.0` (e.g. `1.0001`) as percentages.
#[must_use]
pub(crate) fn clamp_fraction(v: f64) -> Option<f64> {
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some(v.clamp(0.0, 1.0))
}

#[must_use]
pub(crate) fn opt_str(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Parses `agy usage --json` stdout into normalized quota groups and top-level description.
pub(crate) fn parse_agy_usage_json(
    stdout: &str,
) -> Result<(Option<String>, Vec<AgentQuotaGroup>), String> {
    let trimmed = stdout.trim();
    let json_slice = trimmed.find('{').map_or(trimmed, |idx| &trimmed[idx..]);
    let root: Value = serde_json::from_str(json_slice)
        .map_err(|e| format!("failed to parse `agy usage --json` output: {e}"))?;

    if let Some(status) = root.get("status").and_then(Value::as_str)
        && !status.eq_ignore_ascii_case("SUCCESS")
    {
        let detail = root
            .get("error")
            .and_then(Value::as_str)
            .or_else(|| root.get("response").and_then(Value::as_str))
            .unwrap_or("non-success status");
        return Err(format!("agy usage returned {status}: {detail}"));
    }

    let data = root
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(Value::as_object)
        .ok_or_else(|| "agy usage JSON missing command.data".to_owned())?;

    let description = opt_str(data, "description");
    let groups_arr = data
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut groups = Vec::with_capacity(groups_arr.len());
    for g in &groups_arr {
        let Some(g_obj) = g.as_object() else {
            continue;
        };
        let name = opt_str(g_obj, "name").unwrap_or_else(|| "Quota".to_owned());
        let g_desc = opt_str(g_obj, "description");
        let buckets = g_obj
            .get("buckets")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(Value::as_object)
                    .map(parse_agy_bucket)
                    .collect()
            });
        groups.push(AgentQuotaGroup {
            name,
            description: g_desc,
            buckets,
        });
    }

    Ok((description, groups))
}

fn parse_agy_bucket(b_obj: &serde_json::Map<String, Value>) -> AgentQuotaBucket {
    let id = opt_str(b_obj, "id").unwrap_or_else(|| "bucket".to_owned());
    let label = opt_str(b_obj, "name").unwrap_or_else(|| id.clone());
    let window = opt_str(b_obj, "window");
    let remaining = b_obj
        .get("remaining_fraction")
        .and_then(Value::as_f64)
        .and_then(clamp_fraction);
    let used = remaining.map(|r| (1.0 - r).clamp(0.0, 1.0));
    let reset_time = sanitize_reset_time(b_obj.get("reset_time").and_then(Value::as_str));
    let description = opt_str(b_obj, "description");
    AgentQuotaBucket {
        id,
        label,
        window,
        remaining_fraction: remaining,
        used_fraction: used,
        reset_time,
        description,
    }
}

fn status_entry(
    spec: &AgentSpec,
    status: &str,
    source: &str,
    description: Option<String>,
    error: Option<String>,
) -> AgentQuotaEntry {
    AgentQuotaEntry {
        agent_id: spec.id.clone(),
        label: spec.label.clone(),
        status: status.to_owned(),
        source: source.to_owned(),
        plan_type: None,
        description,
        groups: Vec::new(),
        error,
        fetched_at: now_unix_secs(),
        cached: false,
    }
}

async fn probe_agy(spec: &AgentSpec) -> AgentQuotaEntry {
    let now = now_unix_secs();
    let mut cmd = Command::new(&spec.command);
    crate::agent_env::apply_tokio_agent_env(&mut cmd, Some(&spec.id));
    cmd.args(["usage", "--json"]);
    match run_command_stdout_bounded(cmd, MAX_QUOTA_OUTPUT_BYTES, QUOTA_CMD_TIMEOUT).await {
        Ok((stdout, _truncated)) => match parse_agy_usage_json(&String::from_utf8_lossy(&stdout)) {
            Ok((description, groups)) => AgentQuotaEntry {
                agent_id: spec.id.clone(),
                label: spec.label.clone(),
                status: "ok".to_owned(),
                source: "cli:agy".to_owned(),
                plan_type: None,
                description,
                groups,
                error: None,
                fetched_at: now,
                cached: false,
            },
            Err(err) => status_entry(spec, "error", "cli:agy", None, Some(err)),
        },
        Err(err) => status_entry(
            spec,
            "error",
            "cli:agy",
            None,
            Some(format!("agy usage probe failed: {err}")),
        ),
    }
}

async fn probe_codex_timed(spec: &AgentSpec) -> AgentQuotaEntry {
    let spec_clone = spec.clone();
    let handle = tokio::task::spawn_blocking(move || {
        let Some(dir) = codex_sessions_dir() else {
            return status_entry(
                &spec_clone,
                "unavailable",
                "local:codex_sessions",
                Some("Unable to resolve local Codex home directory.".to_owned()),
                None,
            );
        };
        probe_codex_from_dir(&spec_clone, &dir)
    });
    match tokio::time::timeout(QUOTA_CMD_TIMEOUT, handle).await {
        Ok(Ok(entry)) => entry,
        Ok(Err(e)) => status_entry(
            spec,
            "error",
            "local:codex_sessions",
            None,
            Some(format!("codex quota task failed: {e}")),
        ),
        Err(_) => status_entry(
            spec,
            "error",
            "local:codex_sessions",
            None,
            Some("codex quota probe timed out".to_owned()),
        ),
    }
}

fn busy_fallback(spec: &AgentSpec, key: &str, force_refresh: bool) -> AgentQuotaEntry {
    if !force_refresh && let Some(stale) = read_stale_cached(key) {
        return stale;
    }
    status_entry(
        spec,
        "error",
        "none",
        None,
        Some("quota probe busy; retry shortly".to_owned()),
    )
}

async fn probe_single_spec(
    registry: &AgentRegistry,
    spec: AgentSpec,
    allow_omp_spawn: bool,
    force_refresh: bool,
) -> AgentQuotaEntry {
    let key = cache_key(&spec);
    if !force_refresh && let Some(cached) = read_cached(&key) {
        return cached;
    }

    if !is_agy_spec(&spec) && !is_codex_spec(&spec) && !is_omp_spec(&spec) {
        return status_entry(
            &spec,
            "unsupported",
            "none",
            Some(
                "On-demand account quota is not exposed by this CLI; per-turn token usage still appears during active sessions."
                    .to_owned(),
            ),
            None,
        );
    }
    if is_omp_spec(&spec) && !allow_omp_spawn && registry.get_running(&spec.id).is_none() {
        return omp_not_running_entry(&spec);
    }

    // Serialize per-key probes first so concurrent callers coalesce onto a single live probe
    // instead of spawning duplicate child processes.
    let key_lock = key_lock_for(&key);
    let Ok(_key_guard) = tokio::time::timeout(QUOTA_ACQUIRE_TIMEOUT, key_lock.lock()).await else {
        return busy_fallback(&spec, &key, force_refresh);
    };

    if !force_refresh && let Some(cached) = read_cached(&key) {
        return cached;
    }

    let Ok(permit_res) =
        tokio::time::timeout(QUOTA_ACQUIRE_TIMEOUT, PROBE_SEMAPHORE.acquire()).await
    else {
        return busy_fallback(&spec, &key, force_refresh);
    };
    let Ok(_permit) = permit_res else {
        return status_entry(
            &spec,
            "error",
            "none",
            None,
            Some("quota probe concurrency limiter closed".to_owned()),
        );
    };

    let started_at = Instant::now();
    let (entry, should_cache) = if is_agy_spec(&spec) {
        (probe_agy(&spec).await, true)
    } else if is_codex_spec(&spec) {
        (probe_codex_timed(&spec).await, true)
    } else {
        probe_omp(registry, &spec, allow_omp_spawn, QUOTA_CMD_TIMEOUT).await
    };

    if should_cache {
        let ttl = if entry.status == "ok" {
            CACHE_TTL_OK
        } else {
            CACHE_TTL_ERR
        };
        write_cached(key, entry.clone(), ttl, started_at);
    }
    entry
}

/// Probes account quota for matching configured/discovered ACP agents (or all if `agent_filter` is `None`).
pub async fn collect_agent_quotas(
    registry: &AgentRegistry,
    agent_filter: Option<&str>,
    force_refresh: bool,
) -> AgentQuotaResponse {
    let filter_norm = agent_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let allow_omp_spawn = filter_norm.is_some();
    let specs: Vec<AgentSpec> = registry
        .list_specs()
        .into_iter()
        .filter(|spec| {
            filter_norm
                .as_ref()
                .is_none_or(|target| spec.id.eq_ignore_ascii_case(target))
        })
        .collect();

    let agents = join_all(
        specs
            .into_iter()
            .map(|spec| probe_single_spec(registry, spec, allow_omp_spawn, force_refresh)),
    )
    .await;

    AgentQuotaResponse {
        fetched_at: now_unix_secs(),
        agents,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agy_usage_json_and_strips_epoch_sentinel() {
        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"description":"Shared limits","groups":[{"name":"Gemini Models","description":"Gemini 4 Neon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.7838,"reset_time":"2026-12-12T22:04:05Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.8668,"reset_time":"2026-12-07T05:24:57Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
        let (desc, groups) = parse_agy_usage_json(raw).expect("valid agy json");
        assert_eq!(desc.as_deref(), Some("Shared limits"));
        assert_eq!(groups.len(), 2);
        let weekly = &groups[0].buckets[0];
        assert_eq!(weekly.id, "gemini-weekly");
        assert!((weekly.remaining_fraction.unwrap() - 0.7838).abs() < 1e-6);
        assert!((weekly.used_fraction.unwrap() - 0.2162).abs() < 1e-6);
        assert_eq!(weekly.reset_time.as_deref(), Some("2026-12-12T22:04:05Z"));
        assert_eq!(groups[1].buckets[0].reset_time, None);
    }

    #[test]
    fn clamp_fraction_clamps_overshoots_to_one_instead_of_dividing_by_hundred() {
        assert_eq!(clamp_fraction(0.0), Some(0.0));
        assert_eq!(clamp_fraction(0.994), Some(0.994));
        assert_eq!(clamp_fraction(1.0), Some(1.0));
        assert_eq!(clamp_fraction(1.0001), Some(1.0));
        assert_eq!(clamp_fraction(1.05), Some(1.0));
        assert_eq!(clamp_fraction(150.0), Some(1.0));
        assert_eq!(clamp_fraction(-0.01), None);
        assert_eq!(clamp_fraction(f64::NAN), None);
        assert_eq!(clamp_fraction(f64::INFINITY), None);

        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1.0005}]}]}}}"#;
        let (_, groups) = parse_agy_usage_json(raw).expect("valid agy json");
        let weekly = &groups[0].buckets[0];
        assert_eq!(weekly.remaining_fraction, Some(1.0));
        assert_eq!(weekly.used_fraction, Some(0.0));
    }

    #[test]
    fn sanitize_reset_time_rejects_epoch_sentinels() {
        assert_eq!(sanitize_reset_time(Some("1970-01-01T00:00:00Z")), None);
        assert_eq!(sanitize_reset_time(Some("1969-12-31T18:00:00-06:00")), None);
        assert_eq!(sanitize_reset_time(Some("0")), None);
        assert_eq!(
            sanitize_reset_time(Some("2026-12-12T22:04:05Z")).as_deref(),
            Some("2026-12-12T22:04:05Z")
        );
    }

    #[test]
    fn is_agy_spec_requires_agy_executable_stem() {
        let make = |id: &str, cmd: &str| AgentSpec {
            id: id.to_owned(),
            label: id.to_owned(),
            command: cmd.to_owned(),
            args: Vec::new(),
            cwd: None,
        };
        assert!(is_agy_spec(&make("agy", "agy")));
        assert!(is_agy_spec(&make("custom-agy", "/usr/local/bin/agy")));
        assert!(!is_agy_spec(&make("agy", "/usr/bin/env")));
        assert!(!is_agy_spec(&make("agy", "python3")));
        assert!(!is_agy_spec(&make("agy", "sh")));
    }
}
