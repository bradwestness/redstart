//! Shared typed REST API client and JSON parser for the Visual Session Tree & Live DAG Agent Hub.

use redstart_protocol::agent_hub::{
    AgentHubAvailableActions, AgentHubCounts, AgentHubNode, AgentHubRailNodeKind, AgentHubRailRow,
    AgentHubRailTrackKind, AgentHubSnapshot, AgentHubTelemetrySummary, format_telemetry_compact,
};
use reqwest::Method;
use serde_json::{Value, json};

use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, HttpRequestSpec, MAX_CONTROL_RESPONSE_BYTES, MAX_JSON_RESPONSE_BYTES,
    encode_path_segment, get_json_with_cap, percent_encode, request_bytes,
};
use crate::workspace_api_models::{
    CoreRailNode, CoreRailNodeKind, CoreRailTrack, CoreRailTrackKind, CoreSemanticRailRow,
};

const ACTION_TIMEOUT_MS: u64 = 15_000;

/// UniFFI-exported Agent Hub summary counters for toolbar pills and filter tabs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct CoreAgentHubCounts {
    pub total: u32,
    pub active: u32,
    pub waiting_children: u32,
    pub interrupted: u32,
    pub forks: u32,
    pub dag_runs: u32,
}

impl From<AgentHubCounts> for CoreAgentHubCounts {
    fn from(c: AgentHubCounts) -> Self {
        Self {
            total: c.total,
            active: c.active,
            waiting_children: c.waiting_children,
            interrupted: c.interrupted,
            forks: c.forks,
            dag_runs: c.dag_runs,
        }
    }
}

/// UniFFI-exported compact `turn_telemetry` summary with pre-formatted compact badge label.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentHubTelemetry {
    pub turns: u32,
    pub model_id: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub duration_ms: u64,
    pub tokens_per_sec: Option<f64>,
    pub tool_calls: u32,
    pub compact_label: String,
}

impl From<AgentHubTelemetrySummary> for CoreAgentHubTelemetry {
    fn from(t: AgentHubTelemetrySummary) -> Self {
        let compact_label = format_telemetry_compact(&t);
        Self {
            turns: t.turns,
            model_id: t.model_id,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            duration_ms: t.duration_ms,
            tokens_per_sec: t.tokens_per_sec,
            tool_calls: t.tool_calls,
            compact_label,
        }
    }
}

/// UniFFI-exported host-evaluated action affordances for a tree node.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct CoreAgentHubActions {
    pub can_jump: bool,
    pub can_steer: bool,
    pub can_fork: bool,
    pub can_wake_dag: bool,
    pub can_rewind_retry: bool,
    pub can_cancel: bool,
}

impl From<AgentHubAvailableActions> for CoreAgentHubActions {
    fn from(a: AgentHubAvailableActions) -> Self {
        Self {
            can_jump: a.can_jump,
            can_steer: a.can_steer,
            can_fork: a.can_fork,
            can_wake_dag: a.can_wake_dag,
            can_rewind_retry: a.can_rewind_retry,
            can_cancel: a.can_cancel,
        }
    }
}

/// UniFFI-exported unified tree node (session, fork, revision, subagent, durable DAG run/child).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentHubNode {
    pub node_id: String,
    pub parent_ids: Vec<String>,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub host_id: Option<String>,
    pub host_name: Option<String>,
    pub host_web_url: Option<String>,
    pub host_ws_url: Option<String>,
    pub cwd: Option<String>,
    pub role: Option<String>,
    pub updated_at: i64,
    pub depth: u32,
    pub telemetry: Option<CoreAgentHubTelemetry>,
    pub actions: CoreAgentHubActions,
    pub rail: CoreSemanticRailRow,
}

/// UniFFI-exported Visual Session Tree & Live DAG Agent Hub snapshot.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreAgentHubSnapshot {
    pub generated_at_ms: i64,
    pub palette: Vec<String>,
    pub counts: CoreAgentHubCounts,
    pub nodes: Vec<CoreAgentHubNode>,
    pub host_count: u32,
    pub reachable_hosts: u32,
}

/// UniFFI-exported result of forking/branching a session from the Agent Hub.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAgentHubForkResult {
    pub session_id: String,
    pub parent_session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub title: String,
}

fn convert_rail_row(rail: AgentHubRailRow) -> CoreSemanticRailRow {
    let node_kind = match rail.node.kind {
        AgentHubRailNodeKind::Commit => CoreRailNodeKind::Commit,
        AgentHubRailNodeKind::Merge => CoreRailNodeKind::Merge,
        AgentHubRailNodeKind::Root => CoreRailNodeKind::Root,
        AgentHubRailNodeKind::Tip => CoreRailNodeKind::Tip,
    };
    let tracks = rail
        .tracks
        .into_iter()
        .map(|t| CoreRailTrack {
            kind: match t.kind {
                AgentHubRailTrackKind::PassThrough => CoreRailTrackKind::PassThrough,
                AgentHubRailTrackKind::InStraight => CoreRailTrackKind::InStraight,
                AgentHubRailTrackKind::InMerge => CoreRailTrackKind::InMerge,
                AgentHubRailTrackKind::OutStraight => CoreRailTrackKind::OutStraight,
                AgentHubRailTrackKind::OutFork => CoreRailTrackKind::OutFork,
                AgentHubRailTrackKind::OutJoin => CoreRailTrackKind::OutJoin,
            },
            from_lane: i32::try_from(t.from_lane).unwrap_or(0),
            to_lane: i32::try_from(t.to_lane).unwrap_or(0),
            color_idx: i32::try_from(t.color_idx).unwrap_or(0),
        })
        .collect();
    CoreSemanticRailRow {
        lanes: i32::try_from(rail.lanes).unwrap_or(1).clamp(1, 10),
        node: CoreRailNode {
            lane: i32::try_from(rail.node.lane).unwrap_or(0),
            color_idx: i32::try_from(rail.node.color_idx).unwrap_or(0),
            kind: node_kind,
        },
        tracks,
    }
}

fn convert_node(n: AgentHubNode) -> CoreAgentHubNode {
    CoreAgentHubNode {
        node_id: n.node_id,
        parent_ids: n.parent_ids,
        kind: n.kind.as_str().to_owned(),
        status: n.status.as_str().to_owned(),
        title: n.title,
        subtitle: n.subtitle,
        agent_id: n.agent_id,
        session_id: n.session_id,
        run_id: n.run_id,
        host_id: n.host_id,
        host_name: n.host_name,
        host_web_url: n.host_web_url,
        host_ws_url: n.host_ws_url,
        cwd: n.cwd,
        role: n.role,
        updated_at: n.updated_at,
        depth: n.depth,
        telemetry: n.telemetry.map(CoreAgentHubTelemetry::from),
        actions: CoreAgentHubActions::from(n.actions),
        rail: convert_rail_row(n.rail),
    }
}

/// Parses a `GET /api/agent-hub` JSON payload into a typed [`CoreAgentHubSnapshot`].
#[uniffi::export]
#[must_use]
pub fn core_parse_agent_hub_json(raw_json: &str) -> Option<CoreAgentHubSnapshot> {
    let snap: AgentHubSnapshot = serde_json::from_str(raw_json).ok()?;
    Some(CoreAgentHubSnapshot {
        generated_at_ms: snap.generated_at_ms,
        palette: snap.palette,
        counts: CoreAgentHubCounts::from(snap.counts),
        nodes: snap.nodes.into_iter().map(convert_node).collect(),
        host_count: snap.host_count.max(1),
        reachable_hosts: snap.reachable_hosts.max(1),
    })
}

/// Fetches the Visual Session Tree & Live DAG Agent Hub snapshot from `GET /api/agent-hub`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_agent_hub(
    ws_url: String,
    token: Option<String>,
    filter: Option<String>,
    cwd: Option<String>,
    scope: Option<String>,
) -> Option<CoreAgentHubSnapshot> {
    let mut query = Vec::new();
    if let Some(f) = filter.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query.push(format!("filter={}", percent_encode(f)));
    }
    if let Some(c) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query.push(format!("cwd={}", percent_encode(c)));
    }
    if let Some(sc) = scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query.push(format!("scope={}", percent_encode(sc)));
    }
    let qs = query.join("&");
    let raw = get_json_with_cap(
        &ws_url,
        token.as_deref(),
        "/api/agent-hub",
        &qs,
        DEFAULT_READ_TIMEOUT_MS,
        MAX_JSON_RESPONSE_BYTES,
    )?;
    core_parse_agent_hub_json(&raw)
}

/// Forks/branches an existing session via `POST /api/agent-hub/fork`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fork_agent_hub_session(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    agent_id: Option<String>,
    cwd: Option<String>,
    title: Option<String>,
    host_id: Option<String>,
) -> Option<CoreAgentHubForkResult> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return None;
    }
    let body = json!({
        "session_id": sid,
        "agent_id": agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "cwd": cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "title": title.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "host_id": host_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    })
    .to_string();
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint: "/api/agent-hub/fork",
        query_string: "",
        body: Some(&body),
        read_timeout_ms: ACTION_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    Some(CoreAgentHubForkResult {
        session_id: val.get("session_id")?.as_str()?.to_owned(),
        parent_session_id: val.get("parent_session_id")?.as_str()?.to_owned(),
        agent_id: val.get("agent_id")?.as_str()?.to_owned(),
        cwd: val.get("cwd")?.as_str()?.to_owned(),
        title: val
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

/// Sends a mid-flight follow-up steer prompt via `POST /api/agent-hub/steer`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_steer_agent_hub_session(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    agent_id: Option<String>,
    cwd: Option<String>,
    text: String,
    host_id: Option<String>,
) -> Option<String> {
    let sid = session_id.trim();
    let trimmed = text.trim();
    if sid.is_empty() || trimmed.is_empty() {
        return None;
    }
    let body = json!({
        "session_id": sid,
        "agent_id": agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "cwd": cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "text": trimmed,
        "host_id": host_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    })
    .to_string();
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint: "/api/agent-hub/steer",
        query_string: "",
        body: Some(&body),
        read_timeout_ms: ACTION_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    val.get("mode")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

/// Cancels a live session turn and/or durable run via `POST /api/agent-hub/cancel`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_cancel_agent_hub_target(
    ws_url: String,
    token: Option<String>,
    session_id: Option<String>,
    run_id: Option<String>,
    agent_id: Option<String>,
    host_id: Option<String>,
) -> bool {
    let sid = session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let rid = run_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if sid.is_none() && rid.is_none() {
        return false;
    }
    let body = json!({
        "session_id": sid,
        "run_id": rid,
        "agent_id": agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "host_id": host_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    })
    .to_string();
    request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint: "/api/agent-hub/cancel",
        query_string: "",
        body: Some(&body),
        read_timeout_ms: ACTION_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .is_ok()
}

fn dispatch_agent_hub_run_action(
    ws_url: &str,
    token: Option<&str>,
    run_id: &str,
    action: &str,
    host_id: Option<&str>,
) -> bool {
    let Some(rid) = encode_path_segment(run_id.trim()) else {
        return false;
    };
    let clean_host = host_id.map(str::trim).filter(|s| !s.is_empty());
    let (endpoint, body_str) = if let Some(hid) = clean_host {
        (
            "/api/agent-hub/run-action".to_owned(),
            Some(json!({ "host_id": hid, "run_id": run_id.trim(), "action": action }).to_string()),
        )
    } else {
        (format!("/api/runs/{rid}/{action}"), None)
    };
    request_bytes(&HttpRequestSpec {
        ws_url,
        token,
        method: Method::POST,
        endpoint: &endpoint,
        query_string: "",
        body: body_str.as_deref(),
        read_timeout_ms: ACTION_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .is_ok()
}

/// Wakes a waiting DAG parent run early (locally or forwarded to `host_id`).
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_wake_agent_hub_dag(
    ws_url: String,
    token: Option<String>,
    run_id: String,
    host_id: Option<String>,
) -> bool {
    dispatch_agent_hub_run_action(
        &ws_url,
        token.as_deref(),
        &run_id,
        "wake-dag",
        host_id.as_deref(),
    )
}

/// Rewinds checkpoint and retries an interrupted/failed run (locally or forwarded to `host_id`).
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_rewind_retry_agent_hub_run(
    ws_url: String,
    token: Option<String>,
    run_id: String,
    host_id: Option<String>,
) -> bool {
    dispatch_agent_hub_run_action(
        &ws_url,
        token.as_deref(),
        &run_id,
        "rewind-retry",
        host_id.as_deref(),
    )
}
