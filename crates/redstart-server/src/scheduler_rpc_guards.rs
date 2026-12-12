use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

use crate::agent::AgentHandle;
use crate::agent_rpc_waiter::extract_error_detail;

/// Outcome of a completed `StartedAgentPrompt` collection including optional ACP `stopReason`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectedPrompt {
    pub(crate) text: String,
    pub(crate) stop_reason: Option<String>,
}

/// Typed error returned by `start_agent_prompt_if_preempt_gen`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StartPromptError {
    Preempted,
    Failed(String),
}

/// Typed error returned by `StartedAgentPrompt::collect_detailed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptCollectError {
    ChildRestarted,
    Rpc(String),
    Other(String),
}

impl PromptCollectError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::ChildRestarted => "agent child process restarted".to_owned(),
            Self::Rpc(msg) | Self::Other(msg) => msg,
        }
    }
}

pub(super) enum RpcWaitError {
    Rpc(String),
    Restarted,
    Timeout(String),
    Closed(String),
}

impl RpcWaitError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::Rpc(msg) | Self::Timeout(msg) | Self::Closed(msg) => msg,
            Self::Restarted => "agent child process restarted".to_owned(),
        }
    }
}

pub(super) fn ensure_same_gen(gen_rx: &watch::Receiver<u64>, start_gen: u64) -> Result<(), String> {
    if *gen_rx.borrow() == start_gen {
        Ok(())
    } else {
        Err("agent child process restarted".to_owned())
    }
}

pub(super) async fn await_rpc_with_gen(
    rpc_rx: oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    timeout: Duration,
    req_id: &str,
) -> Result<Value, RpcWaitError> {
    if *gen_rx.borrow() != start_gen {
        return Err(RpcWaitError::Restarted);
    }
    tokio::select! {
        res = tokio::time::timeout(timeout, rpc_rx) => match res {
            Ok(Ok(val)) => {
                if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                    return Err(RpcWaitError::Rpc(extract_error_detail(err)));
                }
                Ok(val.get("result").cloned().unwrap_or(Value::Null))
            }
            Ok(Err(_)) => Err(RpcWaitError::Restarted),
            Err(_) => Err(RpcWaitError::Timeout(format!(
                "timed out waiting for `{req_id}` response"
            ))),
        },
        changed = gen_rx.changed() => {
            if changed.is_err() || *gen_rx.borrow() != start_gen {
                Err(RpcWaitError::Restarted)
            } else {
                Err(RpcWaitError::Closed("agent generation watch closed".to_owned()))
            }
        }
    }
}

pub(super) struct PendingRpcGuard {
    agent: AgentHandle,
    req_id: String,
    armed: bool,
}

impl PendingRpcGuard {
    pub(super) fn new(agent: &AgentHandle, req_id: &str) -> Self {
        Self {
            agent: agent.clone(),
            req_id: req_id.to_owned(),
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingRpcGuard {
    fn drop(&mut self) {
        if self.armed {
            self.agent.remove_internal_rpc(&self.req_id);
        }
    }
}

pub(super) struct PendingInitGuard {
    agent: AgentHandle,
    init_id: String,
    armed: bool,
}

impl PendingInitGuard {
    pub(super) fn new(agent: &AgentHandle, init_id: &str) -> Self {
        Self {
            agent: agent.clone(),
            init_id: init_id.to_owned(),
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingInitGuard {
    fn drop(&mut self) {
        if self.armed {
            self.agent.cancel_pending_init(&self.init_id);
        }
    }
}

pub(super) struct PendingPromptGuard {
    agent: AgentHandle,
    session_id: String,
    prompt_id: String,
    sent: bool,
    child_restarted: bool,
    armed: bool,
}

impl PendingPromptGuard {
    pub(super) fn new(agent: &AgentHandle, session_id: &str, prompt_id: &str) -> Self {
        Self {
            agent: agent.clone(),
            session_id: session_id.to_owned(),
            prompt_id: prompt_id.to_owned(),
            sent: false,
            child_restarted: false,
            armed: true,
        }
    }

    pub(super) fn mark_sent(&mut self) {
        self.sent = true;
    }

    pub(super) fn mark_child_restarted(&mut self) {
        self.child_restarted = true;
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }

    fn build_cancel_frame(&self) -> String {
        json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": self.session_id }
        })
        .to_string()
    }

    pub(super) async fn cancel_and_cleanup(&mut self) {
        if !self.armed {
            return;
        }
        self.agent.remove_internal_rpc(&self.prompt_id);
        if self.sent && !self.child_restarted {
            self.sent = false;
            let _ = self.agent.send_line(self.build_cancel_frame()).await;
        }
        self.armed = false;
        self.agent
            .unregister_pending_prompt(&self.session_id, &Value::String(self.prompt_id.clone()));
    }
}

pub(super) fn capture_frame_delta(
    line: &str,
    target_sid: &str,
    buf: &mut String,
    max_chars: usize,
    captured_chars: &mut usize,
    truncated: &mut bool,
) {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if let Some((sid, delta)) = redstart_protocol::parse_session_text_delta(&val)
        && sid == target_sid
    {
        append_bounded_chars(buf, &delta, max_chars, captured_chars, truncated);
    }
}

pub(super) fn append_bounded_chars(
    buf: &mut String,
    delta: &str,
    max_chars: usize,
    captured_chars: &mut usize,
    truncated: &mut bool,
) {
    if delta.is_empty() {
        return;
    }
    if *captured_chars >= max_chars {
        *truncated = true;
        return;
    }
    for ch in delta.chars() {
        if *captured_chars >= max_chars {
            *truncated = true;
            return;
        }
        buf.push(ch);
        *captured_chars += 1;
    }
}

impl Drop for PendingPromptGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.agent.remove_internal_rpc(&self.prompt_id);
        self.agent
            .unregister_pending_prompt(&self.session_id, &Value::String(self.prompt_id.clone()));
        if self.sent
            && !self.child_restarted
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let agent = self.agent.clone();
            let cancel_frame = self.build_cancel_frame();
            rt.spawn(async move {
                let _ = agent.send_line(cancel_frame).await;
            });
        }
    }
}

impl super::StartedAgentPrompt {
    /// Awaits completion of a fire-and-forget host prompt (e.g. mid-session handoff seed turn)
    /// using liveness-aware idle/max timeouts rather than a fixed wall-clock cancel deadline.
    pub(crate) async fn await_with_liveness(mut self, agent: &AgentHandle) -> Result<(), String> {
        use crate::agent_prompt_wait::{
            LIVENESS_POLL_INTERVAL, PROMPT_IDLE_TIMEOUT, PROMPT_MAX_DURATION, WaitReplyOutcome,
            await_prompt_reply_with_liveness,
        };
        drop(self.rx);
        let session_id = self.session_id.clone();
        match await_prompt_reply_with_liveness(
            self.rpc_rx,
            &mut self.gen_rx,
            self.start_gen,
            None,
            PROMPT_IDLE_TIMEOUT,
            PROMPT_MAX_DURATION,
            LIVENESS_POLL_INTERVAL,
            || agent.is_prompt_still_alive(&session_id, PROMPT_IDLE_TIMEOUT),
        )
        .await
        {
            WaitReplyOutcome::Reply(val) => {
                self.guard.disarm();
                if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                    return Err(extract_error_detail(err));
                }
                Ok(())
            }
            WaitReplyOutcome::ChildRestarted => {
                self.guard.mark_child_restarted();
                Err("agent child process restarted".to_owned())
            }
            WaitReplyOutcome::ChannelClosed => {
                self.guard.mark_child_restarted();
                Err("internal RPC waiter closed unexpectedly".to_owned())
            }
            WaitReplyOutcome::TimedOut => {
                self.guard.cancel_and_cleanup().await;
                Err(format!(
                    "timed out waiting for idle `{}` response",
                    self.prompt_id
                ))
            }
            WaitReplyOutcome::Preempted => {
                self.guard.cancel_and_cleanup().await;
                Err(format!("prompt `{}` preempted", self.prompt_id))
            }
        }
    }
}
