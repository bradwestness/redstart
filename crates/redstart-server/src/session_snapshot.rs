use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tracing::warn;

use crate::agent::AgentHandle;
use crate::auth::RequestAuth;
use crate::plan_store::{
    CanonicalPlanStep, is_terminal_plan_status, parse_plan_json, reconcile_plan_steps,
};
use crate::registry::AgentActiveTurn;
use crate::server::RouterState;
use crate::session_catalog::{ensure_agent_initialized, next_catalog_seq};
use crate::session_cwd::fallback_existing_dir;
pub use crate::session_load_coord::SessionSnapshotResponse;
use crate::session_load_coord::{OpenSessionRequest, empty_snapshot_response, validate_session_id};
use crate::session_reconcile::{
    is_terminal_tool_status, persisted_event_to_snapshot_item, reconcile_timeline_items,
};
use crate::session_replay::{AgentLoadOutcome, ReplayAccumulator, collect_session_load_replay};
const OPEN_LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const SNAPSHOT_EVENT_LIMIT: i64 = 2000;
const MAX_CWD_BYTES: usize = 4096;
const MAX_MCP_SERVERS: usize = 64;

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

struct InternalRpcGuard<'a> {
    agent: &'a AgentHandle,
    req_id: String,
}

impl Drop for InternalRpcGuard<'_> {
    fn drop(&mut self) {
        self.agent.remove_internal_rpc(&self.req_id);
    }
}

fn try_short_circuit_load(
    agent: &AgentHandle,
    session_id: &str,
    load_req: &str,
) -> Option<AgentLoadOutcome> {
    if agent.try_handle_active_session_load(load_req).is_some() {
        return Some(AgentLoadOutcome::from_cache(agent, session_id, true, true));
    }
    if let Some(empty_resp) = agent.try_handle_live_empty_session_load(load_req) {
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
        return Some(out);
    }
    None
}

async fn can_skip_native_session_load(
    state: &RouterState,
    agent: &AgentHandle,
    session_id: &str,
) -> bool {
    let gen_before = *agent.child_generation().borrow();
    if !agent.interactive().is_native_session(session_id) {
        return false;
    }
    let Some(db) = state.db().await else {
        return false;
    };
    state.indexer.flush().await;
    let has_visible_timeline = match db.read_session_snapshot(session_id, 20).await {
        Ok((evs, _)) => evs
            .iter()
            .any(|ev| ev.kind != "plan" && persisted_event_to_snapshot_item(ev).is_some()),
        Err(err) => {
            warn!(session_id, error = %err, "Failed checking persisted timeline before native session/load skip");
            false
        }
    };
    has_visible_timeline
        && *agent.child_generation().borrow() == gen_before
        && agent.interactive().is_native_session(session_id)
}

async fn run_agent_session_load(
    state: RouterState,
    agent: AgentHandle,
    session_id: String,
    cwd: String,
    mcp_servers: Vec<Value>,
) -> AgentLoadOutcome {
    let mut acc = ReplayAccumulator::default();
    let seq = next_catalog_seq();
    let req_id = format!("rs-open-load-{seq}");
    let load_req = agent.rewrite_session_cwd(
        json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/load",
            "params": { "sessionId": session_id, "cwd": cwd, "mcpServers": mcp_servers }
        })
        .to_string(),
    );

    if let Some(short) = try_short_circuit_load(&agent, &session_id, &load_req) {
        return short;
    }
    if can_skip_native_session_load(&state, &agent, &session_id).await {
        return AgentLoadOutcome::from_cache(&agent, &session_id, true, true);
    }
    if !ensure_agent_initialized(&agent, "rs-open").await {
        warn!(session_id = %session_id, "Agent initialization failed during session /open");
        return AgentLoadOutcome::from_cache(&agent, &session_id, false, false);
    }
    if let Some(short) = try_short_circuit_load(&agent, &session_id, &load_req) {
        return short;
    }
    if can_skip_native_session_load(&state, &agent, &session_id).await {
        return AgentLoadOutcome::from_cache(&agent, &session_id, true, true);
    }
    if agent.has_active_load(&session_id) {
        return AgentLoadOutcome::from_cache(&agent, &session_id, false, true);
    }
    let mut rx = agent.subscribe();
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow_and_update();
    let mut rpc_rx = agent.register_internal_rpc(&req_id);
    let _rpc_guard = InternalRpcGuard {
        agent: &agent,
        req_id: req_id.clone(),
    };

    match agent
        .send_session_load_if_idle(&session_id, &req_id, load_req)
        .await
    {
        Ok(true) => {}
        Ok(false) => return AgentLoadOutcome::from_cache(&agent, &session_id, true, true),
        Err(err) => {
            warn!(session_id = %session_id, req_id = %req_id, error = %err, "Failed sending session/load during /open");
            return AgentLoadOutcome::from_cache(&agent, &session_id, false, false);
        }
    }

    let (loaded_ok, result_config_opts) = collect_session_load_replay(
        &mut rx,
        &mut rpc_rx,
        &mut gen_rx,
        &mut acc,
        &session_id,
        &req_id,
        start_gen,
        OPEN_LOAD_TIMEOUT,
    )
    .await;
    if !loaded_ok && !agent.has_active_load(&session_id) {
        warn!(
            session_id = %session_id,
            req_id = %req_id,
            "Unregistering stalled/failed session/load entry after replay did not complete"
        );
        agent.unregister_loading_session(&session_id, &Value::String(req_id.clone()));
    }
    let final_opts = if !result_config_opts.is_empty() {
        result_config_opts
    } else if !acc.config_options.is_empty() {
        acc.config_options.clone()
    } else {
        agent.cached_config_options(&session_id).unwrap_or_default()
    };
    let plan = std::mem::take(&mut acc.plan);
    let usage = acc.usage.take();
    AgentLoadOutcome {
        loaded_from_agent: loaded_ok,
        short_circuited: false,
        items: acc.into_items(),
        plan,
        config_options: final_opts,
        usage,
    }
}

fn find_active_turn(
    agent_id: &str,
    agent: &AgentHandle,
    session_id: &str,
) -> Option<AgentActiveTurn> {
    agent
        .active_turns()
        .into_iter()
        .find(|t| t.session_id == session_id)
        .map(|t| AgentActiveTurn {
            agent_id: agent_id.to_owned(),
            session_id: t.session_id,
            label: t.label,
            started_at: t.started_at,
        })
}

async fn build_snapshot_response(
    state: &RouterState,
    agent_id: String,
    agent: &AgentHandle,
    session_id: String,
    outcome: &AgentLoadOutcome,
) -> Result<SessionSnapshotResponse, String> {
    let Some(db) = state.db().await else {
        warn!(session_id = %session_id, agent_id = %agent_id, "Cannot build session snapshot: database unavailable");
        return Err("database unavailable".to_owned());
    };
    let stored_meta = match db.get_session_meta(&session_id).await {
        Ok(meta) => meta,
        Err(err) => {
            warn!(session_id = %session_id, error = %err, "Failed reading session_meta during snapshot build");
            None
        }
    };
    let active_before = find_active_turn(&agent_id, agent, &session_id);
    if !outcome.loaded_from_agent
        && active_before.is_none()
        && agent.session_cwd(&session_id).is_none()
        && crate::session_cwd::meta_owned_by_other_agent(stored_meta.as_ref(), &agent_id)
    {
        return Ok(empty_snapshot_response(session_id, agent_id, agent));
    }

    // Capture `replay_seq` BEFORE flushing the indexer barrier so every event with
    // `seq <= replay_seq` is guaranteed to be committed in SQLite before we read.
    let replay_seq = agent.latest_seq();
    state.indexer.flush().await;

    let (mut all_events, mut persisted_plan_raw) = db
        .read_session_snapshot(&session_id, SNAPSHOT_EVENT_LIMIT)
        .await
        .map_err(|e| {
            warn!(session_id = %session_id, error = %e, "Failed reading persisted session snapshot");
            e.to_string()
        })?;
    let mut active_turn = find_active_turn(&agent_id, agent, &session_id);
    // If an active turn finished during the snapshot read (including a fast turn that started and
    // ended after `active_before`), flush once more and re-read so finalized tool/plan statuses
    // match `active_turn = None` (keeping the earlier safe `replay_seq`). Re-sample `active_turn`
    // after the fresh read so a newly started follow-up turn is never marked cancelled.
    let has_non_terminal = all_events
        .iter()
        .any(|ev| ev.kind == "tool" && !is_terminal_tool_status(ev.status.as_deref()))
        || persisted_plan_raw.as_deref().is_some_and(|raw| {
            parse_plan_json(raw)
                .iter()
                .any(|s| !is_terminal_plan_status(&s.status))
        });
    if active_turn.is_none() && (active_before.is_some() || has_non_terminal) {
        state.indexer.flush().await;
        match db
            .read_session_snapshot(&session_id, SNAPSHOT_EVENT_LIMIT)
            .await
        {
            Ok((fresh_events, fresh_plan)) => {
                all_events = fresh_events;
                persisted_plan_raw = fresh_plan;
                active_turn = find_active_turn(&agent_id, agent, &session_id);
            }
            Err(err) => {
                warn!(session_id = %session_id, error = %err, "Failed re-reading session snapshot after turn settled");
            }
        }
    }

    let persisted_plan = persisted_plan_raw.map_or_default(|raw| parse_plan_json(&raw));
    let persisted_non_plan: Vec<_> = all_events
        .into_iter()
        .filter(|ev| ev.kind != "plan")
        .collect();
    let has_active = active_turn.is_some();

    let items = reconcile_timeline_items(&outcome.items, &persisted_non_plan, has_active);
    let replayed_users = outcome.items.iter().filter(|i| i.kind == "user").count();
    let merged_users = items.iter().filter(|i| i.kind == "user").count();
    let replayed_plan: &[CanonicalPlanStep] = if merged_users > replayed_users {
        &[]
    } else {
        &outcome.plan
    };
    let plan = reconcile_plan_steps(replayed_plan, &persisted_plan, has_active);

    let (pending_elicitations, pending_permissions) =
        agent.interactive().pending_for_session(&session_id);
    let resolved_cwd = agent
        .session_cwd(&session_id)
        .filter(|c| Path::new(c).is_dir())
        .or_else(|| crate::session_cwd::valid_stored_session_cwd(stored_meta.as_ref(), &agent_id));

    Ok(SessionSnapshotResponse {
        session_id,
        agent_id,
        cwd: resolved_cwd,
        loaded_from_agent: outcome.loaded_from_agent,
        short_circuited: outcome.short_circuited,
        replay_seq,
        items,
        plan,
        config_options: outcome.config_options.clone(),
        available_commands: agent.cached_available_commands(),
        usage: outcome.usage.clone(),
        active_turn,
        pending_elicitations,
        pending_permissions,
    })
}

fn parse_open_request(
    session_id: &str,
    body: &Bytes,
) -> Result<OpenSessionRequest, (StatusCode, &'static str)> {
    let req: OpenSessionRequest = if body.iter().all(u8::is_ascii_whitespace) {
        OpenSessionRequest::default()
    } else {
        serde_json::from_slice(body).map_err(|err| {
            warn!(session_id, error = %err, "Rejecting malformed JSON body on /open");
            (StatusCode::BAD_REQUEST, "invalid JSON request body")
        })?
    };
    if req.cwd.as_deref().is_some_and(|c| c.len() > MAX_CWD_BYTES) {
        return Err((
            StatusCode::BAD_REQUEST,
            "cwd exceeds maximum allowed length",
        ));
    }
    if req.mcp_servers.len() > MAX_MCP_SERVERS {
        return Err((
            StatusCode::BAD_REQUEST,
            "mcp_servers exceeds maximum allowed count",
        ));
    }
    Ok(req)
}

async fn resolve_open_cwd(
    db_opt: Option<&crate::db::ServerDb>,
    agent_id: &str,
    agent: &AgentHandle,
    session_id: &str,
    req_cwd: Option<&str>,
) -> String {
    let stored_meta = if let Some(db) = db_opt {
        match db.get_session_meta(session_id).await {
            Ok(meta) => meta,
            Err(err) => {
                warn!(session_id, error = %err, "Failed reading session_meta during /open");
                None
            }
        }
    } else {
        warn!(session_id, agent_id, "Database unavailable during /open");
        None
    };
    let stored_cwd = crate::session_cwd::valid_stored_session_cwd(stored_meta.as_ref(), agent_id);
    let default_cwd = agent.default_cwd();
    let req_cwd = req_cwd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let known_cwd = agent
        .session_cwd(session_id)
        .filter(|c| Path::new(c).is_dir());
    known_cwd
        .or(stored_cwd)
        .or_else(|| req_cwd.clone().filter(|c| Path::new(c).is_dir()))
        .or_else(|| fallback_existing_dir(default_cwd.as_deref()))
        .or(req_cwd)
        .unwrap_or_else(|| ".".to_owned())
}

async fn open_session_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(raw_session_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let session_id = match validate_session_id(&raw_session_id) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };
    let req = match parse_open_request(&session_id, &body) {
        Ok(r) => r,
        Err(err) => return err.into_response(),
    };
    let requested_agent = req
        .agent_id
        .as_deref()
        .or_else(|| query.get("agent").map(String::as_str));
    let Some((agent_id, agent)) = resolve_agent(&state, requested_agent) else {
        return (StatusCode::NOT_FOUND, "Unknown ACP agent").into_response();
    };
    let db_opt = state.db().await;
    let cwd = resolve_open_cwd(db_opt, &agent_id, &agent, &session_id, req.cwd.as_deref()).await;
    let open_guard = agent.begin_session_open(&session_id);
    let load_state = state.clone();
    let load_agent = agent.clone();
    let load_sid = session_id.clone();
    let load_mcp = req.mcp_servers;
    let outcome: Arc<AgentLoadOutcome> = state
        .session_loads
        .run_or_join(&agent_id, &session_id, move || {
            run_agent_session_load(load_state, load_agent, load_sid, cwd, load_mcp)
        })
        .await
        .unwrap_or_else(|| {
            warn!(session_id = %session_id, agent_id = %agent_id, "Session load coordinator returned no outcome; falling back to cache/DB");
            Arc::new(AgentLoadOutcome::from_cache(
                &agent,
                &session_id,
                false,
                false,
            ))
        });
    let load_succeeded = outcome.loaded_from_agent;
    if load_succeeded && let Some(db) = db_opt {
        if let Err(err) = db.record_session_agent(&session_id, &agent_id).await {
            warn!(session_id = %session_id, agent_id = %agent_id, error = %err, "Failed recording session agent during /open");
        }
        db.mark_session_read_and_broadcast(&state.phone_action_tx, &session_id, Some(&agent_id))
            .await;
    }
    agent.finish_session_open(open_guard, load_succeeded, db_opt.cloned());
    match build_snapshot_response(&state, agent_id, &agent, session_id, &outcome).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed building /open snapshot response");
            (StatusCode::INTERNAL_SERVER_ERROR, err).into_response()
        }
    }
}

async fn session_snapshot_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(raw_session_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let session_id = match validate_session_id(&raw_session_id) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };
    let requested_agent = query.get("agent").map(String::as_str);
    let Some((agent_id, agent)) = resolve_agent(&state, requested_agent) else {
        return (StatusCode::NOT_FOUND, "Unknown ACP agent").into_response();
    };
    let outcome = AgentLoadOutcome::from_cache(&agent, &session_id, false, true);
    match build_snapshot_response(&state, agent_id, &agent, session_id, &outcome).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}
