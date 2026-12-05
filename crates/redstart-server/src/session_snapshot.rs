use std::collections::HashMap;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use redstart_protocol::{
    parse_session_text_delta, parse_session_thought_delta, parse_tool_call_update,
    parse_user_text_delta,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::agent::AgentHandle;
use crate::agent_dialect::canonicalize_session_cwd;
use crate::plan_store::{
    CanonicalPlanStep, extract_plan_steps, parse_plan_json, reconcile_plan_steps,
};
use crate::registry::AgentActiveTurn;
use crate::server::{RouterState, is_authorized};
use crate::session_catalog::{ensure_agent_initialized, next_catalog_seq};
use crate::session_reconcile::{SnapshotItem, agent_item, reconcile_timeline_items, user_item};
use crate::tool_classify::{ToolUiCard, classify_tool_card, is_checklist_tool_title};

const OPEN_LOAD_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Default)]
struct ReplayAccumulator {
    items: Vec<SnapshotItem>,
    plan: Vec<CanonicalPlanStep>,
    config_options: Vec<Value>,
    usage: Option<Value>,
    next_id: usize,
}

impl ReplayAccumulator {
    fn observe_update(&mut self, target_session_id: &str, val: &Value) {
        if val.get("method").and_then(Value::as_str) != Some("session/update") {
            return;
        }
        let Some(params) = val.get("params") else {
            return;
        };
        if params.get("sessionId").and_then(Value::as_str) != Some(target_session_id) {
            return;
        }
        let Some(update) = params.get("update") else {
            return;
        };
        match update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "user_message_chunk" => {
                if let Some((_, text)) = parse_user_text_delta(val)
                    && !text.is_empty()
                {
                    if let Some(last) = self.items.last_mut().filter(|i| i.kind == "user") {
                        last.body.push_str(&text);
                    } else {
                        self.plan.clear();
                        let id = self.alloc_id("rep-u");
                        self.items.push(user_item(id, text));
                    }
                }
            }
            "agent_thought_chunk" => {
                if let Some((_, thought)) = parse_session_thought_delta(val)
                    && !thought.is_empty()
                {
                    if let Some(last) = self.items.last_mut().filter(|i| i.kind == "agent") {
                        last.thought.push_str(&thought);
                    } else {
                        let id = self.alloc_id("rep-a");
                        self.items.push(agent_item(id, thought, String::new()));
                    }
                }
            }
            "agent_message_chunk" => {
                if let Some(usage) = update.get("_meta").and_then(|m| m.get("usage")) {
                    self.usage = Some(usage.clone());
                }
                if let Some((_, text)) = parse_session_text_delta(val)
                    && !text.is_empty()
                {
                    if let Some(last) = self.items.last_mut().filter(|i| i.kind == "agent") {
                        last.body.push_str(&text);
                    } else {
                        let id = self.alloc_id("rep-a");
                        self.items.push(agent_item(id, String::new(), text));
                    }
                }
            }
            "plan" => {
                let steps = extract_plan_steps(update);
                if !steps.is_empty() {
                    self.plan = steps;
                }
            }
            "config_option_update" => {
                if let Some(opts) = update.get("configOptions").and_then(Value::as_array) {
                    self.config_options.clone_from(opts);
                }
            }
            "usage_update" => self.usage = Some(update.clone()),
            "tool_call" | "tool_call_update" => self.observe_tool_update(val, update),
            _ => {}
        }
    }

    fn observe_tool_update(&mut self, val: &Value, update: &Value) {
        let Some(tc) = parse_tool_call_update(val) else {
            return;
        };
        let raw_obj = update
            .get("rawInput")
            .filter(|v| v.is_object())
            .or_else(|| update.get("rawOutput").filter(|v| v.is_object()));
        let raw_json = raw_obj.and_then(|v| serde_json::to_string(v).ok());
        let ui_card = update
            .get("_meta")
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("toolCard"))
            .and_then(|c| serde_json::from_value::<ToolUiCard>(c.clone()).ok())
            .or_else(|| classify_tool_card(&tc.title, raw_obj, tc.detail.as_deref()));
        if let Some(ref card) = ui_card
            && card.card_type == "checklist"
            && !card.steps.is_empty()
        {
            self.plan.clone_from(&card.steps);
            if card.hide_from_timeline {
                return;
            }
        } else if let Some(raw) = raw_obj {
            let steps = extract_plan_steps(raw);
            if !steps.is_empty() {
                self.plan = steps;
                if is_checklist_tool_title(&tc.title) {
                    return;
                }
            }
        }
        if let Some(existing) = self.items.iter_mut().find(|i| {
            i.kind == "tool" && i.tool_call_id.as_deref() == Some(tc.tool_call_id.as_str())
        }) {
            if !tc.title.is_empty() && tc.title != "Tool call" {
                existing.title = Some(tc.title);
            }
            if tc.kind.is_some() {
                existing.tool_kind = tc.kind;
            }
            if !tc.status.is_empty() {
                existing.status = Some(tc.status);
            }
            if tc.detail.as_deref().is_some_and(|d| !d.is_empty()) {
                existing.detail = tc.detail;
            }
            if raw_json.is_some() {
                existing.raw_json = raw_json;
            }
            if ui_card.is_some() {
                existing.ui_card = ui_card;
            }
        } else {
            self.items.push(SnapshotItem {
                id: format!("t-{}", tc.tool_call_id),
                kind: "tool".to_owned(),
                thought: String::new(),
                body: String::new(),
                tool_call_id: Some(tc.tool_call_id),
                title: Some(tc.title),
                tool_kind: tc.kind,
                status: Some(tc.status),
                detail: tc.detail,
                raw_json,
                ui_card,
            });
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }
}

#[derive(Debug, Default, Deserialize)]
struct OpenSessionRequest {
    agent_id: Option<String>,
    cwd: Option<String>,
    #[serde(default)]
    mcp_servers: Vec<Value>,
}

/// Complete host-owned session snapshot returned by `POST /api/sessions/{id}/open` and
/// `GET /api/sessions/{id}/snapshot`.
#[derive(Debug, Clone, Serialize)]
pub struct SessionSnapshotResponse {
    pub session_id: String,
    pub agent_id: String,
    pub loaded_from_agent: bool,
    pub short_circuited: bool,
    pub replay_seq: u64,
    pub items: Vec<SnapshotItem>,
    pub plan: Vec<CanonicalPlanStep>,
    pub config_options: Vec<Value>,
    pub available_commands: Vec<Value>,
    pub usage: Option<Value>,
    pub active_turn: Option<AgentActiveTurn>,
}

/// Builds the Axum sub-router for host-owned session open & snapshot endpoints.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/sessions/{id}/open", post(open_session_handler))
        .route("/acp/api/sessions/{id}/open", post(open_session_handler))
        .route("/api/sessions/{id}/snapshot", get(session_snapshot_handler))
        .route(
            "/acp/api/sessions/{id}/snapshot",
            get(session_snapshot_handler),
        )
}

fn resolve_agent(state: &RouterState, requested: Option<&str>) -> Option<(String, AgentHandle)> {
    if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let handle = state.app.registry.get_or_spawn(id)?;
        Some((id.to_owned(), handle))
    } else {
        let default_id = state.app.registry.list_agents().default;
        Some((default_id, state.app.registry.default_agent()))
    }
}

struct AgentLoadOutcome {
    loaded_from_agent: bool,
    short_circuited: bool,
    acc: ReplayAccumulator,
    config_options: Vec<Value>,
}

impl AgentLoadOutcome {
    fn from_cache(agent: &AgentHandle, session_id: &str, loaded: bool, short: bool) -> Self {
        Self {
            loaded_from_agent: loaded,
            short_circuited: short,
            acc: ReplayAccumulator::default(),
            config_options: agent.cached_config_options(session_id).unwrap_or_default(),
        }
    }
}

async fn run_agent_session_load(
    agent: &AgentHandle,
    session_id: &str,
    cwd: &str,
    mcp_servers: &[Value],
) -> AgentLoadOutcome {
    let mut acc = ReplayAccumulator::default();
    let seq = next_catalog_seq();
    let req_id = format!("rs-open-load-{seq}");
    let load_req = canonicalize_session_cwd(
        json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/load",
            "params": { "sessionId": session_id, "cwd": cwd, "mcpServers": mcp_servers }
        })
        .to_string(),
    );

    if agent.try_handle_active_session_load(&load_req).is_some() {
        return AgentLoadOutcome::from_cache(agent, session_id, true, true);
    }
    if let Some(empty_resp) = agent.try_handle_live_empty_session_load(&load_req) {
        let mut out = AgentLoadOutcome::from_cache(agent, session_id, true, true);
        if let Some(opts) = serde_json::from_str::<Value>(&empty_resp)
            .ok()
            .and_then(|v| {
                v.get("result")
                    .and_then(|r| r.get("configOptions"))
                    .and_then(Value::as_array)
                    .cloned()
            })
        {
            out.config_options = opts;
        }
        return out;
    }
    if !ensure_agent_initialized(agent, "rs-open").await {
        return AgentLoadOutcome::from_cache(agent, session_id, false, false);
    }

    let mut rx = agent.subscribe();
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow_and_update();
    if agent.send_line(load_req).await.is_err() {
        return AgentLoadOutcome::from_cache(agent, session_id, false, false);
    }

    let (loaded_ok, result_config_opts) = collect_session_load_replay(
        &mut rx,
        &mut gen_rx,
        &mut acc,
        session_id,
        &req_id,
        start_gen,
    )
    .await;

    let final_opts = if !result_config_opts.is_empty() {
        result_config_opts
    } else if !acc.config_options.is_empty() {
        acc.config_options.clone()
    } else {
        agent.cached_config_options(session_id).unwrap_or_default()
    };
    AgentLoadOutcome {
        loaded_from_agent: loaded_ok,
        short_circuited: false,
        acc,
        config_options: final_opts,
    }
}

async fn collect_session_load_replay(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut tokio::sync::watch::Receiver<u64>,
    acc: &mut ReplayAccumulator,
    session_id: &str,
    req_id: &str,
    start_gen: u64,
) -> (bool, Vec<Value>) {
    let deadline = tokio::time::Instant::now() + OPEN_LOAD_TIMEOUT;
    let mut loaded_ok = false;
    let mut result_config_opts: Vec<Value> = Vec::new();
    loop {
        if *gen_rx.borrow() != start_gen {
            break;
        }
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        tokio::select! {
            res = tokio::time::timeout(rem, rx.recv()) => match res {
                Ok(Ok(frame)) => {
                    let Ok(val) = serde_json::from_str::<Value>(&frame.line) else {
                        continue;
                    };
                    if val.get("method").and_then(Value::as_str) == Some("session/update") {
                        acc.observe_update(session_id, &val);
                        continue;
                    }
                    if val.get("method").is_none()
                        && val.get("id").and_then(Value::as_str) == Some(req_id)
                    {
                        if val.get("error").is_none_or(Value::is_null) {
                            loaded_ok = true;
                            if let Some(opts) = val
                                .get("result")
                                .and_then(|r| r.get("configOptions"))
                                .and_then(Value::as_array)
                            {
                                result_config_opts.clone_from(opts);
                            }
                        }
                        break;
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => break,
            },
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    break;
                }
            }
        }
    }
    (loaded_ok, result_config_opts)
}

async fn build_snapshot_response(
    state: &RouterState,
    agent_id: String,
    agent: &AgentHandle,
    session_id: String,
    outcome: AgentLoadOutcome,
) -> Result<SessionSnapshotResponse, String> {
    let Some(db) = state.db().await else {
        return Err("database unavailable".to_owned());
    };
    let all_events = db
        .list_session_events(&session_id, 500)
        .await
        .map_err(|e| e.to_string())?;
    let persisted_plan = db
        .latest_plan_json(&session_id)
        .await
        .ok()
        .flatten()
        .map_or_default(|raw| parse_plan_json(&raw));
    let persisted_non_plan: Vec<_> = all_events
        .into_iter()
        .filter(|ev| ev.kind != "plan")
        .collect();
    let active_turn = state
        .app
        .registry
        .active_turns()
        .into_iter()
        .find(|t| t.session_id == session_id);
    let has_active = active_turn.is_some();

    let items = reconcile_timeline_items(&outcome.acc.items, &persisted_non_plan, has_active);
    let plan = reconcile_plan_steps(&outcome.acc.plan, &persisted_plan, has_active);
    let replay_seq = agent.latest_seq();

    Ok(SessionSnapshotResponse {
        session_id,
        agent_id,
        loaded_from_agent: outcome.loaded_from_agent,
        short_circuited: outcome.short_circuited,
        replay_seq,
        items,
        plan,
        config_options: outcome.config_options,
        available_commands: agent.cached_available_commands(),
        usage: outcome.acc.usage,
        active_turn,
    })
}

async fn open_session_handler(
    State(state): State<RouterState>,
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let req: OpenSessionRequest = if body.is_empty() {
        OpenSessionRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let requested_agent = req
        .agent_id
        .as_deref()
        .or_else(|| query.get("agent").map(String::as_str));
    let Some((agent_id, agent)) = resolve_agent(&state, requested_agent) else {
        return (StatusCode::NOT_FOUND, "Unknown ACP agent").into_response();
    };
    let cwd = req
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| agent.default_cwd())
        .unwrap_or_else(|| ".".to_owned());

    let outcome = run_agent_session_load(&agent, &session_id, &cwd, &req.mcp_servers).await;
    match build_snapshot_response(&state, agent_id, &agent, session_id, outcome).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}

async fn session_snapshot_handler(
    State(state): State<RouterState>,
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let requested_agent = query.get("agent").map(String::as_str);
    let Some((agent_id, agent)) = resolve_agent(&state, requested_agent) else {
        return (StatusCode::NOT_FOUND, "Unknown ACP agent").into_response();
    };
    let outcome = AgentLoadOutcome {
        loaded_from_agent: false,
        short_circuited: true,
        acc: ReplayAccumulator::default(),
        config_options: agent.cached_config_options(&session_id).unwrap_or_default(),
    };
    match build_snapshot_response(&state, agent_id, &agent, session_id, outcome).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}
