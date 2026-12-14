//! Shared supervisor state (`SupervisorState`) coordinating stdout frame normalization,
//! host-initiated retry commits, and child-restart state resets.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};

use crate::agent::OutboundFrame;
use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction, RetryStdinRequest};
use crate::agent_dialect::{
    OutboundAction, normalize_outbound_frame, try_handle_unsupported_agent_request,
};
use crate::agent_frame_security::frame_has_json_escapes;
use crate::agent_live_empty::emit_user_session_created;
use crate::agent_rpc_waiter::SessionPreemptTracker;
use crate::agent_session_actor::AgentSessionActor;
use crate::indexer_queue::{IndexerSlot, emit_index};
use crate::terminal::TerminalManager;

fn is_loading_session_update(line: &str, sessions: &AgentSessionActor) -> Option<String> {
    if !frame_has_json_escapes(line) && !line.contains("\"session/update\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(line).ok()?;
    if val.get("method").and_then(Value::as_str) != Some("session/update") {
        return None;
    }
    val.get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|sid| sessions.turns().is_loading_session(sid))
        .map(str::to_owned)
}

const AUTO_AUTH_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone)]
pub(crate) struct SupervisorState {
    pub(crate) agent_id: Option<String>,
    pub(crate) stdin_tx: mpsc::Sender<String>,
    pub(crate) stdout_tx: broadcast::Sender<OutboundFrame>,
    pub(crate) sessions: AgentSessionActor,
    pub(crate) canonical: CanonicalSessionTracker,
    pub(crate) preempt: SessionPreemptTracker,
    pub(crate) indexer_tx: IndexerSlot,
}

impl SupervisorState {
    pub(crate) fn reset_child_state(&self) {
        // Phase 1: atomically reset session + protocol world and bump child_gen / turns.reset_gen
        // BEFORE releasing canonical's parked SteerTransitionGuards and BEFORE waking gen N+1
        // waiters, so canonical is already at `next_gen` when any woken waiter resumes.
        let (next_gen, pending) = self.sessions.begin_reset_for_new_child();
        let interrupted_steers = self.canonical.reset_to_gen(next_gen);
        self.sessions.finish_reset_for_new_child(pending);
        for req_id in interrupted_steers {
            self.broadcast_interrupted_error(&req_id, "Agent connection interrupted");
        }
    }

    fn broadcast_interrupted_error(&self, req_id: &Value, message: &str) {
        if let Ok(line) = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32000, "message": message }
        })) {
            // Skip unfenced pending_rpcs resolution here: gen-N waiters were already closed in
            // finish_reset_for_new_child, and a newly registered gen-(N+1) waiter must not be hit.
            let _ = self.stdout_tx.send(OutboundFrame {
                seq: None,
                line,
                finished_session_id: None,
                is_loading: false,
                loading_session_id: None,
            });
        }
    }

    pub(crate) fn broadcast_synthetic_rpc_reply(&self, line: String) {
        self.sessions.protocol().try_resolve_rpc(&line);
        let _ = self.stdout_tx.send(OutboundFrame {
            seq: None,
            line,
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        });
    }

    pub(crate) fn broadcast_retry_error(&self, req_id: &Value, message: &str) {
        if let Ok(line) = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32000, "message": message }
        })) {
            self.broadcast_synthetic_rpc_reply(line);
        }
    }

    pub(crate) fn broadcast_retry_cancelled(&self, req_id: &Value) {
        if let Ok(line) = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "stopReason": "cancelled" }
        })) {
            self.broadcast_synthetic_rpc_reply(line);
        }
    }

    fn commit_retry_permit(
        &self,
        permit: mpsc::Permit<'_, String>,
        line: String,
        expected_gen: u64,
        is_native_steer: bool,
    ) -> (bool, Option<crate::agent_stream_state::CancelledAsyncSteer>) {
        if self.sessions.current_child_gen() != expected_gen {
            return (false, None);
        }
        let (ok, cancelled_steer) = self
            .canonical
            .observe_retry_stdin_if_gen(&line, expected_gen);
        if !ok {
            return (false, None);
        }
        let sent = self
            .sessions
            .observe_stdin_if_gen_and_commit(expected_gen, line, |l| permit.send(l))
            .is_some();
        (sent || is_native_steer, cancelled_steer)
    }

    /// Commits a host-generated retry RPC (such as `session/prompt` fallback after a
    /// `promptRequired` native steer race or legacy config fallback) without re-indexing the
    /// original user prompt, guarding against child restart and `SessionPreemptTracker` cancel.
    pub(crate) async fn commit_retry_stdin(&self, expected_gen: u64, retry: RetryStdinRequest) {
        let RetryStdinRequest {
            req_id,
            line,
            native_steer,
        } = retry;
        let is_native_steer = native_steer.is_some();
        let (steer_preempt, steer_guard) = match native_steer {
            Some(ctx) => (
                ctx.expected_preempt_gen.map(|g| (ctx.session_id, g)),
                ctx.steer_guard,
            ),
            None => (None, None),
        };
        if self.sessions.current_child_gen() != expected_gen {
            self.broadcast_retry_error(&req_id, "Agent connection interrupted");
            drop(steer_guard);
            return;
        }
        if let Some((ref sid, expected_preempt_gen)) = steer_preempt
            && self.preempt.current_gen(sid) != expected_preempt_gen
        {
            self.broadcast_retry_cancelled(&req_id);
            drop(steer_guard);
            return;
        }
        let Ok(permit) = self.stdin_tx.reserve().await else {
            self.broadcast_retry_error(&req_id, "Agent connection interrupted");
            drop(steer_guard);
            return;
        };
        let mut restarted = false;
        let mut cancelled_steer = None;
        let committed = if let Some((ref sid, expected_preempt_gen)) = steer_preempt {
            self.preempt.run_if_gen(sid, expected_preempt_gen, || {
                let (ok, parked) =
                    self.commit_retry_permit(permit, line, expected_gen, is_native_steer);
                cancelled_steer = parked;
                if !ok {
                    restarted = true;
                }
            })
        } else {
            let (ok, parked) =
                self.commit_retry_permit(permit, line, expected_gen, is_native_steer);
            cancelled_steer = parked;
            if ok {
                true
            } else {
                restarted = true;
                false
            }
        };
        if let Some(parked) = cancelled_steer {
            // broadcast_synthetic_rpc_reply already resolves pending_rpcs once.
            parked.settle(|_| {}, |reply| self.broadcast_synthetic_rpc_reply(reply));
        }
        if restarted {
            self.broadcast_retry_error(&req_id, "Agent connection interrupted");
        } else if !committed {
            self.broadcast_retry_cancelled(&req_id);
        }
        drop(steer_guard);
    }

    pub(crate) fn mark_running(&self, is_running: bool) {
        self.sessions.set_running(is_running);
    }

    async fn send_reply_if_gen(&self, expected_gen: u64, reply: String) {
        if self.sessions.current_child_gen() != expected_gen {
            return;
        }
        if let Ok(permit) = self.stdin_tx.reserve().await {
            let _ = self
                .sessions
                .observe_stdin_if_gen_and_commit(expected_gen, reply, |l| permit.send(l));
        }
    }

    pub(crate) fn handle_stdout_line(&self, line: String, term_mgr: &TerminalManager) {
        let expected_gen = self.sessions.current_child_gen();
        self.handle_stdout_line_for_gen(expected_gen, line, term_mgr);
    }

    pub(crate) fn handle_stdout_line_for_gen(
        &self,
        expected_gen: u64,
        line: String,
        term_mgr: &TerminalManager,
    ) {
        if line.trim().is_empty() || self.sessions.current_child_gen() != expected_gen {
            return;
        }
        if TerminalManager::is_terminal_request(&line) {
            let (mgr, st) = (term_mgr.clone(), self.clone());
            tokio::spawn(async move {
                if let Some(reply) = mgr.try_handle_agent_request(&line).await {
                    st.send_reply_if_gen(expected_gen, reply).await;
                }
            });
            return;
        }
        if let Some(reply) = try_handle_unsupported_agent_request(&line) {
            let st = self.clone();
            tokio::spawn(async move {
                st.send_reply_if_gen(expected_gen, reply).await;
            });
            return;
        }
        let OutboundAction::Forward(line) = normalize_outbound_frame(line) else {
            return;
        };
        if crate::agent_auto_auth::is_auto_auth_response(&line) {
            self.sessions
                .protocol()
                .try_resolve_rpc_if_gen(expected_gen, &line);
            return;
        }
        let is_loading_update = is_loading_session_update(&line, &self.sessions);
        let (line, sidecar_opt) = match self.canonical.process_stdout_line_if_gen(
            expected_gen,
            line,
            is_loading_update.is_some(),
        ) {
            CanonicalStdoutAction::Forward(norm) => (norm, None),
            CanonicalStdoutAction::ForwardWithSidecar(norm, sidecar) => (norm, Some(sidecar)),
            CanonicalStdoutAction::RetryStdin(retry_req) => {
                let retry_st = self.clone();
                tokio::spawn(async move {
                    retry_st.commit_retry_stdin(expected_gen, retry_req).await;
                });
                return;
            }
            CanonicalStdoutAction::Drop => return,
        };
        if sidecar_opt.is_none()
            && is_loading_update.is_none()
            && let Some(methods) = crate::agent_auto_auth::extract_init_auth_methods(&line)
            && self.sessions.protocol().try_claim_auto_auth(expected_gen)
        {
            let st = self.clone();
            tokio::spawn(async move {
                st.run_auto_auth_then_deliver(expected_gen, methods, line)
                    .await;
            });
            return;
        }
        self.deliver_stdout_frame(expected_gen, line, sidecar_opt, is_loading_update);
    }

    async fn run_auto_auth_then_deliver(
        &self,
        expected_gen: u64,
        methods: Vec<String>,
        init_line: String,
    ) {
        let agent_id = self.agent_id.clone();
        let method_opt = tokio::task::spawn_blocking(move || {
            crate::agent_auto_auth::select_env_auto_auth_for_methods(&methods, agent_id.as_deref())
        })
        .await
        .ok()
        .flatten();
        if self.sessions.current_child_gen() != expected_gen {
            return;
        }
        let Some(method_id) = method_opt else {
            self.deliver_stdout_frame(expected_gen, init_line, None, None);
            return;
        };
        let req_id = format!(
            "{}{expected_gen}",
            crate::agent_auto_auth::AUTO_AUTH_RPC_PREFIX
        );
        let Some((rx, cleanup)) = self
            .sessions
            .protocol()
            .register_rpc_if_gen(&req_id, expected_gen)
        else {
            return;
        };
        let req_line = json!({
            "jsonrpc": "2.0", "id": req_id, "method": "authenticate",
            "params": { "methodId": method_id }
        })
        .to_string();
        self.send_reply_if_gen(expected_gen, req_line).await;
        let mut gen_rx = self.sessions.child_generation();
        let auth_result = tokio::select! {
            res = tokio::time::timeout(AUTO_AUTH_TIMEOUT, rx) => Some(res),
            _ = gen_rx.wait_for(|g| *g != expected_gen) => None,
        };
        drop(cleanup);
        match auth_result {
            Some(Ok(Ok(v))) if v.get("error").is_none_or(Value::is_null) => {
                info!(agent_id = ?self.agent_id, method_id, "Auto-authenticated ACP agent from environment");
            }
            Some(Ok(Ok(v))) => {
                warn!(agent_id = ?self.agent_id, method_id, error = ?v.get("error"), "ACP auto-authenticate returned error");
            }
            Some(Ok(Err(_))) => {
                if self.sessions.current_child_gen() != expected_gen {
                    return;
                }
                warn!(agent_id = ?self.agent_id, method_id, "ACP auto-authenticate waiter evicted; delivering initialize response");
            }
            None => return,
            Some(Err(_)) => {
                warn!(agent_id = ?self.agent_id, method_id, "ACP auto-authenticate timed out; delivering initialize response");
            }
        }
        self.deliver_stdout_frame(expected_gen, init_line, None, None);
    }

    fn deliver_stdout_frame(
        &self,
        expected_gen: u64,
        line: String,
        sidecar_opt: Option<String>,
        is_loading_update: Option<String>,
    ) {
        let state = self.sessions.protocol().observe_stdout_state_if_gen(
            expected_gen,
            &line,
            is_loading_update.is_some(),
        );
        if state.dropped_stale_gen {
            return;
        }
        let finished_session_id = state.finished_session_id;
        let loading_session_id = state.loading_session_id;
        let is_loading = is_loading_update.is_some() || loading_session_id.is_some();
        for (session_id, cwd) in state.created_user_sessions {
            emit_user_session_created(self, &session_id, cwd);
        }
        if let Some(sidecar) = sidecar_opt {
            let committed =
                self.sessions
                    .protocol()
                    .commit_sidecar_if_gen(expected_gen, &sidecar, is_loading);
            if committed.should_broadcast {
                let _ = self.stdout_tx.send(OutboundFrame {
                    seq: committed.seq,
                    line: sidecar,
                    finished_session_id: None,
                    is_loading: false,
                    loading_session_id: None,
                });
            }
        }
        // Enqueue into the FIFO indexer BEFORE advancing `replay_ring.next_seq` so
        // `GET /api/sessions/{id}/snapshot` (`latest_seq()` -> `indexer.flush()`) never
        // stamps a replay_seq whose frame is not yet in the indexer queue.
        if crate::indexer::should_index_outbound(&line, false, is_loading) {
            emit_index(
                &self.indexer_tx,
                crate::indexer::IndexEvent::Outbound {
                    line: line.clone(),
                    finished_session_id: None,
                    is_loading,
                },
            );
        }
        let crate::agent_protocol_actor::FinishFrameOutcome::Broadcast { seq } = self
            .sessions
            .protocol()
            .finish_stdout_frame_if_gen(expected_gen, &line, is_loading)
        else {
            return;
        };
        let _ = self.stdout_tx.send(OutboundFrame {
            seq,
            line,
            finished_session_id,
            is_loading,
            loading_session_id: loading_session_id.or(is_loading_update),
        });
    }
}
