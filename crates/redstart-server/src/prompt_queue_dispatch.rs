use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OwnedMutexGuard, oneshot, watch};
use tokio::time::Instant;
use tracing::{info, warn};

use crate::agent::{AgentHandle, PromptSendError, SteerTransitionGuard};
use crate::agent_load_tracker::LoadingSessionGuard;
use crate::agent_rpc_waiter::{
    CANCEL_SWEEP_RETRY_WINDOW, build_host_initialize_request, extract_error_detail,
    is_retryable_busy_error, is_session_not_found_error,
};
use crate::db::{QueuedPromptRecord, ServerDb};

const CANCEL_SETTLE_TIMEOUT: Duration = Duration::from_secs(6);

/// Outcome of awaiting an internal host-dispatched `session/prompt` reply.
pub(crate) enum PromptOutcome {
    Done(Option<String>),
    Busy,
    SessionNotFound,
    ChildRestarted,
    Preempted,
    Failed(String),
}

pub(crate) enum InitOutcome {
    Ready,
    Preempted,
    Failed,
}

pub(crate) enum LoadSessionOutcome {
    Ready,
    Preempted,
    ChildRestarted,
}

pub(crate) async fn ensure_agent_init_for_queue(
    agent: &AgentHandle,
    gen_rx: &mut watch::Receiver<u64>,
    preempt_rx: &mut watch::Receiver<u64>,
    seq: u64,
    start_gen: u64,
    my_preempt_gen: u64,
) -> InitOutcome {
    if *preempt_rx.borrow() != my_preempt_gen {
        return InitOutcome::Preempted;
    }
    if *gen_rx.borrow() != start_gen {
        return InitOutcome::Failed;
    }
    let init_id = format!("qinit-{seq}");
    let init_req = build_host_initialize_request(&init_id);
    let coalesced = tokio::select! {
        biased;
        _ = preempt_rx.changed() => return InitOutcome::Preempted,
        _ = gen_rx.changed() => return InitOutcome::Failed,
        res = agent.try_handle_initialize_coalesced(&init_req) => res,
    };
    if coalesced.is_some() {
        return if *preempt_rx.borrow() != my_preempt_gen {
            InitOutcome::Preempted
        } else if *gen_rx.borrow() == start_gen {
            InitOutcome::Ready
        } else {
            InitOutcome::Failed
        };
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        agent.cancel_pending_init(&init_id);
        return InitOutcome::Preempted;
    }
    if *gen_rx.borrow() != start_gen {
        agent.cancel_pending_init(&init_id);
        return InitOutcome::Failed;
    }
    let rpc_rx = agent.register_internal_rpc(&init_id);
    if agent.send_line(init_req).await.is_err() {
        agent.remove_internal_rpc(&init_id);
        agent.cancel_pending_init(&init_id);
        return InitOutcome::Failed;
    }
    tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(15), rpc_rx) => match res {
            Ok(Ok(v)) if v.get("error").is_none_or(Value::is_null) && *gen_rx.borrow() == start_gen => {
                if *preempt_rx.borrow() == my_preempt_gen {
                    InitOutcome::Ready
                } else {
                    InitOutcome::Preempted
                }
            }
            Err(_) => {
                agent.remove_internal_rpc(&init_id);
                agent.cancel_pending_init(&init_id);
                InitOutcome::Failed
            }
            _ => {
                agent.cancel_pending_init(&init_id);
                InitOutcome::Failed
            }
        },
        _ = preempt_rx.changed() => {
            agent.remove_internal_rpc(&init_id);
            InitOutcome::Preempted
        }
        _ = gen_rx.changed() => {
            agent.remove_internal_rpc(&init_id);
            InitOutcome::Failed
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn load_session_for_queued_prompt(
    db: &ServerDb,
    agent: &AgentHandle,
    gen_rx: &mut watch::Receiver<u64>,
    preempt_rx: &mut watch::Receiver<u64>,
    item: &QueuedPromptRecord,
    seq: u64,
    start_gen: u64,
    my_preempt_gen: u64,
) -> LoadSessionOutcome {
    if *preempt_rx.borrow() != my_preempt_gen {
        return LoadSessionOutcome::Preempted;
    }
    if *gen_rx.borrow() != start_gen {
        return LoadSessionOutcome::ChildRestarted;
    }
    let mut cwd = item.cwd.trim().to_owned();
    if cwd.is_empty()
        && let Ok(meta) = db.list_meta().await
        && let Some(found) = meta
            .into_iter()
            .find(|m| m.session_id == item.session_id)
            .and_then(|m| m.cwd)
            .filter(|c| !c.trim().is_empty())
    {
        cwd = found;
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        return LoadSessionOutcome::Preempted;
    }
    if *gen_rx.borrow() != start_gen {
        return LoadSessionOutcome::ChildRestarted;
    }
    if cwd.is_empty() {
        cwd = agent.default_cwd().unwrap_or_else(|| ".".to_owned());
    }
    let load_id = format!("qload-{seq}");
    let mut load_guard = LoadingSessionGuard::new(agent, &item.session_id, &load_id);
    let load_req = json!({
        "jsonrpc": "2.0",
        "id": load_id,
        "method": "session/load",
        "params": { "sessionId": item.session_id, "cwd": cwd, "mcpServers": [] }
    })
    .to_string();
    let rpc_rx = agent.register_internal_rpc(&load_id);
    if let Err(err) = agent
        .send_prompt_if_preempt_gen(load_req, &item.session_id, my_preempt_gen)
        .await
    {
        agent.remove_internal_rpc(&load_id);
        return match err {
            PromptSendError::Preempted => LoadSessionOutcome::Preempted,
            PromptSendError::Transport(_) => LoadSessionOutcome::ChildRestarted,
        };
    }
    load_guard.disarm();
    tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(20), rpc_rx) => {
            if res.is_err() {
                agent.remove_internal_rpc(&load_id);
            }
            if *preempt_rx.borrow() != my_preempt_gen {
                LoadSessionOutcome::Preempted
            } else if *gen_rx.borrow() != start_gen {
                LoadSessionOutcome::ChildRestarted
            } else {
                LoadSessionOutcome::Ready
            }
        }
        _ = preempt_rx.changed() => {
            agent.remove_internal_rpc(&load_id);
            LoadSessionOutcome::Preempted
        }
        _ = gen_rx.changed() => {
            agent.remove_internal_rpc(&load_id);
            LoadSessionOutcome::ChildRestarted
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn await_queue_rpc_reply(
    agent: &AgentHandle,
    rpc_rx: oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    preempt_rx: &mut watch::Receiver<u64>,
    session_id: &str,
    req_id: &str,
    start_gen: u64,
    my_preempt_gen: u64,
    dispatch_started: Instant,
    timeout: Duration,
) -> PromptOutcome {
    if *gen_rx.borrow() != start_gen {
        agent.remove_internal_rpc(req_id);
        return PromptOutcome::ChildRestarted;
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        agent.remove_internal_rpc(req_id);
        return PromptOutcome::Preempted;
    }
    tokio::select! {
        res = tokio::time::timeout(timeout, rpc_rx) => match res {
            Ok(Ok(val)) => {
                if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                    let detail = extract_error_detail(err);
                    if is_session_not_found_error(&detail) {
                        return PromptOutcome::SessionNotFound;
                    }
                    if is_retryable_busy_error(&detail, dispatch_started.elapsed()) {
                        return PromptOutcome::Busy;
                    }
                    return PromptOutcome::Failed(detail);
                }
                let stop_reason = val
                    .get("result")
                    .and_then(|r| r.get("stopReason"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                PromptOutcome::Done(stop_reason)
            }
            Ok(Err(_)) => {
                if *gen_rx.borrow() == start_gen {
                    agent.unregister_pending_prompt(session_id, &Value::String(req_id.to_owned()));
                    PromptOutcome::Failed("internal RPC waiter closed unexpectedly".to_owned())
                } else {
                    PromptOutcome::ChildRestarted
                }
            }
            Err(_) => {
                agent.remove_internal_rpc(req_id);
                agent.unregister_pending_prompt(session_id, &Value::String(req_id.to_owned()));
                PromptOutcome::Failed("timed out waiting for queued prompt".to_owned())
            }
        },
        changed = gen_rx.changed() => {
            agent.remove_internal_rpc(req_id);
            if changed.is_err() || *gen_rx.borrow() != start_gen {
                PromptOutcome::ChildRestarted
            } else {
                PromptOutcome::Failed("agent generation watch closed".to_owned())
            }
        }
        _ = preempt_rx.changed() => {
            agent.remove_internal_rpc(req_id);
            PromptOutcome::Preempted
        }
    }
}

/// Early-exit reason from queue dispatch preparation or retry backoff.
#[derive(Clone, Copy)]
pub(crate) enum QueueEarlyExit {
    /// Prompt was preempted before the agent accepted it; requeue if `!cancel_first`.
    Preempted { requeue: bool },
    /// Transient failure (init failed or agent restarted); requeue counting toward failure limit.
    RequeueFailure,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare_queue_dispatch(
    agent: &AgentHandle,
    item: &QueuedPromptRecord,
    cancel_first: bool,
    seq: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    preempt_rx: &mut watch::Receiver<u64>,
    my_preempt_gen: u64,
) -> Option<QueueEarlyExit> {
    if *preempt_rx.borrow() != my_preempt_gen {
        return Some(QueueEarlyExit::Preempted {
            requeue: !cancel_first,
        });
    }
    if cancel_first {
        let _ = agent
            .wait_for_prompts_idle(
                &item.session_id,
                gen_rx,
                start_gen,
                preempt_rx,
                my_preempt_gen,
                CANCEL_SETTLE_TIMEOUT,
            )
            .await;
        if *preempt_rx.borrow() != my_preempt_gen {
            return Some(QueueEarlyExit::Preempted { requeue: false });
        }
    }
    match ensure_agent_init_for_queue(agent, gen_rx, preempt_rx, seq, start_gen, my_preempt_gen)
        .await
    {
        InitOutcome::Ready => {}
        InitOutcome::Preempted => {
            return Some(QueueEarlyExit::Preempted {
                requeue: !cancel_first,
            });
        }
        InitOutcome::Failed => {
            warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt init failed; re-queueing");
            return Some(QueueEarlyExit::RequeueFailure);
        }
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        return Some(QueueEarlyExit::Preempted {
            requeue: !cancel_first,
        });
    }
    None
}

pub(crate) async fn wait_queue_retry_delay(
    delay_ms: u64,
    cancel_first: bool,
    preempt_rx: &mut watch::Receiver<u64>,
    my_preempt_gen: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    queue_id: &str,
) -> Option<QueueEarlyExit> {
    if delay_ms > 0 {
        let preempted = tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
            _ = preempt_rx.changed() => *preempt_rx.borrow() != my_preempt_gen,
            _ = gen_rx.changed() => false,
        };
        if preempted {
            return Some(QueueEarlyExit::Preempted {
                requeue: !cancel_first,
            });
        }
    }
    if *gen_rx.borrow() != start_gen {
        warn!(
            queue_id,
            "Agent restarted before queued prompt dispatch; re-queueing"
        );
        return Some(QueueEarlyExit::RequeueFailure);
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        return Some(QueueEarlyExit::Preempted {
            requeue: !cancel_first,
        });
    }
    None
}

pub(crate) enum DispatchOutcome {
    Done,
    Preempted,
    Requeue { count_failure: bool },
}

pub(crate) enum AttemptResult {
    Done,
    Preempted,
    PreemptedBeforeSend,
    RetryBusy,
    CancelSwept,
    SessionNotFound,
    Requeue,
}

pub(crate) fn early_to_outcome(early: QueueEarlyExit) -> DispatchOutcome {
    match early {
        QueueEarlyExit::Preempted { requeue: true } => DispatchOutcome::Requeue {
            count_failure: false,
        },
        QueueEarlyExit::Preempted { requeue: false } => DispatchOutcome::Preempted,
        QueueEarlyExit::RequeueFailure => DispatchOutcome::Requeue {
            count_failure: true,
        },
    }
}

pub(crate) async fn acquire_lock_unless_preempted(
    lock: &Arc<tokio::sync::Mutex<()>>,
    preempt_rx: &mut watch::Receiver<u64>,
    my_preempt_gen: u64,
) -> Option<OwnedMutexGuard<()>> {
    loop {
        if *preempt_rx.borrow() != my_preempt_gen {
            return None;
        }
        tokio::select! {
            biased;
            _ = preempt_rx.changed() => {
                if *preempt_rx.borrow() != my_preempt_gen {
                    return None;
                }
            }
            guard = Arc::clone(lock).lock_owned() => return Some(guard),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_single_attempt(
    agent: &AgentHandle,
    gen_rx: &mut watch::Receiver<u64>,
    preempt_rx: &mut watch::Receiver<u64>,
    item: &mut QueuedPromptRecord,
    blocks: &[Value],
    req_id: &str,
    attempt: usize,
    start_gen: u64,
    my_preempt_gen: u64,
    notified_clients: &mut bool,
    transition_guard: Option<&SteerTransitionGuard>,
    on_dispatched: impl FnOnce(&QueuedPromptRecord),
    on_failed: impl FnOnce(&QueuedPromptRecord, &str),
) -> AttemptResult {
    let prompt_req = json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "session/prompt",
        "params": { "sessionId": item.session_id, "prompt": blocks }
    })
    .to_string();
    info!(queue_id = %item.id, session_id = %item.session_id, attempt, "Dispatching host-queued prompt");
    let rpc_rx = agent.register_internal_rpc(req_id);
    let dispatch_started = Instant::now();
    if let Err(err) = agent
        .send_prompt_if_preempt_gen(prompt_req, &item.session_id, my_preempt_gen)
        .await
    {
        agent.remove_internal_rpc(req_id);
        return match err {
            PromptSendError::Preempted => AttemptResult::PreemptedBeforeSend,
            PromptSendError::Transport(err) => {
                warn!(queue_id = %item.id, error = %err, "Failed sending queued prompt; re-queueing");
                AttemptResult::Requeue
            }
        };
    }
    item.dispatched_once = true;
    if !*notified_clients {
        on_dispatched(item);
        *notified_clients = true;
    }
    match await_queue_rpc_reply(
        agent,
        rpc_rx,
        gen_rx,
        preempt_rx,
        &item.session_id,
        req_id,
        start_gen,
        my_preempt_gen,
        dispatch_started,
        Duration::from_secs(600),
    )
    .await
    {
        PromptOutcome::Done(stop_reason) => {
            let swept_by_prior_cancel = stop_reason.as_deref().is_some_and(|r| {
                r.eq_ignore_ascii_case("cancelled") || r.eq_ignore_ascii_case("canceled")
            }) && dispatch_started.elapsed()
                < CANCEL_SWEEP_RETRY_WINDOW
                && *preempt_rx.borrow() == my_preempt_gen;
            if swept_by_prior_cancel {
                warn!(queue_id = %item.id, req_id, "Queued/steered prompt was immediately cancelled by prior turn's cancel; retrying");
                AttemptResult::CancelSwept
            } else {
                AttemptResult::Done
            }
        }
        PromptOutcome::Busy => AttemptResult::RetryBusy,
        PromptOutcome::SessionNotFound => AttemptResult::SessionNotFound,
        PromptOutcome::ChildRestarted => AttemptResult::Requeue,
        PromptOutcome::Preempted => AttemptResult::Preempted,
        PromptOutcome::Failed(msg) => {
            if let Some(guard) = transition_guard.as_ref() {
                guard.set_suppressed_finish("error", true);
            }
            warn!(queue_id = %item.id, error = %msg, "Queued prompt failed");
            on_failed(item, &msg);
            AttemptResult::Done
        }
    }
}
