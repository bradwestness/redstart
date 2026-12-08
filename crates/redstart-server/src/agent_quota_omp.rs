use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::agent::AgentHandle;
use crate::agent_quota::AgentQuotaEntry;
#[cfg(test)]
use crate::agent_quota_omp_parse::MAX_OMP_REPORTS;
use crate::agent_quota_omp_parse::{MAX_FIELD_CHARS, parse_omp_usage_result};
use crate::agent_rpc_waiter::extract_error_detail;
use crate::registry::{AgentRegistry, AgentSpec};
use crate::session_catalog::{ensure_agent_initialized, next_catalog_seq};

const OMP_START_WAIT: Duration = Duration::from_secs(3);

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

async fn wait_for_running_bounded(handle: &AgentHandle, max_wait: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + max_wait;
    while !handle.is_running() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    true
}

pub(crate) fn omp_status_entry(
    spec: &AgentSpec,
    status: &str,
    description: Option<String>,
    error: Option<String>,
) -> AgentQuotaEntry {
    AgentQuotaEntry {
        agent_id: spec.id.clone(),
        label: spec.label.clone(),
        status: status.to_owned(),
        source: "acp:omp".to_owned(),
        plan_type: None,
        description,
        groups: Vec::new(),
        error,
        fetched_at: now_unix_secs(),
        cached: false,
    }
}

fn omp_err(spec: &AgentSpec, msg: impl Into<String>) -> (AgentQuotaEntry, bool) {
    (
        omp_status_entry(spec, "error", None, Some(msg.into())),
        true,
    )
}

fn omp_rpc_error_entry(spec: &AgentSpec, err_obj: &Value) -> (AgentQuotaEntry, bool) {
    let code = err_obj.get("code").and_then(Value::as_i64);
    let detail: String = extract_error_detail(err_obj)
        .chars()
        .take(MAX_FIELD_CHARS)
        .collect();
    let low = detail.to_ascii_lowercase();
    if code == Some(-32601)
        || low.contains("unknown acp ext method")
        || low.contains("method not found")
    {
        let msg = "This Oh My Pi version does not expose the `_omp/usage` ACP extension.";
        return (
            omp_status_entry(spec, "unsupported", Some(msg.to_owned()), None),
            true,
        );
    }
    omp_err(spec, format!("omp _omp/usage returned error: {detail}"))
}

/// Returns an uncached `"unavailable"` entry used when `omp` is not yet running during a broad
/// multi-agent scan so we never acquire probe slots or spawn an idle `omp acp` daemon.
#[must_use]
pub(crate) fn omp_not_running_entry(spec: &AgentSpec) -> AgentQuotaEntry {
    omp_status_entry(
        spec,
        "unavailable",
        Some("Select Oh My Pi to start it and query live provider quota.".to_owned()),
        None,
    )
}

async fn probe_omp_handle(
    handle: &AgentHandle,
    spec: &AgentSpec,
    timeout: Duration,
) -> (AgentQuotaEntry, bool) {
    if !wait_for_running_bounded(handle, OMP_START_WAIT.min(timeout)).await {
        return omp_err(spec, "omp ACP subprocess is not running");
    }
    if !ensure_agent_initialized(handle, "rs-quota").await {
        return omp_err(spec, "failed to initialize omp ACP subprocess");
    }
    let req_id = format!("rs-quota-omp-{}", next_catalog_seq());
    let req_line = json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "_omp/usage",
        "params": {}
    })
    .to_string();

    let resp = match handle.call_internal_rpc(&req_id, req_line, timeout).await {
        Ok(v) => v,
        Err(err) => return omp_err(spec, format!("omp _omp/usage probe failed: {err}")),
    };
    if let Some(err_obj) = resp.get("error").filter(|e| !e.is_null()) {
        return omp_rpc_error_entry(spec, err_obj);
    }
    let result = resp.get("result").unwrap_or(&Value::Null);
    (parse_omp_usage_result(spec, result, now_unix_secs()), true)
}

/// Queries live provider quota reports from `omp acp` via its `_omp/usage` extension RPC, bounded
/// end-to-end by `timeout` so startup + initialize + RPC can never hold probe permits longer than
/// the single probe budget.
pub(crate) async fn probe_omp(
    registry: &AgentRegistry,
    spec: &AgentSpec,
    allow_spawn: bool,
    timeout: Duration,
) -> (AgentQuotaEntry, bool) {
    let handle = if let Some(running) = registry.get_running(&spec.id) {
        running
    } else if allow_spawn {
        let Some(spawned) = registry.get_or_spawn(&spec.id) else {
            return omp_err(spec, "failed to start omp ACP subprocess");
        };
        spawned
    } else {
        return (omp_not_running_entry(spec), false);
    };

    tokio::time::timeout(timeout, probe_omp_handle(&handle, spec, timeout))
        .await
        .unwrap_or_else(|_| omp_err(spec, "omp _omp/usage probe timed out"))
}

#[cfg(test)]
#[path = "agent_quota_omp_tests.rs"]
mod tests;
