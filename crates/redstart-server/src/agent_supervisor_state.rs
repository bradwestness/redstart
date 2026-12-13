//! Shared supervisor state (`SupervisorState`) coordinating stdout frame normalization,
//! host-initiated retry commits, and child-restart state resets.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{info, warn};

use crate::agent::OutboundFrame;
use crate::agent_auto_close::AutoCloseCoordinator;
use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction, RetryStdinRequest};
use crate::agent_dialect::{
    OutboundAction, normalize_outbound_frame, try_handle_unsupported_agent_request,
};
use crate::agent_frame_security::frame_has_json_escapes;
use crate::agent_interactive::{AgentInteractiveTracker, CreatedSessionEvent};
use crate::agent_live_empty::emit_user_session_created;
use crate::agent_rpc_waiter::{PendingRpcMap, SessionPreemptTracker};
use crate::agent_state::{EventRingBuffer, InitCache, LiveEmptySessionCache};
use crate::agent_turn_coord::ActiveTurnTracker;
use crate::indexer_queue::{IndexerSlot, emit_index};
use crate::terminal::TerminalManager;

fn is_loading_session_update(line: &str, active_turns: &ActiveTurnTracker) -> Option<String> {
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
        .filter(|sid| active_turns.is_loading_session(sid))
        .map(str::to_owned)
}

const AUTO_AUTH_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone)]
pub(crate) struct SupervisorState {
    pub(crate) agent_id: Option<String>,
    pub(crate) auto_auth_done_gen: Arc<AtomicU64>,
    pub(crate) stdin_tx: mpsc::Sender<String>,
    pub(crate) stdout_tx: broadcast::Sender<OutboundFrame>,
    pub(crate) running: Arc<AtomicBool>,
    pub(crate) child_gen_tx: watch::Sender<u64>,
    pub(crate) init_cache: InitCache,
    pub(crate) live_empty: LiveEmptySessionCache,
    pub(crate) canonical: CanonicalSessionTracker,
    pub(crate) replay_ring: EventRingBuffer,
    pub(crate) active_turns: ActiveTurnTracker,
    pub(crate) interactive: AgentInteractiveTracker,
    pub(crate) pending_rpcs: PendingRpcMap,
    pub(crate) preempt: SessionPreemptTracker,
    pub(crate) indexer_tx: IndexerSlot,
    pub(crate) auto_close: AutoCloseCoordinator,
}

impl SupervisorState {
    pub(crate) fn reset_child_state(&self) {
        let next_gen = self.child_gen_tx.borrow().wrapping_add(1);
        self.child_gen_tx.send_replace(next_gen);
        self.init_cache.reset();
        self.live_empty.reset();
        self.pending_rpcs.reset();
        self.active_turns.reset();
        let interrupted_steers = self.canonical.reset();
        self.interactive.reset();
        for req_id in interrupted_steers {
            self.broadcast_retry_error(&req_id, "Agent connection interrupted");
        }
    }

    pub(crate) fn broadcast_synthetic_rpc_reply(&self, line: String) {
        self.pending_rpcs.try_resolve(&line);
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
    ) -> bool {
        if *self.child_gen_tx.borrow() != expected_gen {
            return false;
        }
        let (ok, cancelled_steer) = self
            .canonical
            .observe_retry_stdin_if_gen(&line, expected_gen);
        if !ok {
            return false;
        }
        self.live_empty.observe_stdin_line(&line);
        self.interactive.observe_stdin_line(&line);
        let sent = self
            .active_turns
            .observe_stdin_if_gen_and_commit(expected_gen, line, |l| permit.send(l));
        if let Some(parked) = cancelled_steer {
            parked.settle(&self.pending_rpcs, |reply| {
                self.broadcast_synthetic_rpc_reply(reply);
            });
        }
        sent || is_native_steer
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
        if *self.child_gen_tx.borrow() != expected_gen {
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
        let committed = if let Some((ref sid, expected_preempt_gen)) = steer_preempt {
            self.preempt.run_if_gen(sid, expected_preempt_gen, || {
                if !self.commit_retry_permit(permit, line, expected_gen, is_native_steer) {
                    restarted = true;
                }
            })
        } else if !self.commit_retry_permit(permit, line, expected_gen, is_native_steer) {
            restarted = true;
            false
        } else {
            true
        };
        if restarted {
            self.broadcast_retry_error(&req_id, "Agent connection interrupted");
        } else if !committed {
            self.broadcast_retry_cancelled(&req_id);
        }
        drop(steer_guard);
    }

    pub(crate) fn mark_running(&self, is_running: bool) {
        self.running.store(is_running, Ordering::Release);
    }

    async fn send_reply_if_gen(&self, expected_gen: u64, reply: String) {
        if *self.child_gen_tx.borrow() != expected_gen {
            return;
        }
        if let Ok(permit) = self.stdin_tx.reserve().await {
            let _ = self
                .active_turns
                .observe_stdin_if_gen_and_commit(expected_gen, reply, |l| permit.send(l));
        }
    }

    pub(crate) fn handle_stdout_line(&self, line: String, term_mgr: &TerminalManager) {
        if line.trim().is_empty() {
            return;
        }
        if TerminalManager::is_terminal_request(&line) {
            let (mgr, st, expected_gen) =
                (term_mgr.clone(), self.clone(), *self.child_gen_tx.borrow());
            tokio::spawn(async move {
                if let Some(reply) = mgr.try_handle_agent_request(&line).await {
                    st.send_reply_if_gen(expected_gen, reply).await;
                }
            });
            return;
        }
        if let Some(reply) = try_handle_unsupported_agent_request(&line) {
            let (st, expected_gen) = (self.clone(), *self.child_gen_tx.borrow());
            tokio::spawn(async move {
                st.send_reply_if_gen(expected_gen, reply).await;
            });
            return;
        }
        let OutboundAction::Forward(line) = normalize_outbound_frame(line) else {
            return;
        };
        if crate::agent_auto_auth::is_auto_auth_response(&line) {
            self.pending_rpcs.try_resolve(&line);
            return;
        }
        let is_loading_update = is_loading_session_update(&line, &self.active_turns);
        let (line, sidecar_opt) = match self
            .canonical
            .process_stdout_line(line, is_loading_update.is_some())
        {
            CanonicalStdoutAction::Forward(norm) => (norm, None),
            CanonicalStdoutAction::ForwardWithSidecar(norm, sidecar) => (norm, Some(sidecar)),
            CanonicalStdoutAction::RetryStdin(retry_req) => {
                let (retry_st, expected_gen) = (self.clone(), *self.child_gen_tx.borrow());
                tokio::spawn(async move {
                    retry_st.commit_retry_stdin(expected_gen, retry_req).await;
                });
                return;
            }
            CanonicalStdoutAction::Drop => return,
        };
        let cur_gen = *self.child_gen_tx.borrow();
        if sidecar_opt.is_none()
            && is_loading_update.is_none()
            && self.auto_auth_done_gen.load(Ordering::Acquire) != cur_gen
            && let Some(methods) = crate::agent_auto_auth::extract_init_auth_methods(&line)
            && self.auto_auth_done_gen.swap(cur_gen, Ordering::AcqRel) != cur_gen
        {
            let st = self.clone();
            tokio::spawn(async move {
                st.run_auto_auth_then_deliver(cur_gen, methods, line).await;
            });
            return;
        }
        self.deliver_stdout_frame(line, sidecar_opt, is_loading_update);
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
        if *self.child_gen_tx.borrow() != expected_gen {
            return;
        }
        let Some(method_id) = method_opt else {
            self.deliver_stdout_frame(init_line, None, None);
            return;
        };
        let req_id = format!(
            "{}{expected_gen}",
            crate::agent_auto_auth::AUTO_AUTH_RPC_PREFIX
        );
        let rx = self.pending_rpcs.register(&req_id);
        let req_line = json!({
            "jsonrpc": "2.0", "id": req_id, "method": "authenticate",
            "params": { "methodId": method_id }
        })
        .to_string();
        self.send_reply_if_gen(expected_gen, req_line).await;
        let mut gen_rx = self.child_gen_tx.subscribe();
        let auth_result = tokio::select! {
            res = tokio::time::timeout(AUTO_AUTH_TIMEOUT, rx) => Some(res),
            _ = gen_rx.wait_for(|g| *g != expected_gen) => None,
        };
        self.pending_rpcs.remove(&req_id);
        match auth_result {
            Some(Ok(Ok(v))) if v.get("error").is_none_or(Value::is_null) => {
                info!(agent_id = ?self.agent_id, method_id, "Auto-authenticated ACP agent from environment");
            }
            Some(Ok(Ok(v))) => {
                warn!(agent_id = ?self.agent_id, method_id, error = ?v.get("error"), "ACP auto-authenticate returned error");
            }
            Some(Ok(Err(_))) | None => return,
            Some(Err(_)) => {
                warn!(agent_id = ?self.agent_id, method_id, "ACP auto-authenticate timed out; delivering initialize response");
            }
        }
        if *self.child_gen_tx.borrow() == expected_gen {
            self.deliver_stdout_frame(init_line, None, None);
        }
    }

    fn deliver_stdout_frame(
        &self,
        line: String,
        sidecar_opt: Option<String>,
        is_loading_update: Option<String>,
    ) {
        self.init_cache.observe_stdout_line(&line);
        self.live_empty.observe_stdout_line(&line);
        let (finished_session_id, loading_session_id) =
            self.active_turns.observe_stdout_line(&line);
        let is_loading = is_loading_update.is_some() || loading_session_id.is_some();
        self.interactive
            .observe_stdout_line_with(&line, is_loading, |ev| match ev {
                CreatedSessionEvent::User(new_sid) => {
                    emit_user_session_created(self, new_sid);
                    self.auto_close.note_session_created(new_sid);
                }
                CreatedSessionEvent::InternalBg { req_id, session_id } => {
                    self.interactive
                        .emit_session_agent(&self.indexer_tx, session_id);
                    let _ = self
                        .auto_close
                        .pin_bg_created_if_waiting(req_id, session_id);
                }
            });
        if let Some(sidecar) = sidecar_opt
            && !is_loading
        {
            self.pending_rpcs.try_resolve(&sidecar);
            let seq = self.replay_ring.record_if_session_update(&sidecar);
            let _ = self.stdout_tx.send(OutboundFrame {
                seq,
                line: sidecar,
                finished_session_id: None,
                is_loading: false,
                loading_session_id: None,
            });
        }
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
        let seq = (!is_loading)
            .then(|| self.replay_ring.record_if_session_update(&line))
            .flatten();
        self.pending_rpcs.try_resolve(&line);
        let _ = self.stdout_tx.send(OutboundFrame {
            seq,
            line,
            finished_session_id,
            is_loading,
            loading_session_id: loading_session_id.or(is_loading_update),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tokio::sync::OnceCell;

    use super::*;
    use crate::db::ServerDb;
    use crate::indexer::{IndexEvent, spawn_indexer};
    use crate::turn_telemetry_store::list_session_turn_telemetry;

    #[tokio::test]
    async fn handle_stdout_line_preserves_exact_prompt_response_usage_and_model_id() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-sup-telem-{}-{}",
            std::process::id(),
            crate::db_attention::now_epoch_millis()
        ));
        std::fs::create_dir_all(&dir).expect("tempdir");
        let db = ServerDb::open(&dir.join("sup.db")).await.expect("open db");
        let db_cell = Arc::new(OnceCell::new());
        let _ = db_cell.set(db.clone());
        let (phone_tx, _phone_rx) = broadcast::channel(16);
        let indexer = spawn_indexer(Arc::clone(&db_cell), phone_tx);
        let indexer_slot: IndexerSlot = Arc::new(Mutex::new(Some(indexer.clone())));
        let interactive = AgentInteractiveTracker::default();
        interactive.set_agent_id("claude".to_owned());
        let active_turns = ActiveTurnTracker::with_deps(indexer_slot.clone(), interactive.clone());
        let (stdin_tx, _stdin_rx) = mpsc::channel(16);
        let (stdout_tx, _stdout_rx) = broadcast::channel(16);
        let (child_gen_tx, _child_gen_rx) = watch::channel(1u64);
        let sup = SupervisorState {
            agent_id: Some("claude".to_owned()),
            auto_auth_done_gen: Arc::new(AtomicU64::new(u64::MAX)),
            stdin_tx,
            stdout_tx,
            running: Arc::new(AtomicBool::new(true)),
            child_gen_tx,
            init_cache: InitCache::default(),
            live_empty: LiveEmptySessionCache::default(),
            canonical: CanonicalSessionTracker::default(),
            replay_ring: EventRingBuffer::default(),
            active_turns,
            interactive,
            pending_rpcs: PendingRpcMap::default(),
            preempt: SessionPreemptTracker::default(),
            indexer_tx: indexer_slot,
            auto_close: AutoCloseCoordinator::default(),
        };
        let terminals = TerminalManager::default();
        let sid = "sess-sup-exact-1";
        let prompt_req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "session/prompt",
            "params": {
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "Summarize" }]
            }
        })
        .to_string();
        sup.active_turns.observe_stdin_line(&prompt_req);
        indexer.send(IndexEvent::Inbound(prompt_req));
        sup.handle_stdout_line(
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Here is the exact summary." }
                    }
                }
            })
            .to_string(),
            &terminals,
        );
        sup.handle_stdout_line(
            json!({
                "jsonrpc": "2.0",
                "id": 42,
                "result": {
                    "stopReason": "end_turn",
                    "modelId": "claude-sonnet-4",
                    "usage": {
                        "inputTokens": 2400,
                        "outputTokens": 115,
                        "cachedReadTokens": 1800,
                        "cost": { "amount": 0.015, "currency": "USD" }
                    }
                }
            })
            .to_string(),
            &terminals,
        );
        indexer.flush().await;

        let rows = list_session_turn_telemetry(db.pool(), sid, 10)
            .await
            .expect("list telemetry");
        assert_eq!(rows.len(), 1);
        let rec = &rows[0];
        assert!(!rec.is_estimated, "exact ACP usage must not fall back");
        assert_eq!(rec.model_id.as_deref(), Some("claude-sonnet-4"));
        assert_eq!(rec.input_tokens, Some(2400));
        assert_eq!(rec.output_tokens, 115);
        assert_eq!(rec.cached_read_tokens, Some(1800));
        assert_eq!(rec.cost_amount, Some(0.015));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
