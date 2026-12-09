use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot, watch};

use crate::agent::{AgentHandle, OutboundFrame, PromptSendError, SteerTransitionGuard};
use crate::agent_load_tracker::LoadingSessionGuard;
use crate::agent_rpc_waiter::{build_host_initialize_request, extract_error_detail};

#[path = "scheduler_rpc_guards.rs"]
mod guards;

pub(crate) use guards::{CollectedPrompt, PromptCollectError, StartPromptError};
use guards::{
    PendingInitGuard, PendingPromptGuard, PendingRpcGuard, RpcWaitError, await_rpc_with_gen,
    capture_frame_delta, ensure_same_gen,
};

pub(crate) const RPC_SETUP_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const MAX_SCHEDULER_PREVIEW_CHARS: usize = 2000;
const MAX_DRAIN_FRAMES: usize = 512;

/// Policy governing how `prepare_agent_session` handles `session/load` failures when an
/// `existing_session_id` was supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionLoadPolicy {
    /// Explicit caller-supplied session (e.g. `delegate_prompt`): propagate errors rather than
    /// silently creating a fresh unrelated session.
    RequireExisting,
    /// Scheduled `reuse_session` task: fall back to `session/new` only on a clean JSON-RPC error
    /// response (never on child restart, transport failure, or timeout).
    FallbackToNew,
}

/// A prepared ACP session holding an exclusive dispatch reservation and the child-process
/// generation observed during initialization so no concurrent turn or restart can race it.
pub(crate) struct PreparedAgentSession {
    pub(crate) session_id: String,
    pub(crate) loaded_existing: bool,
    pub(crate) reservation: SteerTransitionGuard,
    gen_rx: watch::Receiver<u64>,
    start_gen: u64,
}

/// An in-flight host-initiated `session/prompt` already committed to the ACP agent's stdin,
/// backed by a lossless oneshot RPC waiter, child-restart detection, and RAII cleanup guards.
pub(crate) struct StartedAgentPrompt {
    rx: broadcast::Receiver<OutboundFrame>,
    rpc_rx: oneshot::Receiver<Value>,
    gen_rx: watch::Receiver<u64>,
    start_gen: u64,
    session_id: String,
    prompt_id: String,
    guard: PendingPromptGuard,
    _reservation: SteerTransitionGuard,
}

fn reserve_idle_session(agent: &AgentHandle, sid: &str) -> Result<SteerTransitionGuard, String> {
    if agent.has_active_load(sid) || agent.interactive().has_open_background_tool(sid) {
        return Err(format!(
            "session `{sid}` is currently busy with an active turn or load"
        ));
    }
    let reservation = agent
        .try_begin_dispatch_reservation(sid)
        .ok_or_else(|| format!("session `{sid}` is currently busy with an active turn"))?;
    if agent.has_active_load(sid) || agent.interactive().has_open_background_tool(sid) {
        drop(reservation);
        return Err(format!(
            "session `{sid}` is currently busy with an active turn or load"
        ));
    }
    Ok(reservation)
}

async fn ensure_initialized(
    agent: &AgentHandle,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    prefix: &str,
) -> Result<(), String> {
    ensure_same_gen(gen_rx, start_gen)?;
    let init_id = format!("{prefix}-init");
    let init_req = build_host_initialize_request(&init_id);
    if agent
        .try_handle_initialize_coalesced(&init_req)
        .await
        .is_some()
    {
        ensure_same_gen(gen_rx, start_gen)?;
        return Ok(());
    }
    let mut init_guard = PendingInitGuard::new(agent, &init_id);
    // Re-check child generation AFTER arming PendingInitGuard: if wait_in_flight woke due to a
    // child restart, we cancel our pending init ID cleanly without writing to the new child.
    ensure_same_gen(gen_rx, start_gen)?;
    let mut rpc_guard = PendingRpcGuard::new(agent, &init_id);
    let rpc_rx = agent.register_internal_rpc(&init_id);
    agent
        .send_line(init_req)
        .await
        .map_err(|err| format!("failed sending initialize: {err}"))?;
    await_rpc_with_gen(rpc_rx, gen_rx, start_gen, RPC_SETUP_TIMEOUT, &init_id)
        .await
        .map_err(|err| format!("failed initialize: {}", err.into_message()))?;
    rpc_guard.disarm();
    init_guard.disarm();
    Ok(())
}

/// Initializes the ACP agent (if needed) and prepares an exclusively reserved session, either by
/// loading `existing_session_id` (rejecting immediately if it is currently busy) or creating a new
/// session via `session/new`.
pub(crate) async fn prepare_agent_session(
    agent: &AgentHandle,
    existing_session_id: Option<&str>,
    cwd: &str,
    prefix: &str,
    load_policy: SessionLoadPolicy,
) -> Result<PreparedAgentSession, String> {
    prepare_agent_session_with_timeout(
        agent,
        existing_session_id,
        cwd,
        prefix,
        load_policy,
        RPC_SETUP_TIMEOUT,
    )
    .await
}

async fn prepare_agent_session_with_timeout(
    agent: &AgentHandle,
    existing_session_id: Option<&str>,
    cwd: &str,
    prefix: &str,
    load_policy: SessionLoadPolicy,
    setup_timeout: Duration,
) -> Result<PreparedAgentSession, String> {
    debug_assert!(
        crate::agent_load_tracker::is_reserved_internal_rpc_id_str(prefix),
        "scheduler_rpc prefix must use a reserved host-internal RPC prefix: {prefix}"
    );
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow();

    // Reject busy explicit sessions before doing any RPC work.
    let mut existing_reservation = match existing_session_id.filter(|s| !s.is_empty()) {
        Some(prev_sid) => Some((prev_sid.to_owned(), reserve_idle_session(agent, prev_sid)?)),
        None => None,
    };

    ensure_initialized(agent, &mut gen_rx, start_gen, prefix).await?;

    if let Some((prev_sid, reservation)) = existing_reservation.take() {
        let load_id = format!("{prefix}-load");
        let load_req = json!({
            "jsonrpc": "2.0",
            "id": load_id,
            "method": "session/load",
            "params": {
                "sessionId": prev_sid,
                "cwd": cwd,
                "mcpServers": []
            }
        })
        .to_string();
        ensure_same_gen(&gen_rx, start_gen)?;
        if agent
            .try_handle_live_empty_session_load(&load_req)
            .is_some()
        {
            return Ok(PreparedAgentSession {
                session_id: prev_sid,
                loaded_existing: true,
                reservation,
                gen_rx,
                start_gen,
            });
        }
        let mut load_guard = LoadingSessionGuard::new(agent, &prev_sid, &load_id);
        let mut rpc_guard = PendingRpcGuard::new(agent, &load_id);
        let rpc_rx = agent.register_internal_rpc(&load_id);
        ensure_same_gen(&gen_rx, start_gen)?;
        agent
            .send_line(load_req)
            .await
            .map_err(|err| format!("failed sending session/load: {err}"))?;
        // Once `session/load` is committed to stdin, disarm `LoadingSessionGuard` so
        // `complete_by_response_id` / child reset / TTL own SessionLoadTracker cleanup while
        // historical replay frames may still be streaming.
        load_guard.disarm();
        match await_rpc_with_gen(rpc_rx, &mut gen_rx, start_gen, setup_timeout, &load_id).await {
            Ok(_) => {
                rpc_guard.disarm();
                return Ok(PreparedAgentSession {
                    session_id: prev_sid,
                    loaded_existing: true,
                    reservation,
                    gen_rx,
                    start_gen,
                });
            }
            Err(RpcWaitError::Rpc(detail)) => {
                rpc_guard.disarm();
                if load_policy == SessionLoadPolicy::RequireExisting {
                    return Err(format!("failed loading session `{prev_sid}`: {detail}"));
                }
                // Release stale reservation before falling back to `session/new`.
                drop(reservation);
                ensure_same_gen(&gen_rx, start_gen)?;
            }
            Err(other) => {
                return Err(format!(
                    "failed loading session `{prev_sid}`: {}",
                    other.into_message()
                ));
            }
        }
    }

    create_new_agent_session(agent, cwd, prefix, gen_rx, start_gen, setup_timeout).await
}

async fn create_new_agent_session(
    agent: &AgentHandle,
    cwd: &str,
    prefix: &str,
    mut gen_rx: watch::Receiver<u64>,
    start_gen: u64,
    setup_timeout: Duration,
) -> Result<PreparedAgentSession, String> {
    ensure_same_gen(&gen_rx, start_gen)?;
    let new_id = format!("{prefix}-new");
    let new_req = json!({
        "jsonrpc": "2.0",
        "id": new_id,
        "method": "session/new",
        "params": {
            "cwd": cwd,
            "mcpServers": []
        }
    })
    .to_string();
    let mut bg_create_guard = agent.begin_bg_session_create(&new_id);
    let mut rpc_guard = PendingRpcGuard::new(agent, &new_id);
    let rpc_rx = agent.register_internal_rpc(&new_id);
    ensure_same_gen(&gen_rx, start_gen)?;
    agent
        .send_line(new_req)
        .await
        .map_err(|err| format!("failed sending session/new: {err}"))?;
    let session_reply = await_rpc_with_gen(rpc_rx, &mut gen_rx, start_gen, setup_timeout, &new_id)
        .await
        .map_err(RpcWaitError::into_message)?;
    rpc_guard.disarm();
    let session_id = session_reply
        .get("sessionId")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| "session/new response missing sessionId".to_owned())?;
    let reservation = reserve_idle_session(agent, &session_id)?;
    bg_create_guard.mark_reserved();
    drop(bg_create_guard);
    Ok(PreparedAgentSession {
        session_id,
        loaded_existing: false,
        reservation,
        gen_rx,
        start_gen,
    })
}

pub(crate) async fn start_agent_prompt(
    agent: &AgentHandle,
    prepared: PreparedAgentSession,
    prompt: &str,
    prefix: &str,
) -> Result<StartedAgentPrompt, String> {
    start_agent_prompt_inner(agent, prepared, prompt, prefix, None)
        .await
        .map_err(|err| match err {
            StartPromptError::Preempted => "session prompt preempted before dispatch".to_owned(),
            StartPromptError::Failed(msg) => msg,
        })
}

/// Like [`start_agent_prompt`], but atomically gates stdin commitment on `expected_preempt_gen`.
pub(crate) async fn start_agent_prompt_if_preempt_gen(
    agent: &AgentHandle,
    prepared: PreparedAgentSession,
    prompt: &str,
    prefix: &str,
    expected_preempt_gen: u64,
) -> Result<StartedAgentPrompt, StartPromptError> {
    start_agent_prompt_inner(agent, prepared, prompt, prefix, Some(expected_preempt_gen)).await
}

async fn start_agent_prompt_inner(
    agent: &AgentHandle,
    prepared: PreparedAgentSession,
    prompt: &str,
    prefix: &str,
    expected_preempt_gen: Option<u64>,
) -> Result<StartedAgentPrompt, StartPromptError> {
    debug_assert!(
        crate::agent_load_tracker::is_reserved_internal_rpc_id_str(prefix),
        "scheduler_rpc prefix must use a reserved host-internal RPC prefix: {prefix}"
    );
    let PreparedAgentSession {
        session_id,
        loaded_existing: _,
        reservation,
        gen_rx,
        start_gen,
    } = prepared;
    ensure_same_gen(&gen_rx, start_gen).map_err(StartPromptError::Failed)?;
    let rx = agent.subscribe();
    let prompt_id = format!("{prefix}-prompt");
    let prompt_req = json!({
        "jsonrpc": "2.0",
        "id": prompt_id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": prompt }]
        }
    })
    .to_string();

    let mut guard = PendingPromptGuard::new(agent, &session_id, &prompt_id);
    let rpc_rx = agent.register_internal_rpc(&prompt_id);
    ensure_same_gen(&gen_rx, start_gen).map_err(StartPromptError::Failed)?;
    match expected_preempt_gen {
        Some(expected_gen) => agent
            .send_prompt_if_preempt_gen(prompt_req, &session_id, expected_gen)
            .await
            .map_err(|err| match err {
                PromptSendError::Preempted => StartPromptError::Preempted,
                PromptSendError::Transport(e) => {
                    StartPromptError::Failed(format!("failed sending session/prompt: {e}"))
                }
            })?,
        None => agent
            .send_line(prompt_req)
            .await
            .map_err(|e| StartPromptError::Failed(format!("failed sending session/prompt: {e}")))?,
    }
    guard.mark_sent();
    Ok(StartedAgentPrompt {
        rx,
        rpc_rx,
        gen_rx,
        start_gen,
        session_id,
        prompt_id,
        guard,
        _reservation: reservation,
    })
}

impl StartedAgentPrompt {
    /// Cancels an already-dispatched prompt synchronously before releasing its dispatch guard.
    pub(crate) async fn cancel(mut self) {
        self.guard.cancel_and_cleanup().await;
    }
    /// Collects streamed text deltas (bounded to `max_capture_chars` with a `…` suffix when
    /// truncated) until the lossless JSON-RPC prompt response arrives, the child restarts, or
    /// `timeout` expires.
    pub(crate) async fn collect(
        self,
        timeout: Duration,
        max_capture_chars: usize,
    ) -> Result<String, String> {
        self.collect_detailed(timeout, max_capture_chars)
            .await
            .map(|c| c.text)
            .map_err(PromptCollectError::into_message)
    }

    /// Like [`Self::collect`], preserving the parsed ACP `stopReason` and distinguishing child
    /// restarts from JSON-RPC application errors.
    pub(crate) async fn collect_detailed(
        mut self,
        timeout: Duration,
        max_capture_chars: usize,
    ) -> Result<CollectedPrompt, PromptCollectError> {
        let mut reply_buf = String::new();
        let mut captured_chars = 0usize;
        let mut truncated = false;
        let deadline = tokio::time::Instant::now() + timeout;

        loop {
            tokio::select! {
                res = &mut self.rpc_rx => {
                    let Ok(val) = res else {
                        self.guard.mark_child_restarted();
                        return Err(PromptCollectError::ChildRestarted);
                    };
                    self.guard.disarm();
                    self.drain_buffered_deltas(
                        &mut reply_buf,
                        max_capture_chars,
                        &mut captured_chars,
                        &mut truncated,
                    );
                    if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                        return Err(PromptCollectError::Rpc(extract_error_detail(err)));
                    }
                    if truncated {
                        reply_buf.push('…');
                    }
                    let stop_reason = redstart_protocol::parse_stop_reason(&val);
                    return Ok(CollectedPrompt {
                        text: reply_buf,
                        stop_reason,
                    });
                }
                frame = self.rx.recv() => {
                    match frame {
                        Ok(f) => capture_frame_delta(
                            &f.line,
                            &self.session_id,
                            &mut reply_buf,
                            max_capture_chars,
                            &mut captured_chars,
                            &mut truncated,
                        ),
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err(PromptCollectError::Other(
                                "agent stream closed before response".to_owned(),
                            ));
                        }
                    }
                }
                changed = self.gen_rx.changed() => {
                    if changed.is_err() || *self.gen_rx.borrow() != self.start_gen {
                        self.guard.mark_child_restarted();
                        return Err(PromptCollectError::ChildRestarted);
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    self.guard.cancel_and_cleanup().await;
                    return Err(PromptCollectError::Other(format!(
                        "timed out waiting for `{}` response",
                        self.prompt_id
                    )));
                }
            }
        }
    }

    fn drain_buffered_deltas(
        &mut self,
        reply_buf: &mut String,
        max_capture_chars: usize,
        captured_chars: &mut usize,
        truncated: &mut bool,
    ) {
        for _ in 0..MAX_DRAIN_FRAMES {
            match self.rx.try_recv() {
                Ok(f) => capture_frame_delta(
                    &f.line,
                    &self.session_id,
                    reply_buf,
                    max_capture_chars,
                    captured_chars,
                    truncated,
                ),
                Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(
                    broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed,
                ) => break,
            }
        }
    }
}

pub(crate) async fn send_and_collect_prompt(
    agent: &AgentHandle,
    prepared: PreparedAgentSession,
    prompt: &str,
    prefix: &str,
    timeout: Duration,
    max_capture_chars: usize,
) -> Result<String, String> {
    start_agent_prompt(agent, prepared, prompt, prefix)
        .await?
        .collect(timeout, max_capture_chars)
        .await
}

#[cfg(test)]
use guards::append_bounded_chars;
#[cfg(test)]
#[path = "scheduler_rpc_tests.rs"]
mod tests;
