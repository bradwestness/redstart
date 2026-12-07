use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{
    Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, broadcast, mpsc, oneshot, watch,
};
use tracing::{error, info, warn};

use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction, RetryStdinRequest};
use crate::agent_dialect::{
    OutboundAction, normalize_outbound_frame, try_handle_unsupported_agent_request,
};
use crate::agent_frame_security::frame_has_json_escapes;
use crate::agent_interactive::AgentInteractiveTracker;
use crate::agent_rpc_waiter::{PendingRpcMap, SessionPreemptTracker};
use crate::agent_state::{
    EventRingBuffer, InitAttempt, InitCache, LiveEmptySessionCache, read_bounded_line_lossy,
};
pub(crate) use crate::agent_turn_coord::ActiveSteerAttempt;
use crate::agent_turn_coord::ActiveTurnTracker;
pub use crate::agent_turn_coord::{ActiveTurnInfo, SteerTransitionGuard};
use crate::indexer_queue::{IndexerSlot, emit_index};
use crate::terminal::TerminalManager;

const STDIN_QUEUE_CAPACITY: usize = 256;
const BROADCAST_CAPACITY: usize = 4096;
const MAX_CONCURRENT_CLIENT_PROMPTS: usize = 64;
const MAX_AGENT_STDOUT_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_AGENT_STDERR_LINE_BYTES: usize = 64 * 1024;
const STREAM_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
const RESTART_DELAY: Duration = Duration::from_secs(2);

/// Error returned by atomic preempt-checked prompt dispatch to ACP child stdin.
pub(crate) enum PromptSendError {
    Preempted,
    Transport(anyhow::Error),
}

/// An outbound JSON-RPC line emitted by an ACP agent, tagged with its replay sequence ID
/// when it is a `session/update` notification.
#[derive(Clone, Debug)]
pub struct OutboundFrame {
    pub seq: Option<u64>,
    pub line: String,
    pub finished_session_id: Option<String>,
    pub is_loading: bool,
    pub loading_session_id: Option<String>,
}

/// Handle to a supervised, persistent ACP stdio subprocess.
#[derive(Clone)]
pub struct AgentHandle {
    stdin_tx: mpsc::Sender<String>,
    stdout_tx: broadcast::Sender<OutboundFrame>,
    running: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
    child_gen_tx: watch::Sender<u64>,
    init_cache: InitCache,
    live_empty: LiveEmptySessionCache,
    canonical: CanonicalSessionTracker,
    replay_ring: EventRingBuffer,
    active_turns: ActiveTurnTracker,
    interactive: AgentInteractiveTracker,
    pending_rpcs: PendingRpcMap,
    preempt: SessionPreemptTracker,
    indexer_tx: IndexerSlot,
    client_prompt_permits: Arc<Semaphore>,
}

impl AgentHandle {
    /// Spawns the supervisor task managing the persistent ACP subprocess.
    #[must_use]
    pub fn spawn(command: String, args: Vec<String>, cwd: Option<PathBuf>) -> Self {
        let (stdin_tx, stdin_rx) = mpsc::channel::<String>(STDIN_QUEUE_CAPACITY);
        let (stdout_tx, _) = broadcast::channel::<OutboundFrame>(BROADCAST_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (child_gen_tx, _) = watch::channel(0u64);
        let running = Arc::new(AtomicBool::new(false));
        let init_cache = InitCache::default();
        let live_empty = LiveEmptySessionCache::default();
        let canonical = CanonicalSessionTracker::new(&command, cwd.as_deref());
        let replay_ring = EventRingBuffer::default();
        let indexer_tx: IndexerSlot = Arc::new(Mutex::new(None));
        let interactive = AgentInteractiveTracker::default();
        let active_turns =
            ActiveTurnTracker::with_deps(Arc::clone(&indexer_tx), interactive.clone());
        let pending_rpcs = PendingRpcMap::default();
        let preempt = SessionPreemptTracker::default();
        let client_prompt_permits = Arc::new(Semaphore::new(MAX_CONCURRENT_CLIENT_PROMPTS));

        let sup_state = SupervisorState {
            stdin_tx: stdin_tx.clone(),
            stdout_tx: stdout_tx.clone(),
            running: Arc::clone(&running),
            child_gen_tx: child_gen_tx.clone(),
            init_cache: init_cache.clone(),
            live_empty: live_empty.clone(),
            canonical: canonical.clone(),
            replay_ring: replay_ring.clone(),
            active_turns: active_turns.clone(),
            interactive: interactive.clone(),
            pending_rpcs: pending_rpcs.clone(),
            preempt: preempt.clone(),
            indexer_tx: Arc::clone(&indexer_tx),
        };
        let handle = Self {
            stdin_tx,
            stdout_tx,
            running,
            shutdown_tx,
            child_gen_tx,
            init_cache,
            live_empty,
            canonical,
            replay_ring,
            active_turns,
            interactive,
            pending_rpcs,
            preempt,
            indexer_tx,
            client_prompt_permits,
        };

        tokio::spawn(supervise_agent(
            command,
            args,
            cwd,
            Arc::new(AsyncMutex::new(stdin_rx)),
            shutdown_rx,
            sup_state,
        ));

        handle
    }

    /// Attaches the server's sequential SQLite indexer to this agent handle.
    pub fn attach_indexer(&self, tx: crate::indexer::IndexerHandle) {
        *self
            .indexer_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
    }

    /// Subscribes to child-process generation bumps (incremented on every subprocess exit/restart).
    #[must_use]
    pub fn child_generation(&self) -> watch::Receiver<u64> {
        self.child_gen_tx.subscribe()
    }

    /// Checks whether an inbound `initialize` request can be answered directly from cache,
    /// waiting briefly if another `initialize` is already in flight (single-flight coalescing).
    pub async fn try_handle_initialize_coalesced(&self, line: &str) -> Option<String> {
        match self.init_cache.begin_initialize(line) {
            InitAttempt::Cached(resp) => Some(resp),
            InitAttempt::WaitInFlight => {
                let settled = self
                    .init_cache
                    .wait_in_flight(Duration::from_secs(15))
                    .await;
                self.init_cache.finish_wait_in_flight(line, !settled)
            }
            InitAttempt::SendToAgent => None,
        }
    }

    /// Removes a failed or timed-out host `initialize` request ID from `InitCache::pending_ids`
    /// and notifies any coalesced waiters.
    pub(crate) fn cancel_pending_init(&self, req_id: &str) {
        self.init_cache
            .cancel_pending(&Value::String(req_id.to_owned()));
    }

    /// Checks whether an inbound `initialize` request can be answered directly from cache.
    #[must_use]
    pub fn try_handle_initialize(&self, line: &str) -> Option<String> {
        self.init_cache.try_handle_initialize(line)
    }

    /// Updates cached `configOptions` for a live empty session after host-intercepted changes.
    pub fn update_live_empty_config_options(&self, session_id: &str, config_options: &Value) {
        self.live_empty
            .update_config_options(session_id, config_options);
    }

    /// Registers a lossless oneshot waiter for an internal JSON-RPC request ID, sends `line`,
    /// and waits for the matching JSON-RPC response without being vulnerable to broadcast lag.
    pub async fn call_internal_rpc(
        &self,
        req_id: &str,
        line: String,
        timeout: Duration,
    ) -> Result<Value> {
        let rx = self.pending_rpcs.register(req_id);
        if let Err(err) = self.send_line(line).await {
            self.pending_rpcs.remove(req_id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(_)) => Err(anyhow!("agent child process restarted")),
            Err(_) => {
                self.pending_rpcs.remove(req_id);
                Err(anyhow!("timed out waiting for internal RPC reply"))
            }
        }
    }

    /// Registers a lossless oneshot waiter for an internal JSON-RPC request ID.
    pub(crate) fn register_internal_rpc(&self, req_id: &str) -> oneshot::Receiver<Value> {
        self.pending_rpcs.register(req_id)
    }

    /// Removes an unfulfilled internal RPC waiter on timeout or preemption.
    pub(crate) fn remove_internal_rpc(&self, req_id: &str) {
        self.pending_rpcs.remove(req_id);
    }

    /// Increments the session's preemption generation, immediately interrupting sleeping
    /// retry/wait loops for `session_id` (used on steer and manual `session/cancel`).
    #[must_use]
    pub fn preempt_session(&self, session_id: &str) -> u64 {
        self.preempt.preempt(session_id)
    }

    /// Atomically bumps the preemption generation and subscribes under the same lock.
    #[must_use]
    pub fn preempt_and_subscribe(&self, session_id: &str) -> (u64, watch::Receiver<u64>) {
        self.preempt.preempt_and_subscribe(session_id)
    }

    /// Subscribes to preemption generation updates for `session_id`.
    #[must_use]
    pub fn subscribe_preempt(&self, session_id: &str) -> (u64, watch::Receiver<u64>) {
        self.preempt.subscribe(session_id)
    }

    /// Holds `has_active_turn(session_id) == true` across a steer cancel -> dispatch transition.
    #[must_use]
    pub fn begin_steer_transition(&self, session_id: &str) -> SteerTransitionGuard {
        self.active_turns.begin_transition(session_id, true)
    }

    /// Atomically probes whether `session_id` has an in-flight prompt for native steering,
    /// returning a [`SteerTransitionGuard`] only when a prompt is actively executing on the child.
    #[must_use]
    pub(crate) fn try_begin_active_steer(&self, session_id: &str) -> ActiveSteerAttempt {
        self.active_turns.try_begin_active_steer(session_id)
    }

    /// Holds `has_active_turn(session_id) == true` across a steer or queued dispatch transition.
    #[must_use]
    pub fn begin_transition(&self, session_id: &str, is_steer: bool) -> SteerTransitionGuard {
        self.active_turns.begin_transition(session_id, is_steer)
    }

    /// Atomically reserves `session_id` as active if and only if no turn is currently active.
    #[must_use]
    pub fn try_begin_dispatch_reservation(&self, session_id: &str) -> Option<SteerTransitionGuard> {
        self.active_turns.try_begin_dispatch_reservation(session_id)
    }

    /// Acquires a bounded concurrency permit for a host-managed client `session/prompt` task.
    #[must_use]
    pub fn try_acquire_client_prompt_permit(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.client_prompt_permits)
            .try_acquire_owned()
            .ok()
    }

    /// Removes a timed-out or evicted prompt ID from `ActiveTurnTracker`.
    pub fn unregister_pending_prompt(&self, session_id: &str, id: &Value) {
        self.active_turns.unregister_pending_prompt(session_id, id);
    }

    /// Removes a `session/load` tracking entry on timeout or cancellation.
    pub fn unregister_loading_session(&self, session_id: &str, id: &Value) {
        self.active_turns.unregister_loading_session(session_id, id);
    }

    /// Sends `session/cancel` for `session_id` if and only if `expected_gen` is still the current
    /// preemption generation right when enqueuing into the FIFO stdin channel.
    pub async fn send_cancel_if_preempt_gen(&self, session_id: &str, expected_gen: u64) -> bool {
        if self.preempt.current_gen(session_id) != expected_gen {
            return false;
        }
        let Ok(permit) = self.stdin_tx.reserve().await else {
            return false;
        };
        let cancel_req = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": session_id }
        })
        .to_string();
        self.preempt.run_if_gen(session_id, expected_gen, || {
            self.commit_stdin_permit(permit, cancel_req);
        })
    }

    /// Waits until all in-flight prompt IDs for `session_id` finish, or until `timeout` / restart /
    /// preemption.
    pub async fn wait_for_prompts_idle(
        &self,
        session_id: &str,
        gen_rx: &mut watch::Receiver<u64>,
        start_gen: u64,
        preempt_rx: &mut watch::Receiver<u64>,
        my_preempt_gen: u64,
        timeout: Duration,
    ) -> bool {
        self.active_turns
            .wait_for_prompts_idle(
                session_id,
                gen_rx,
                start_gen,
                preempt_rx,
                my_preempt_gen,
                timeout,
            )
            .await
    }

    /// Returns buffered `session/update` notifications emitted after `after_seq`.
    #[must_use]
    pub fn replay_since(&self, after_seq: u64) -> Vec<(u64, String)> {
        self.replay_ring.replay_since(after_seq)
    }

    /// Returns the latest sequence ID recorded in the replay ring buffer.
    #[must_use]
    pub fn latest_seq(&self) -> u64 {
        self.replay_ring.latest_seq()
    }

    #[must_use]
    pub fn active_turns(&self) -> Vec<ActiveTurnInfo> {
        crate::agent_prompt_wait::merge_active_and_bg_turns(
            self.active_turns.snapshot(),
            self.interactive.open_background_turns(),
        )
    }

    /// Returns whether `session_id` currently has an in-flight `session/load` replay.
    #[must_use]
    pub fn is_loading_session(&self, session_id: &str) -> bool {
        self.active_turns.is_loading_session(session_id)
    }

    /// Returns whether `session_id` has a recently started or actively streaming `session/load`.
    #[must_use]
    pub fn has_active_load(&self, session_id: &str) -> bool {
        self.active_turns.has_active_load(session_id)
    }

    /// Returns the agent's canonicalized default working directory, if configured.
    #[must_use]
    pub fn default_cwd(&self) -> Option<String> {
        self.canonical.default_cwd()
    }

    /// Returns cached canonical `configOptions` for `session_id` if already observed on this agent.
    #[must_use]
    pub fn cached_config_options(&self, session_id: &str) -> Option<Vec<Value>> {
        self.canonical.cached_config_options(session_id)
    }

    /// Returns whether `session_id` currently has an active turn or transition guard.
    #[must_use]
    pub fn has_active_turn(&self, session_id: &str) -> bool {
        self.active_turns.has_active_turn(session_id)
    }

    /// Returns whether `session_id` currently has a `session/prompt` committed to child stdin.
    #[must_use]
    pub fn has_in_flight_prompts(&self, session_id: &str) -> bool {
        self.active_turns.has_in_flight_prompts(session_id)
    }

    #[must_use]
    pub(crate) fn is_prompt_still_alive(&self, session_id: &str, idle_window: Duration) -> bool {
        self.interactive.has_open_background_tool(session_id)
            || self.interactive.has_pending_interactive(session_id)
            || self
                .active_turns
                .last_activity(session_id)
                .is_some_and(|t| t.elapsed() < idle_window)
    }

    /// Returns whether `session_id` has any live in-flight activity (active turn, active
    /// `session/load`, or open background tool) that must be protected from pruning/compaction.
    #[must_use]
    pub fn is_session_live(&self, session_id: &str) -> bool {
        self.active_turns.has_active_turn(session_id)
            || self.active_turns.has_active_load(session_id)
            || self.interactive.has_open_background_tool(session_id)
    }

    /// Short-circuits `session/load` requests for sessions with an active turn or open
    /// background tool (`run_workflow`, `invoke_subagent`, `schedule`).
    #[must_use]
    pub fn try_handle_active_session_load(&self, line: &str) -> Option<String> {
        crate::agent_load_tracker::try_short_circuit_active_session_load(line, |sid| {
            self.active_turns.has_active_turn(sid) || self.interactive.has_open_background_tool(sid)
        })
        .map(|r| self.canonical.augment_short_circuited_load_response(r))
    }

    pub(crate) fn interactive(&self) -> &AgentInteractiveTracker {
        &self.interactive
    }

    pub(crate) fn broadcast_synthetic_frame(&self, line: String) {
        let seq = self.replay_ring.record_if_session_update(&line);
        let _ = self.stdout_tx.send(OutboundFrame {
            seq,
            line,
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        });
    }

    /// Short-circuits `session/load` or `session/resume` for brand-new empty sessions created
    /// on this live child process (avoiding Qwen `-32023` `session_writer_unavailable` errors).
    #[must_use]
    pub fn try_handle_live_empty_session_load(&self, line: &str) -> Option<String> {
        self.live_empty
            .try_handle_load_or_resume(line)
            .map(|r| self.canonical.augment_short_circuited_load_response(r))
    }

    /// Intercepts inbound `session/set_config_option` calls targeting host-managed Redstart
    /// extensions (such as `fast_model`).
    #[must_use]
    pub fn try_intercept_inbound_set_config(
        &self,
        line: String,
    ) -> crate::agent_dialect_config::InboundConfigAction {
        self.canonical.try_intercept_inbound_set_config(line)
    }

    /// Returns whether the upstream ACP agent supports native mid-turn steering (`_session/steering`).
    #[must_use]
    pub fn supports_native_steering(&self) -> bool {
        self.canonical.supports_native_steering()
    }

    /// Returns cached slash commands (`availableCommands`) for inline injection.
    #[must_use]
    pub fn cached_available_commands(&self) -> Vec<Value> {
        self.canonical.cached_available_commands()
    }

    /// Returns `(req_id, extra_cwds)` when an inbound `session/list {}` should be fanned out
    /// across known workspaces for per-`cwd` agents (e.g. `qwen`).
    #[must_use]
    pub fn plan_session_list_fanout(
        &self,
        line: &str,
        extra_hints: &[String],
    ) -> Option<(Value, Vec<String>)> {
        self.canonical.plan_session_list_fanout(line, extra_hints)
    }

    /// Sends a single NDJSON-safe JSON-RPC line to the ACP child process's stdin.
    pub async fn send_line(&self, line: String) -> Result<()> {
        check_single_line(&line)?;
        let permit = self
            .stdin_tx
            .reserve()
            .await
            .map_err(|_| anyhow!("ACP agent supervisor channel closed"))?;
        self.commit_stdin_permit(permit, line);
        Ok(())
    }

    /// Reserves a FIFO `stdin_tx` permit and commits `session/load` if and only if no prompt turn
    /// is currently active on `session_id`, closing the TOCTOU window between init and stdin write.
    pub(crate) async fn send_session_load_if_idle(
        &self,
        session_id: &str,
        req_id: &str,
        line: String,
    ) -> Result<bool> {
        check_single_line(&line)?;
        let permit = self
            .stdin_tx
            .reserve()
            .await
            .map_err(|_| anyhow!("ACP agent supervisor channel closed"))?;
        let line = self.canonical.rewrite_inbound_phase2(line);
        Ok(self.active_turns.try_commit_load_if_idle(
            session_id,
            Value::String(req_id.to_owned()),
            || {
                self.live_empty.observe_stdin_line(&line);
                self.canonical.observe_stdin_line(&line);
                self.interactive.observe_stdin_line(&line);
                permit.send(line);
            },
        ))
    }

    /// Reserves a FIFO `stdin_tx` permit and sends `line` if and only if `expected_gen` is still
    /// the current preemption generation for `session_id`, closing the race with `session/cancel`.
    pub(crate) async fn send_prompt_if_preempt_gen(
        &self,
        line: String,
        session_id: &str,
        expected_gen: u64,
    ) -> std::result::Result<(), PromptSendError> {
        check_single_line(&line).map_err(PromptSendError::Transport)?;
        if self.preempt.current_gen(session_id) != expected_gen {
            return Err(PromptSendError::Preempted);
        }
        let permit = self.stdin_tx.reserve().await.map_err(|_| {
            PromptSendError::Transport(anyhow!("ACP agent supervisor channel closed"))
        })?;
        if self.preempt.run_if_gen(session_id, expected_gen, || {
            self.commit_stdin_permit(permit, line);
        }) {
            Ok(())
        } else {
            Err(PromptSendError::Preempted)
        }
    }

    /// Reserves a FIFO `stdin_tx` permit and commits a native `_session/steering` RPC while
    /// binding its `SteerTransitionGuard` and current preemption generation into
    /// [`CanonicalSessionTracker`] so `promptRequired` fallbacks stay guarded across turn-end
    /// and `session/cancel` races.
    pub(crate) async fn send_native_steer(
        &self,
        line: String,
        session_id: &str,
        steer_guard: SteerTransitionGuard,
    ) -> std::result::Result<(), PromptSendError> {
        check_single_line(&line).map_err(PromptSendError::Transport)?;
        let expected_gen = self.preempt.current_gen(session_id);
        let permit = self.stdin_tx.reserve().await.map_err(|_| {
            PromptSendError::Transport(anyhow!("ACP agent supervisor channel closed"))
        })?;
        let mut steer_ctx = Some((expected_gen, steer_guard));
        let mut evicted_steer = None;
        let sent = self.preempt.run_if_gen(session_id, expected_gen, || {
            if let Some(ev) = crate::indexer::IndexEvent::from_inbound_line(&line) {
                emit_index(&self.indexer_tx, ev);
            }
            let line = self.canonical.rewrite_inbound_phase2(line);
            self.live_empty.observe_stdin_line(&line);
            evicted_steer = self
                .canonical
                .observe_stdin_line_with_steer(&line, steer_ctx.take());
            self.interactive.observe_stdin_line(&line);
            self.active_turns
                .observe_stdin_and_commit(line, |l| permit.send(l));
        });
        drop(evicted_steer);
        drop(steer_ctx);
        if sent {
            Ok(())
        } else {
            Err(PromptSendError::Preempted)
        }
    }

    fn commit_stdin_permit(&self, permit: mpsc::Permit<'_, String>, line: String) {
        // Index original user prompts BEFORE Phase 2 rewriting so synthetic `/compact` turns and
        // `[System instruction: ...]` prefixes never pollute SQLite/FTS5 chat history.
        if let Some(ev) = crate::indexer::IndexEvent::from_inbound_line(&line) {
            emit_index(&self.indexer_tx, ev);
        }
        let line = self.canonical.rewrite_inbound_phase2(line);
        self.live_empty.observe_stdin_line(&line);
        self.canonical.observe_stdin_line(&line);
        self.interactive.observe_stdin_line(&line);
        self.active_turns
            .observe_stdin_and_commit(line, |l| permit.send(l));
    }

    /// Subscribes to JSON-RPC frames emitted by the ACP child process's stdout.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<OutboundFrame> {
        self.stdout_tx.subscribe()
    }

    /// Returns whether the underlying ACP child process is currently running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Signals the supervisor to terminate the ACP child process and stop restarting it.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

fn check_single_line(line: &str) -> Result<()> {
    if line.contains('\n') || line.contains('\r') {
        Err(anyhow!(
            "refusing to write multi-line payload to NDJSON ACP stdin"
        ))
    } else {
        Ok(())
    }
}

fn is_shutdown(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow() || rx.has_changed().is_err()
}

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

async fn drain_stale_stdin(stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>) {
    let mut rx = stdin_rx.lock().await;
    while rx.try_recv().is_ok() {}
}

#[derive(Clone)]
struct SupervisorState {
    stdin_tx: mpsc::Sender<String>,
    stdout_tx: broadcast::Sender<OutboundFrame>,
    running: Arc<AtomicBool>,
    child_gen_tx: watch::Sender<u64>,
    init_cache: InitCache,
    live_empty: LiveEmptySessionCache,
    canonical: CanonicalSessionTracker,
    replay_ring: EventRingBuffer,
    active_turns: ActiveTurnTracker,
    interactive: AgentInteractiveTracker,
    pending_rpcs: PendingRpcMap,
    preempt: SessionPreemptTracker,
    indexer_tx: IndexerSlot,
}

impl SupervisorState {
    fn reset_child_state(&self) {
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

    fn broadcast_synthetic_rpc_reply(&self, line: String) {
        self.pending_rpcs.try_resolve(&line);
        let _ = self.stdout_tx.send(OutboundFrame {
            seq: None,
            line,
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        });
    }

    fn broadcast_retry_error(&self, req_id: &Value, message: &str) {
        if let Ok(line) = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32000, "message": message }
        })) {
            self.broadcast_synthetic_rpc_reply(line);
        }
    }

    fn broadcast_retry_cancelled(&self, req_id: &Value) {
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
        if *self.child_gen_tx.borrow() != expected_gen
            || !self
                .canonical
                .observe_retry_stdin_if_gen(&line, expected_gen)
        {
            return false;
        }
        self.live_empty.observe_stdin_line(&line);
        self.interactive.observe_stdin_line(&line);
        let sent = self
            .active_turns
            .observe_stdin_if_gen_and_commit(expected_gen, line, |l| permit.send(l));
        sent || is_native_steer
    }

    /// Commits a host-generated retry RPC (such as `session/prompt` fallback after a
    /// `promptRequired` native steer race or legacy config fallback) without re-indexing the
    /// original user prompt, guarding against child restart and `SessionPreemptTracker` cancel.
    async fn commit_retry_stdin(&self, expected_gen: u64, retry: RetryStdinRequest) {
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
}

async fn supervise_agent(
    command: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    stdin_rx: Arc<AsyncMutex<mpsc::Receiver<String>>>,
    mut shutdown_rx: watch::Receiver<bool>,
    st: SupervisorState,
) {
    let terminal_mgr = TerminalManager::default();
    let mut is_restart = false;
    loop {
        if is_shutdown(&shutdown_rx) {
            break;
        }

        if is_restart {
            drain_stale_stdin(&stdin_rx).await;
            st.reset_child_state();
        }
        is_restart = true;

        match run_once(
            &command,
            &args,
            cwd.as_ref(),
            &stdin_rx,
            &mut shutdown_rx,
            &terminal_mgr,
            &st,
        )
        .await
        {
            Ok(()) => info!("ACP agent process exited cleanly"),
            Err(err) => error!(error = %err, "ACP agent process failed"),
        }

        st.running.store(false, Ordering::Relaxed);
        st.reset_child_state();
        terminal_mgr.kill_all().await;
        drain_stale_stdin(&stdin_rx).await;

        if is_shutdown(&shutdown_rx) {
            break;
        }

        warn!(
            delay_secs = RESTART_DELAY.as_secs(),
            "Restarting persistent ACP agent process"
        );
        tokio::select! {
            () = tokio::time::sleep(RESTART_DELAY) => {}
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }
    terminal_mgr.kill_all().await;
}

#[allow(clippy::too_many_lines)]
async fn run_once(
    command: &str,
    args: &[String],
    cwd: Option<&PathBuf>,
    stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>,
    shutdown_rx: &mut watch::Receiver<bool>,
    terminal_mgr: &TerminalManager,
    st: &SupervisorState,
) -> Result<()> {
    let mut cmd = Command::new(command);
    cmd.args(args)
        .env_remove("REDSTART_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn ACP command `{command}`"))?;

    let pid = child.id();
    info!(?pid, command, ?args, "Spawned persistent ACP agent process");

    let mut child_stdin = child
        .stdin
        .take()
        .context("ACP child process stdin not piped")?;
    let child_stdout = child
        .stdout
        .take()
        .context("ACP child process stdout not piped")?;
    let child_stderr = child
        .stderr
        .take()
        .context("ACP child process stderr not piped")?;

    st.running.store(true, Ordering::Relaxed);

    let mut stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stderr);
        let mut buf = Vec::new();
        while let Ok(Some(line)) =
            read_bounded_line_lossy(&mut reader, &mut buf, MAX_AGENT_STDERR_LINE_BYTES).await
        {
            if !line.trim().is_empty() {
                warn!(target: "acp_stderr", "{line}");
            }
        }
    });

    let out_st = st.clone();
    let stdout_term_mgr = terminal_mgr.clone();
    let mut stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stdout);
        let mut buf = Vec::new();
        while let Ok(Some(line)) =
            read_bounded_line_lossy(&mut reader, &mut buf, MAX_AGENT_STDOUT_LINE_BYTES).await
        {
            if line.trim().is_empty() {
                continue;
            }
            if TerminalManager::is_terminal_request(&line) {
                let mgr = stdout_term_mgr.clone();
                let tx = out_st.stdin_tx.clone();
                tokio::spawn(async move {
                    if let Some(term_reply) = mgr.try_handle_agent_request(&line).await {
                        let _ = tx.send(term_reply).await;
                    }
                });
                continue;
            }
            if let Some(unsupported_reply) = try_handle_unsupported_agent_request(&line) {
                let tx = out_st.stdin_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(unsupported_reply).await;
                });
                continue;
            }
            let OutboundAction::Forward(line) = normalize_outbound_frame(line) else {
                continue;
            };
            let is_loading_update = is_loading_session_update(&line, &out_st.active_turns);
            let (line, sidecar_opt) = match out_st
                .canonical
                .process_stdout_line(line, is_loading_update.is_some())
            {
                CanonicalStdoutAction::Forward(norm) => (norm, None),
                CanonicalStdoutAction::ForwardWithSidecar(norm, sidecar) => (norm, Some(sidecar)),
                CanonicalStdoutAction::RetryStdin(retry_req) => {
                    let retry_st = out_st.clone();
                    let expected_gen = *out_st.child_gen_tx.borrow();
                    tokio::spawn(async move {
                        retry_st.commit_retry_stdin(expected_gen, retry_req).await;
                    });
                    continue;
                }
                CanonicalStdoutAction::Drop => continue,
            };
            out_st.init_cache.observe_stdout_line(&line);
            out_st.live_empty.observe_stdout_line(&line);
            let (finished_session_id, loading_session_id) =
                out_st.active_turns.observe_stdout_line(&line);
            let is_loading = is_loading_update.is_some() || loading_session_id.is_some();
            out_st.interactive.observe_stdout_line(&line, is_loading);
            let resolved_loading_sid = loading_session_id.or(is_loading_update);
            if let Some(sidecar) = sidecar_opt
                && !is_loading
            {
                let seq = out_st.replay_ring.record_if_session_update(&sidecar);
                let _ = out_st.stdout_tx.send(OutboundFrame {
                    seq,
                    line: sidecar,
                    finished_session_id: None,
                    is_loading: false,
                    loading_session_id: None,
                });
            }
            // Enqueue outbound indexing BEFORE recording replay_seq and resolving internal RPC
            // waiters so `replay_seq <= indexed` always holds. Turn completions were already
            // enqueued atomically as compact `TurnFinished` events inside `observe_stdout_line`.
            if crate::indexer::should_index_outbound(&line, false, is_loading) {
                emit_index(
                    &out_st.indexer_tx,
                    crate::indexer::IndexEvent::Outbound {
                        line: line.clone(),
                        finished_session_id: None,
                        is_loading,
                    },
                );
            }
            let seq = (!is_loading)
                .then(|| out_st.replay_ring.record_if_session_update(&line))
                .flatten();
            // Resolve any internal host RPC waiter directly before broadcast (immune to lag).
            out_st.pending_rpcs.try_resolve(&line);
            let _ = out_st.stdout_tx.send(OutboundFrame {
                seq,
                line,
                finished_session_id,
                is_loading,
                loading_session_id: resolved_loading_sid,
            });
        }
    });

    // Dedicated stdin writer task prevents a full child stdin pipe from blocking `child.wait()`
    // or `shutdown_rx.changed()` in the supervisor loop below.
    let writer_rx = Arc::clone(stdin_rx);
    let (writer_err_tx, mut writer_err_rx) = oneshot::channel::<Result<()>>();
    let stdin_task = tokio::spawn(async move {
        let mut rx = writer_rx.lock().await;
        let outcome = loop {
            let Some(line) = rx.recv().await else {
                break Ok(());
            };
            if let Err(err) = child_stdin.write_all(line.as_bytes()).await {
                break Err(anyhow!("failed writing to ACP stdin: {err}"));
            }
            if let Err(err) = child_stdin.write_all(b"\n").await {
                break Err(anyhow!("failed writing newline to ACP stdin: {err}"));
            }
            if let Err(err) = child_stdin.flush().await {
                break Err(anyhow!("failed flushing ACP stdin: {err}"));
            }
        };
        let _ = writer_err_tx.send(outcome);
    });

    let result = tokio::select! {
        writer_res = &mut writer_err_rx => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            writer_res.unwrap_or(Ok(()))
        }
        status = child.wait() => {
            match status {
                Ok(exit) if exit.success() => Ok(()),
                Ok(exit) => Err(anyhow!("ACP child exited with status {exit}")),
                Err(err) => Err(anyhow!("error waiting for ACP child: {err}")),
            }
        }
        changed = shutdown_rx.changed() => {
            if changed.is_err() || *shutdown_rx.borrow() {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
            Ok(())
        }
    };

    stdin_task.abort();
    // Briefly wait for stdout/stderr readers to drain any final responses or crash logs.
    if tokio::time::timeout(STREAM_DRAIN_TIMEOUT, &mut stdout_task)
        .await
        .is_err()
    {
        stdout_task.abort();
    }
    if tokio::time::timeout(STREAM_DRAIN_TIMEOUT, &mut stderr_task)
        .await
        .is_err()
    {
        stderr_task.abort();
    }
    result
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
