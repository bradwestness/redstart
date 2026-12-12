use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OnceCell, watch};
use tracing::{debug, warn};

use crate::agent::{AgentHandle, PromptSendError, SteerTransitionGuard};
pub(crate) use crate::agent_load_tracker::ClientLoadTracker;
use crate::agent_load_tracker::{
    LoadingSessionGuard, MAX_RPC_SESSION_ID_BYTES,
    build_rpc_error_response as build_error_response, is_valid_rpc_id,
};
pub use crate::agent_load_tracker::{
    is_internal_host_rpc_frame, reject_reserved_client_rpc_id, validate_client_rpc_metadata,
};
use crate::agent_prompt_wait::{
    LIVENESS_POLL_INTERVAL, PROMPT_IDLE_TIMEOUT, PROMPT_MAX_DURATION, WaitReplyOutcome,
    await_prompt_reply_with_liveness, evaluate_session_load_reply,
};
use crate::agent_rpc_waiter::{
    CANCEL_SWEEP_RETRY_WINDOW, PreemptRx, extract_error_detail, is_retryable_busy_error,
};
pub use crate::agent_rpc_waiter::{is_session_not_found_error, is_transient_busy_error};
use crate::agent_stream_state::build_cancelled_steer_reply as build_cancelled_response;
use crate::db::ServerDb;

const BUSY_RETRY_DELAYS_MS: [u64; 8] = [250, 400, 650, 1000, 1300, 1600, 2000, 2500];
const RELOAD_REPLY_TIMEOUT: Duration = Duration::from_secs(20);
static PROMPT_BATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

#[must_use]
pub(crate) fn build_prompt_busy_error(req_id: &Value) -> String {
    build_error_response(
        req_id,
        -32000,
        "Too many concurrent prompt requests in progress",
    )
    .unwrap_or_default()
}

/// Returns `true` if `id` is a retry attempt (`attempt > 0`) of a host-managed client or queued
/// prompt so the SQLite indexer never persists duplicate user bubbles on busy retries.
#[must_use]
pub fn is_internal_prompt_retry_id(id: Option<&Value>) -> bool {
    id.and_then(Value::as_str).is_some_and(|s| {
        (s.starts_with("rs-prompt-") || s.starts_with("qprompt-")) && !s.ends_with("-0")
    })
}

/// Parses an inbound client `session/prompt` JSON-RPC request for host-managed retry/recovery.
#[must_use]
pub fn parse_client_prompt_request(line: &str) -> Option<(Value, String, Value)> {
    if !line.contains("\"session/prompt\"") {
        return None;
    }
    let val: Value = serde_json::from_str(line).ok()?;
    if val.get("method").and_then(Value::as_str) != Some("session/prompt") {
        return None;
    }
    let req_id = val
        .get("id")
        .filter(|v| !v.is_null() && is_valid_rpc_id(v))?
        .clone();
    let sid = val
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= MAX_RPC_SESSION_ID_BYTES)?
        .to_owned();
    Some((req_id, sid, val))
}

/// Context captured synchronously at WebSocket ingress before spawning host-managed prompt
/// delivery so preemption subscriptions and `ActiveTurnTracker` guards precede any later frame.
pub(crate) struct ClientPromptRecoveryCtx {
    pub agent: AgentHandle,
    pub db_cell: Arc<OnceCell<ServerDb>>,
    pub req_id: Value,
    pub session_id: String,
    pub orig_req: Value,
    pub disconnect_rx: watch::Receiver<bool>,
    pub gen_rx: watch::Receiver<u64>,
    pub start_gen: u64,
    pub preempt: (u64, PreemptRx),
    pub turn_guard: SteerTransitionGuard,
}

enum ClientDispatchErr {
    Preempted,
    Message(String),
    Silent,
}

fn aborted_retry_response(
    disconnect_rx: &watch::Receiver<bool>,
    req_id: &Value,
    preempt_rx: &PreemptRx,
    my_preempt_gen: u64,
    turn_guard: &SteerTransitionGuard,
) -> Option<String> {
    if preempt_rx.borrow().generation == my_preempt_gen {
        format_if_connected(disconnect_rx, || {
            build_error_response(req_id, -32000, "Agent connection interrupted")
        })
    } else {
        turn_guard.set_suppressed_finish("cancelled", false);
        format_if_connected(disconnect_rx, || build_cancelled_response(req_id))
    }
}

enum RetryDecision {
    Continue,
    Abort,
    Final,
}

#[derive(Default)]
struct ClientRetryState {
    reloaded_missing: bool,
    busy_attempt: usize,
    cancel_sweep_retries: u8,
}

#[allow(clippy::too_many_arguments)]
async fn decide_client_retry(
    agent: &AgentHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
    session_id: &str,
    batch: u64,
    resp: &Value,
    dispatch_started: tokio::time::Instant,
    state: &mut ClientRetryState,
    preempt_rx: &mut PreemptRx,
    my_preempt_gen: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
) -> RetryDecision {
    if let Some(err) = resp.get("error").filter(|e| !e.is_null()) {
        let detail = extract_error_detail(err);
        if !state.reloaded_missing && is_session_not_found_error(&detail) {
            state.reloaded_missing = true;
            return reload_missing_session(
                agent,
                db_cell,
                session_id,
                batch,
                preempt_rx,
                my_preempt_gen,
                gen_rx,
                start_gen,
            )
            .await;
        }
        if is_retryable_busy_error(&detail, dispatch_started.elapsed())
            && state.busy_attempt < BUSY_RETRY_DELAYS_MS.len()
        {
            let delay_ms = BUSY_RETRY_DELAYS_MS[state.busy_attempt];
            state.busy_attempt += 1;
            debug!(session_id = %session_id, busy_attempt = state.busy_attempt, delay_ms, "Backing off transient busy error");
            return if sleep_unless_preempted(
                delay_ms,
                preempt_rx,
                my_preempt_gen,
                gen_rx,
                start_gen,
            )
            .await
            {
                RetryDecision::Continue
            } else {
                RetryDecision::Abort
            };
        }
        return RetryDecision::Final;
    }
    if is_cancel_swept_response(resp, dispatch_started)
        && preempt_rx.borrow().generation == my_preempt_gen
        && state.cancel_sweep_retries < 2
    {
        state.cancel_sweep_retries += 1;
        debug!(session_id = %session_id, cancel_sweep_retries = state.cancel_sweep_retries, "Retrying cancel-swept prompt");
        return if sleep_unless_preempted(300, preempt_rx, my_preempt_gen, gen_rx, start_gen).await {
            RetryDecision::Continue
        } else {
            RetryDecision::Abort
        };
    }
    RetryDecision::Final
}

/// Executes a client's `session/prompt` request on the host with automatic `"session not found"`
/// silent reload recovery, lossless oneshot waiting, and transient busy-turn backoff.
///
/// Crucially, transient WebSocket disconnects do NOT abort in-flight retry delivery to the
/// persistent agent; only explicit session preemption (`session/cancel` / steer) or agent restart
/// cancels pending retries.
pub(crate) async fn execute_client_prompt_with_recovery(
    ctx: ClientPromptRecoveryCtx,
) -> Option<String> {
    let ClientPromptRecoveryCtx {
        agent,
        db_cell,
        req_id,
        session_id,
        orig_req,
        disconnect_rx,
        mut gen_rx,
        start_gen,
        preempt: (my_preempt_gen, mut preempt_rx),
        turn_guard,
    } = ctx;
    let batch = PROMPT_BATCH_COUNTER.fetch_add(1, Ordering::Relaxed);

    let mut retry_state = ClientRetryState::default();
    let mut dispatch_idx = 0usize;

    loop {
        if preempt_rx.borrow().generation != my_preempt_gen {
            return format_if_connected(&disconnect_rx, || build_cancelled_response(&req_id));
        }
        if *gen_rx.borrow() != start_gen {
            return format_if_connected(&disconnect_rx, || {
                build_error_response(&req_id, -32000, "Agent connection interrupted")
            });
        }
        let internal_id = format!("rs-prompt-{batch}-{dispatch_idx}");
        dispatch_idx += 1;
        let dispatch_started = tokio::time::Instant::now();
        let mut resp = match dispatch_client_prompt_once(
            &agent,
            &session_id,
            &orig_req,
            &internal_id,
            &mut gen_rx,
            start_gen,
            my_preempt_gen,
            &turn_guard,
        )
        .await
        {
            Ok(resp) => resp,
            Err(ClientDispatchErr::Preempted) => {
                return format_if_connected(&disconnect_rx, || build_cancelled_response(&req_id));
            }
            Err(ClientDispatchErr::Message(msg)) => {
                return format_if_connected(&disconnect_rx, || {
                    build_error_response(&req_id, -32000, &msg)
                });
            }
            Err(ClientDispatchErr::Silent) => return None,
        };

        match decide_client_retry(
            &agent,
            &db_cell,
            &session_id,
            batch,
            &resp,
            dispatch_started,
            &mut retry_state,
            &mut preempt_rx,
            my_preempt_gen,
            &mut gen_rx,
            start_gen,
        )
        .await
        {
            RetryDecision::Continue => continue,
            RetryDecision::Abort => {
                return aborted_retry_response(
                    &disconnect_rx,
                    &req_id,
                    &preempt_rx,
                    my_preempt_gen,
                    &turn_guard,
                );
            }
            RetryDecision::Final => {}
        }

        return format_if_connected(&disconnect_rx, || {
            if let Some(obj) = resp.as_object_mut() {
                obj.insert("id".to_owned(), req_id);
            }
            serde_json::to_string(&resp).ok()
        });
    }
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_client_prompt_once(
    agent: &AgentHandle,
    session_id: &str,
    orig_req: &Value,
    internal_id: &str,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    my_preempt_gen: u64,
    turn_guard: &SteerTransitionGuard,
) -> Result<Value, ClientDispatchErr> {
    let mut req_val = orig_req.clone();
    if let Some(obj) = req_val.as_object_mut() {
        obj.insert("id".to_owned(), Value::String(internal_id.to_owned()));
    }
    let req_line = serde_json::to_string(&req_val).map_err(|_| ClientDispatchErr::Silent)?;
    let rpc_rx = agent.register_internal_rpc(internal_id);
    if let Err(err) = agent
        .send_prompt_if_preempt_gen(req_line, session_id, my_preempt_gen)
        .await
    {
        agent.remove_internal_rpc(internal_id);
        return match err {
            PromptSendError::Preempted => Err(ClientDispatchErr::Preempted),
            PromptSendError::Transport(e) => Err(ClientDispatchErr::Message(e.to_string())),
        };
    }
    await_internal_reply(
        agent,
        rpc_rx,
        gen_rx,
        session_id,
        internal_id,
        start_gen,
        turn_guard,
    )
    .await
    .ok_or_else(|| ClientDispatchErr::Message("Agent connection interrupted".to_owned()))
}

fn format_if_connected(
    rx: &watch::Receiver<bool>,
    build: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if *rx.borrow() { None } else { build() }
}

fn is_cancel_swept_response(resp: &Value, dispatch_started: tokio::time::Instant) -> bool {
    let stop_reason = resp
        .get("result")
        .and_then(|r| r.get("stopReason"))
        .and_then(Value::as_str);
    stop_reason
        .is_some_and(|r| r.eq_ignore_ascii_case("cancelled") || r.eq_ignore_ascii_case("canceled"))
        && dispatch_started.elapsed() < CANCEL_SWEEP_RETRY_WINDOW
}

async fn sleep_unless_preempted(
    delay_ms: u64,
    preempt_rx: &mut PreemptRx,
    my_preempt_gen: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
) -> bool {
    if preempt_rx.borrow().generation != my_preempt_gen || *gen_rx.borrow() != start_gen {
        return false;
    }
    let preempted = tokio::select! {
        () = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
        _ = preempt_rx.changed() => preempt_rx.borrow().generation != my_preempt_gen,
        _ = gen_rx.changed() => false,
    };
    !preempted && *gen_rx.borrow() == start_gen && preempt_rx.borrow().generation == my_preempt_gen
}

#[allow(clippy::too_many_arguments)]
async fn reload_missing_session(
    agent: &AgentHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
    session_id: &str,
    batch: u64,
    preempt_rx: &mut PreemptRx,
    my_preempt_gen: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
) -> RetryDecision {
    if preempt_rx.borrow().generation != my_preempt_gen || *gen_rx.borrow() != start_gen {
        return RetryDecision::Abort;
    }
    debug!(session_id = %session_id, "Host recovering missing session via silent session/load before retrying prompt");
    let cwd = resolve_session_cwd(agent, db_cell, session_id).await;
    if preempt_rx.borrow().generation != my_preempt_gen || *gen_rx.borrow() != start_gen {
        return RetryDecision::Abort;
    }
    let load_id = format!("rs-prompt-load-{batch}");
    let mut load_guard = LoadingSessionGuard::new(agent, session_id, &load_id);
    let load_req = json!({
        "jsonrpc": "2.0",
        "id": load_id,
        "method": "session/load",
        "params": { "sessionId": session_id, "cwd": cwd, "mcpServers": [] }
    })
    .to_string();
    // Do NOT short-circuit via active_session_load when explicitly recovering SessionNotFound.
    if agent
        .try_handle_live_empty_session_load(&load_req)
        .is_none()
    {
        let rpc_rx = agent.register_internal_rpc(&load_id);
        if agent
            .send_prompt_if_preempt_gen(load_req, session_id, my_preempt_gen)
            .await
            .is_err()
        {
            agent.remove_internal_rpc(&load_id);
            return RetryDecision::Abort;
        }
        load_guard.disarm();
        let load_ok = tokio::select! {
            res = tokio::time::timeout(RELOAD_REPLY_TIMEOUT, rpc_rx) => {
                if res.is_err() {
                    agent.remove_internal_rpc(&load_id);
                    agent.unregister_loading_session(session_id, &Value::String(load_id.clone()));
                }
                evaluate_session_load_reply(res, session_id, &load_id).is_ok()
            }
            _ = preempt_rx.changed() => { agent.remove_internal_rpc(&load_id); false }
            _ = gen_rx.changed() => { agent.remove_internal_rpc(&load_id); false }
        };
        if *gen_rx.borrow() != start_gen || preempt_rx.borrow().generation != my_preempt_gen {
            return RetryDecision::Abort;
        }
        return if load_ok {
            RetryDecision::Continue
        } else {
            RetryDecision::Final
        };
    }
    if *gen_rx.borrow() == start_gen && preempt_rx.borrow().generation == my_preempt_gen {
        RetryDecision::Continue
    } else {
        RetryDecision::Abort
    }
}

async fn resolve_session_cwd(
    agent: &AgentHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
    session_id: &str,
) -> String {
    if let Some(db) = db_cell.get()
        && let Ok(meta_list) = db.list_meta().await
        && let Some(cwd) = meta_list
            .into_iter()
            .find(|m| m.session_id == session_id)
            .and_then(|m| m.cwd)
            .filter(|c| !c.trim().is_empty())
    {
        return cwd;
    }
    agent.default_cwd().unwrap_or_else(|| ".".to_owned())
}

#[allow(clippy::too_many_arguments)]
async fn await_internal_reply(
    agent: &AgentHandle,
    rpc_rx: tokio::sync::oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    session_id: &str,
    internal_id: &str,
    start_gen: u64,
    turn_guard: &SteerTransitionGuard,
) -> Option<Value> {
    match await_prompt_reply_with_liveness(
        rpc_rx,
        gen_rx,
        start_gen,
        None,
        PROMPT_IDLE_TIMEOUT,
        PROMPT_MAX_DURATION,
        LIVENESS_POLL_INTERVAL,
        || agent.is_prompt_still_alive(session_id, PROMPT_IDLE_TIMEOUT),
    )
    .await
    {
        WaitReplyOutcome::Reply(val) => Some(val),
        WaitReplyOutcome::ChannelClosed => {
            agent.unregister_pending_prompt(session_id, &Value::String(internal_id.to_owned()));
            turn_guard.set_suppressed_finish("error", true);
            None
        }
        WaitReplyOutcome::TimedOut => {
            agent.remove_internal_rpc(internal_id);
            agent.unregister_pending_prompt(session_id, &Value::String(internal_id.to_owned()));
            turn_guard.set_suppressed_finish("error", true);
            warn!(
                internal_id,
                session_id, "Timed out waiting for idle host-managed prompt reply"
            );
            None
        }
        WaitReplyOutcome::ChildRestarted | WaitReplyOutcome::Preempted => {
            agent.remove_internal_rpc(internal_id);
            None
        }
    }
}
