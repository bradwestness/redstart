use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use tokio::sync::{
    Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, broadcast, mpsc, oneshot, watch,
};

use crate::agent_auto_close::{AutoCloseCoordinator, AutoCloseRunningGuard};
pub use crate::agent_auto_close::{BgSessionCreateGuard, SessionOpenGuard};
use crate::agent_canonical::CanonicalSessionTracker;
use crate::agent_interactive::AgentInteractiveTracker;
use crate::agent_rpc_waiter::{PendingRpcMap, PreemptKind, PreemptRx, SessionPreemptTracker};
use crate::agent_state::{EventRingBuffer, InitAttempt, InitCache, LiveEmptySessionCache};
#[cfg(test)]
pub(crate) use crate::agent_supervisor::SupervisorState;
use crate::agent_supervisor::{SpawnTarget, SupervisorState as SupState, supervise_agent};
pub(crate) use crate::agent_turn_coord::ActiveSteerAttempt;
use crate::agent_turn_coord::ActiveTurnTracker;
pub use crate::agent_turn_coord::{ActiveTurnInfo, SteerTransitionGuard};
use crate::indexer_queue::{IndexerSlot, emit_index};

const STDIN_QUEUE_CAPACITY: usize = 256;
const BROADCAST_CAPACITY: usize = 4096;
const MAX_CONCURRENT_CLIENT_PROMPTS: usize = 64;
const AUTO_CLOSE_MAX_PASSES: usize = 8;
const AUTO_CLOSE_MAX_PER_PASS: usize = 32;
const AUTO_CLOSE_RPC_TIMEOUT: Duration = Duration::from_secs(3);
static AUTO_CLOSE_SEQ: AtomicU64 = AtomicU64::new(1);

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
    restart_tx: watch::Sender<u64>,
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
    auto_close: AutoCloseCoordinator,
    last_restart: Arc<Mutex<Option<Instant>>>,
}

/// RAII guard cancelling a coalesced `initialize` reservation if dropped before completion.
pub(crate) struct PendingInitGuard<'a> {
    agent: &'a AgentHandle,
    init_id: String,
    armed: bool,
}

impl PendingInitGuard<'_> {
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingInitGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.agent.cancel_pending_init(&self.init_id);
        }
    }
}

impl AgentHandle {
    /// Spawns the supervisor task managing the persistent ACP subprocess.
    #[must_use]
    pub fn spawn(command: String, args: Vec<String>, cwd: Option<PathBuf>) -> Self {
        Self::spawn_with_id(None, command, args, cwd)
    }

    /// Spawns the supervisor task tagged with `agent_id` so per-agent `agent.<id>.env` overrides
    /// and diagnostics apply automatically on every spawn/restart.
    #[must_use]
    fn build_handle_parts(
        agent_id: Option<String>,
        command_key: &str,
        cwd: Option<&std::path::Path>,
    ) -> (
        Self,
        SupState,
        mpsc::Receiver<String>,
        watch::Receiver<bool>,
        watch::Receiver<u64>,
    ) {
        let (stdin_tx, stdin_rx) = mpsc::channel::<String>(STDIN_QUEUE_CAPACITY);
        let (stdout_tx, _) = broadcast::channel::<OutboundFrame>(BROADCAST_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (restart_tx, restart_rx) = watch::channel(0u64);
        let (child_gen_tx, _) = watch::channel(0u64);
        let running = Arc::new(AtomicBool::new(false));
        let init_cache = InitCache::default();
        let live_empty = LiveEmptySessionCache::default();
        let canonical = CanonicalSessionTracker::new(command_key, cwd);
        let replay_ring = EventRingBuffer::default();
        let indexer_tx: IndexerSlot = Arc::new(Mutex::new(None));
        let interactive = AgentInteractiveTracker::default();
        let active_turns =
            ActiveTurnTracker::with_deps(Arc::clone(&indexer_tx), interactive.clone());
        let pending_rpcs = PendingRpcMap::default();
        let preempt = SessionPreemptTracker::default();
        let client_prompt_permits = Arc::new(Semaphore::new(MAX_CONCURRENT_CLIENT_PROMPTS));
        let auto_close = AutoCloseCoordinator::default();
        let sup_state = SupState {
            agent_id,
            auto_auth_done_gen: Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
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
            auto_close: auto_close.clone(),
        };
        let handle = Self {
            stdin_tx,
            stdout_tx,
            running,
            shutdown_tx,
            restart_tx,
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
            auto_close,
            last_restart: Arc::new(Mutex::new(None)),
        };
        (handle, sup_state, stdin_rx, shutdown_rx, restart_rx)
    }

    #[must_use]
    pub fn spawn_with_id(
        agent_id: Option<String>,
        command: String,
        args: Vec<String>,
        cwd: Option<PathBuf>,
    ) -> Self {
        let (handle, sup_state, stdin_rx, shutdown_rx, restart_rx) =
            Self::build_handle_parts(agent_id.clone(), &command, cwd.as_deref());
        tokio::spawn(supervise_agent(
            SpawnTarget {
                agent_id,
                command,
                args,
                cwd,
            },
            Arc::new(AsyncMutex::new(stdin_rx)),
            shutdown_rx,
            restart_rx,
            sup_state,
        ));
        handle
    }

    /// Spawns a persistent remote-agent handle backed by an outbound multiplexed Tailscale
    /// WebSocket tunnel to a trusted sibling Redstart host.
    #[must_use]
    pub fn spawn_remote_tunnel(spec: crate::remote_agent_catalog::RemoteAgentSpec) -> Self {
        let (handle, sup_state, stdin_rx, shutdown_rx, restart_rx) = Self::build_handle_parts(
            Some(spec.id.clone()),
            &spec.remote_agent_id,
            Some(&spec.default_cwd),
        );
        tokio::spawn(crate::remote_tunnel_client::supervise_remote_tunnel(
            spec,
            Arc::new(AsyncMutex::new(stdin_rx)),
            shutdown_rx,
            restart_rx,
            sup_state,
        ));
        handle
    }

    /// Returns a cached `initialize` JSON-RPC reply matching `line`'s request ID if available.
    #[must_use]
    pub(crate) fn cached_initialize_reply(&self, line: &str) -> Option<String> {
        self.init_cache.try_handle_initialize(line)
    }

    /// Returns the raw cached `initialize` result payload if available.
    #[must_use]
    pub(crate) fn cached_initialize_value(&self) -> Option<Value> {
        self.init_cache.cached_result_value()
    }

    /// Attaches the server's sequential SQLite indexer to this agent handle.
    pub fn attach_indexer(&self, tx: crate::indexer::IndexerHandle) {
        *self
            .indexer_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
    }

    /// Attaches the server's per-session MCP correlation token store to this agent handle.
    pub fn attach_ctx_tokens(
        &self,
        agent_id: String,
        store: crate::mcp_context_tokens::McpContextTokenStore,
    ) {
        self.canonical.attach_ctx_tokens(agent_id, store);
    }

    /// Temporarily binds a durable-run RPC ID prefix to an issued `/mcp/ctx/<token>` URL.
    #[must_use]
    pub(crate) fn bind_rpc_prefix_ctx_token(
        &self,
        prefix: &str,
        token: &str,
    ) -> crate::mcp_context_tokens::RpcPrefixCtxTokenGuard {
        self.canonical.bind_rpc_prefix_ctx_token(prefix, token)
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
    /// Returns a cancellation-safe RAII guard for a coalesced `initialize` reservation.
    pub(crate) fn guard_pending_init(&self, init_id: String) -> PendingInitGuard<'_> {
        PendingInitGuard {
            agent: self,
            init_id,
            armed: true,
        }
    }

    pub async fn call_internal_rpc(
        &self,
        req_id: &str,
        line: String,
        timeout: Duration,
    ) -> Result<Value> {
        struct PendingRpcCleanup<'a> {
            pending: &'a PendingRpcMap,
            req_id: String,
            armed: bool,
        }
        impl Drop for PendingRpcCleanup<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.pending.remove(&self.req_id);
                }
            }
        }
        let rx = self.pending_rpcs.register(req_id);
        let mut cleanup = PendingRpcCleanup {
            pending: &self.pending_rpcs,
            req_id: req_id.to_owned(),
            armed: true,
        };
        self.send_line(line).await?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(val)) => {
                cleanup.armed = false;
                Ok(val)
            }
            Ok(Err(_)) => {
                cleanup.armed = false;
                Err(anyhow!("agent child process restarted"))
            }
            Err(_) => Err(anyhow!("timed out waiting for internal RPC reply")),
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
    pub fn preempt_and_subscribe(&self, session_id: &str) -> (u64, PreemptRx) {
        self.preempt.preempt_and_subscribe(session_id)
    }

    /// Atomically bumps the preemption generation with `PreemptKind::Steer` and subscribes.
    #[must_use]
    pub fn preempt_and_subscribe_steer(&self, session_id: &str) -> (u64, PreemptRx) {
        self.preempt
            .preempt_and_subscribe_with_kind(session_id, PreemptKind::Steer)
    }

    /// Subscribes to preemption generation updates for `session_id`.
    #[must_use]
    pub fn subscribe_preempt(&self, session_id: &str) -> (u64, PreemptRx) {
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
        preempt_rx: &mut PreemptRx,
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

    /// Returns whether this agent scopes `session/list` per workspace directory (`qwen`, `opencode`).
    #[must_use]
    pub fn is_per_cwd_lister(&self) -> bool {
        self.canonical.is_per_cwd_lister()
    }

    /// Snapshots `(default_cwd, known_cwds)` without holding locks across filesystem syscalls.
    #[must_use]
    pub fn snapshot_fanout_cwds(&self) -> Option<(Option<String>, Vec<String>)> {
        self.canonical.snapshot_fanout_cwds()
    }

    /// Records `(sessionId, cwd)` pairs from host-side disk session catalogs into `SessionCwdCache`.
    pub fn observe_session_list_entries(&self, entries: &[Value]) {
        self.canonical.observe_session_list_entries(entries);
    }

    /// Returns `(req_id, extra_cwds)` when an inbound `session/list {}` should be fanned out
    /// across known workspaces for per-`cwd` agents (e.g. `qwen`, `opencode`).
    #[must_use]
    pub fn plan_session_list_fanout(
        &self,
        line: &str,
        extra_hints: &[String],
    ) -> Option<(Value, Vec<String>)> {
        self.canonical.plan_session_list_fanout(line, extra_hints)
    }
    /// Returns the authoritative `cwd` reported by this agent for `session_id`, if known.
    #[must_use]
    pub fn session_cwd(&self, session_id: &str) -> Option<String> {
        self.canonical.session_cwd(session_id)
    }

    /// Returns unique known session/workspace `cwd`s tracked by this agent (most recent first).
    #[must_use]
    pub fn all_session_cwds(&self, limit: usize) -> Vec<String> {
        self.canonical.all_session_cwds(limit)
    }

    /// Rewrites `params.cwd` on inbound ACP session RPCs using authoritative per-session `cwd`s
    /// for `session/load`/`resume`/`fork` and self-healing deleted directories on `session/new`.
    #[must_use]
    pub fn rewrite_session_cwd(&self, line: String) -> String {
        self.canonical.rewrite_session_cwd(line)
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
        if self.active_turns.has_active_turn(session_id) {
            return Ok(false);
        }
        let permit = self
            .stdin_tx
            .reserve()
            .await
            .map_err(|_| anyhow!("ACP agent supervisor channel closed"))?;
        let line = self.canonical.rewrite_session_cwd(line);
        let mut cancelled_steer = None;
        let committed = self.active_turns.try_commit_load_if_idle(
            session_id,
            Value::String(req_id.to_owned()),
            || {
                let line = self.canonical.rewrite_inbound_phase2(line);
                self.live_empty.observe_stdin_line(&line);
                cancelled_steer = self.canonical.observe_stdin_line_returning(&line);
                self.interactive.observe_stdin_line(&line);
                permit.send(line);
            },
        );
        self.settle_cancelled_steer(cancelled_steer);
        Ok(committed)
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
                self.emit_inbound_session_agent(&ev);
                emit_index(&self.indexer_tx, ev);
            }
            let line = self.canonical.rewrite_session_cwd(line);
            let line = self.canonical.rewrite_inbound_phase2(line);
            self.live_empty.observe_stdin_line(&line);
            evicted_steer = self
                .canonical
                .observe_stdin_line_with_steer(&line, steer_ctx.take());
            self.interactive.observe_stdin_line(&line);
            self.active_turns
                .observe_stdin_and_commit(line, |l| permit.send(l));
        });
        self.settle_cancelled_steer(evicted_steer);
        drop(steer_ctx);
        if sent {
            Ok(())
        } else {
            Err(PromptSendError::Preempted)
        }
    }

    fn emit_inbound_session_agent(&self, ev: &crate::indexer::IndexEvent) {
        match ev {
            crate::indexer::IndexEvent::InboundPrompt { session_id, .. }
            | crate::indexer::IndexEvent::InboundCancel { session_id } => {
                self.interactive
                    .emit_session_agent(&self.indexer_tx, session_id);
            }
            _ => {}
        }
    }

    fn settle_cancelled_steer(
        &self,
        cancelled: Option<crate::agent_stream_state::CancelledAsyncSteer>,
    ) {
        if let Some(parked) = cancelled {
            parked.settle(&self.pending_rpcs, |line| {
                self.broadcast_synthetic_frame(line);
            });
        }
    }

    fn commit_stdin_permit(&self, permit: mpsc::Permit<'_, String>, line: String) {
        // Index original user prompts BEFORE Phase 2 rewriting so synthetic `/compact` turns and
        // `[System instruction: ...]` prefixes never pollute SQLite/FTS5 chat history.
        if let Some(ev) = crate::indexer::IndexEvent::from_inbound_line(&line) {
            self.emit_inbound_session_agent(&ev);
            emit_index(&self.indexer_tx, ev);
        }
        let line = self.canonical.rewrite_session_cwd(line);
        let line = self.canonical.rewrite_inbound_phase2(line);
        self.live_empty.observe_stdin_line(&line);
        let cancelled_steer = self.canonical.observe_stdin_line_returning(&line);
        self.interactive.observe_stdin_line(&line);
        self.active_turns
            .observe_stdin_and_commit(line, |l| permit.send(l));
        self.settle_cancelled_steer(cancelled_steer);
    }

    /// Subscribes to JSON-RPC frames emitted by the ACP child process's stdout.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<OutboundFrame> {
        self.stdout_tx.subscribe()
    }

    /// Returns whether the underlying ACP child process is currently running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Waits up to `timeout` for the supervised ACP child process to finish spawning/restarting
    /// and enter the running state.
    pub async fn wait_until_running(&self, timeout: std::time::Duration) -> bool {
        if self.is_running() {
            return true;
        }
        let deadline = tokio::time::Instant::now() + timeout;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            if self.is_running() {
                return true;
            }
        }
        self.is_running()
    }

    /// Returns whether the live ACP child advertised `sessionCapabilities.close`.
    #[must_use]
    pub fn supports_session_close(&self) -> bool {
        self.canonical.supports_session_close()
    }

    /// Pins `session_id` across `/open` so auto-close sweeps cannot close it mid-open.
    #[must_use]
    pub fn begin_session_open(&self, session_id: &str) -> SessionOpenGuard {
        self.auto_close
            .begin_session_open(Some(self.clone()), session_id)
    }

    /// Protects a newly created user session (`session/new`, `/create`, `/handoff`) from auto-close.
    pub fn note_user_session_created(&self, session_id: &str) {
        self.auto_close.note_session_created(session_id);
    }

    /// Pins a background `session/new` RPC ID until `ActiveTurnTracker` acquires its reservation.
    #[must_use]
    pub fn begin_bg_session_create(&self, req_id: &str) -> BgSessionCreateGuard {
        self.auto_close
            .begin_bg_session_create(Some(self.clone()), req_id)
    }

    /// Releases an open pin and schedules a single-flight auto-close sweep.
    pub fn finish_session_open(
        &self,
        guard: SessionOpenGuard,
        should_sweep: bool,
        db: Option<crate::db::ServerDb>,
    ) {
        let can_sweep = self.supports_session_close() && self.is_running();
        if let Some(running) =
            self.auto_close
                .finish_session_open(guard, should_sweep, can_sweep, db)
        {
            self.spawn_auto_close_sweep(running);
        }
    }

    pub(crate) fn trigger_auto_close_sweep_if_kept(&self) {
        if !self.supports_session_close() || !self.is_running() {
            return;
        }
        if let Some(running) = self.auto_close.request_resweep_current() {
            self.spawn_auto_close_sweep(running);
        }
    }

    /// Schedules a single-flight `session/close` sweep for idle sessions other than `keep_session_id`.
    pub fn schedule_close_idle_sessions(
        &self,
        keep_session_id: &str,
        db: Option<crate::db::ServerDb>,
    ) {
        if !self.supports_session_close() || !self.is_running() {
            return;
        }
        if let Some(running) = self.auto_close.request_sweep(keep_session_id, db) {
            self.spawn_auto_close_sweep(running);
        }
    }

    fn spawn_auto_close_sweep(&self, running: AutoCloseRunningGuard) {
        let agent = self.clone();
        tokio::spawn(async move {
            agent.run_auto_close_sweep(running).await;
        });
    }

    async fn run_auto_close_sweep(&self, mut running: AutoCloseRunningGuard) {
        let Some(mut pass_state) = self.auto_close.snapshot_for_pass() else {
            return;
        };
        for _ in 0..AUTO_CLOSE_MAX_PASSES {
            let (keep_sid, handled_seq, db) = pass_state;
            if self.supports_session_close() && self.is_running() {
                let start_gen = *self.child_generation().borrow();
                let start_turn_gen = self.active_turns.current_reset_gen();
                let candidates = self.interactive.loaded_sessions_except(&keep_sid);
                if !candidates.is_empty() {
                    let queued: HashSet<String> = match db.as_ref() {
                        Some(d) => crate::prompt_queue_store::list_queued_session_ids(d.pool())
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .collect(),
                        None => HashSet::new(),
                    };
                    for sid in candidates.into_iter().take(AUTO_CLOSE_MAX_PER_PASS) {
                        if !self.is_running() || *self.child_generation().borrow() != start_gen {
                            break;
                        }
                        if queued.contains(&sid) || self.auto_close.is_protected(&sid) {
                            continue;
                        }
                        let _ = self.close_session_if_idle(start_turn_gen, &sid, None).await;
                    }
                }
            }
            let Some(next) = running.try_finish_or_next(handled_seq) else {
                return;
            };
            pass_state = next;
        }
    }

    /// Evicts an idle parked durable-run session from ACP agent RAM via `session/close`
    /// unless it is currently active or pinned by an open UI client.
    pub(crate) async fn try_hibernate_parked_session(
        &self,
        session_id: &str,
        has_connected_clients: bool,
    ) -> bool {
        if !self.is_running()
            || !self.supports_session_close()
            || self.is_session_live(session_id)
            || !self
                .auto_close
                .try_authorize_hibernation(session_id, has_connected_clients, false)
        {
            return false;
        }
        let expected_turn_gen = self.active_turns.current_reset_gen();
        self.close_session_if_idle(expected_turn_gen, session_id, Some(has_connected_clients))
            .await
    }

    async fn close_session_if_idle(
        &self,
        expected_turn_gen: u64,
        session_id: &str,
        hibernation_clients: Option<bool>,
    ) -> bool {
        let Ok(Ok(permit)) =
            tokio::time::timeout(AUTO_CLOSE_RPC_TIMEOUT, self.stdin_tx.reserve()).await
        else {
            return false;
        };
        let seq = AUTO_CLOSE_SEQ.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("rs-autoclose-{seq}");
        let close_req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/close",
            "params": { "sessionId": session_id }
        })
        .to_string();
        let rpc_rx = self.register_internal_rpc(&req_id);
        let mut cancelled_steer = None;
        let committed =
            self.active_turns
                .try_commit_close_if_idle(expected_turn_gen, session_id, || {
                    let allowed = match hibernation_clients {
                        Some(has_clients) => {
                            self.auto_close
                                .try_authorize_hibernation(session_id, has_clients, true)
                        }
                        None => !self.auto_close.is_protected(session_id),
                    };
                    if !allowed {
                        return false;
                    }
                    self.live_empty.observe_stdin_line(&close_req);
                    cancelled_steer = self.canonical.observe_stdin_line_returning(&close_req);
                    self.interactive.observe_stdin_line(&close_req);
                    permit.send(close_req);
                    true
                });
        self.settle_cancelled_steer(cancelled_steer);
        if !committed {
            self.remove_internal_rpc(&req_id);
            return false;
        }
        let _ = tokio::time::timeout(AUTO_CLOSE_RPC_TIMEOUT, rpc_rx).await;
        self.remove_internal_rpc(&req_id);
        true
    }

    /// Signals the supervisor to terminate the current ACP child process and immediately respawn
    /// it (reloading `agent.env` / `agent.<id>.env` without restarting `redstart-server`).
    pub fn restart(&self) {
        let next = self.restart_tx.borrow().wrapping_add(1);
        self.restart_tx.send_replace(next);
    }

    /// Triggers [`Self::restart`] if at least `cooldown` has elapsed since the previous restart;
    /// otherwise returns the remaining cooldown duration.
    ///
    /// # Errors
    /// Returns `Err(remaining)` when a restart was already requested within `cooldown`.
    pub fn try_restart_with_cooldown(
        &self,
        cooldown: Duration,
    ) -> std::result::Result<(), Duration> {
        let now = Instant::now();
        {
            let mut slot = self
                .last_restart
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(prev) = *slot {
                let elapsed = now.saturating_duration_since(prev);
                if elapsed < cooldown {
                    return Err(cooldown.saturating_sub(elapsed));
                }
            }
            *slot = Some(now);
        }
        self.restart();
        Ok(())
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

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
