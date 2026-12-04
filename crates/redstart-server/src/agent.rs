use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, oneshot, watch};
use tracing::{debug, error, info, warn};

use crate::terminal::TerminalManager;

const STDIN_QUEUE_CAPACITY: usize = 256;
const BROADCAST_CAPACITY: usize = 512;
const REPLAY_RING_CAPACITY: usize = 512;
const REPLAY_RING_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_INIT_PENDING_IDS: usize = 32;
const MAX_AGENT_STDOUT_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_AGENT_STDERR_LINE_BYTES: usize = 64 * 1024;
const STREAM_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
const RESTART_DELAY: Duration = Duration::from_secs(2);

/// An outbound JSON-RPC line emitted by an ACP agent, tagged with its replay sequence ID
/// when it is a `session/update` notification.
#[derive(Clone, Debug)]
pub struct OutboundFrame {
    pub seq: Option<u64>,
    pub line: String,
    pub finished_session_id: Option<String>,
}

#[derive(Default)]
struct RingState {
    next_seq: u64,
    total_bytes: usize,
    events: VecDeque<(u64, String)>,
}

/// Bounded ring buffer storing recent `session/update` notifications keyed by monotonic sequence ID
/// so reconnecting mobile clients can catch up without losing streamed output.
#[derive(Clone, Default)]
struct EventRingBuffer {
    inner: Arc<Mutex<RingState>>,
}

impl EventRingBuffer {
    fn record_if_session_update(&self, line: &str) -> Option<u64> {
        if !line.contains("\"session/update\"") {
            return None;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        if val.get("method").and_then(Value::as_str) != Some("session/update") {
            return None;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.next_seq += 1;
        let seq = guard.next_seq;
        // Skip storing individual frames larger than the ring byte cap, but keep monotonic seq.
        if line.len() <= REPLAY_RING_MAX_BYTES {
            while guard.events.len() >= REPLAY_RING_CAPACITY
                || guard.total_bytes.saturating_add(line.len()) > REPLAY_RING_MAX_BYTES
            {
                let Some((_, evicted)) = guard.events.pop_front() else {
                    break;
                };
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.len());
            }
            guard.total_bytes = guard.total_bytes.saturating_add(line.len());
            guard.events.push_back((seq, line.to_owned()));
        }
        Some(seq)
    }

    fn replay_since(&self, after_seq: u64) -> Vec<(u64, String)> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .events
            .iter()
            .filter(|(seq, _)| *seq > after_seq)
            .cloned()
            .collect()
    }

    fn latest_seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_seq
    }
}

#[derive(Default)]
struct InitState {
    cached_result: Option<Value>,
    pending_ids: Vec<Value>,
}

/// Caches the ACP `initialize` result for the lifetime of a single agent child process
/// so stricter ACP agents that only accept `initialize` once per process still work
/// seamlessly across client reconnects and multiple clients.
#[derive(Clone, Default)]
struct InitCache {
    inner: Arc<Mutex<InitState>>,
}

impl InitCache {
    /// Checks an inbound JSON-RPC line from a client.
    ///
    /// If it is an `initialize` request and a cached result is already available, returns a
    /// synthesized JSON-RPC response matching the client's `id` so the request is NOT forwarded
    /// to the underlying child process. Otherwise records the request `id` if it is an
    /// `initialize` call and returns `None` so the caller forwards it normally.
    fn try_handle_initialize(&self, line: &str) -> Option<String> {
        if !line.contains("\"initialize\"") {
            return None;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        if value.get("method").and_then(Value::as_str) != Some("initialize") {
            return None;
        }
        let id = value.get("id")?.clone();
        if id.is_null() {
            return None;
        }

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(result) = &guard.cached_result {
            debug!(?id, "Serving cached ACP initialize response");
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result,
                })
                .to_string(),
            );
        }

        if guard.pending_ids.len() >= MAX_INIT_PENDING_IDS {
            guard.pending_ids.remove(0);
        }
        guard.pending_ids.push(id);
        None
    }

    /// Inspects an outbound JSON-RPC line from the agent process and caches the `initialize`
    /// result once the pending `initialize` request succeeds.
    fn observe_stdout_line(&self, line: &str) {
        {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.cached_result.is_some() || guard.pending_ids.is_empty() {
                return;
            }
        }

        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if value.get("method").is_some() {
            return;
        }
        let Some(id) = value.get("id") else {
            return;
        };

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.cached_result.is_some() {
            return;
        }
        let Some(pos) = guard.pending_ids.iter().position(|pending| pending == id) else {
            return;
        };

        if let Some(result) = value.get("result") {
            // Verify this response actually looks like an ACP `initialize` result so a
            // cross-client ID collision (e.g. another client's `session/list` with `id: 1`)
            // cannot poison `InitCache`.
            let looks_like_init = result.as_object().is_some_and(|obj| {
                obj.contains_key("protocolVersion")
                    || obj.contains_key("agentInfo")
                    || obj.contains_key("agentCapabilities")
                    || obj.contains_key("authMethods")
            });
            if looks_like_init {
                guard.cached_result = Some(result.clone());
                guard.pending_ids.clear();
                info!("Cached ACP initialize result for current agent process");
            }
        } else if value.get("error").is_some_and(|e| !e.is_null()) {
            guard.pending_ids.remove(pos);
        }
    }

    /// Clears the cached `initialize` result when the agent child process exits or restarts.
    fn reset(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_result = None;
        guard.pending_ids.clear();
    }
}

/// Snapshot of an in-flight ACP prompt turn tracked on the server so reconnecting Web/Mobile
/// clients immediately recover live working/thinking status after refresh or backgrounding.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActiveTurnInfo {
    pub session_id: String,
    pub label: String,
    pub started_at: u64,
}

#[derive(Debug, Clone)]
struct ActiveTurnEntry {
    prompt_ids: Vec<Value>,
    label: String,
    started_at: u64,
}

#[derive(Clone, Default)]
struct ActiveTurnTracker {
    inner: Arc<Mutex<HashMap<String, ActiveTurnEntry>>>,
    loading_sessions: Arc<Mutex<HashMap<String, Vec<Value>>>>,
}

impl ActiveTurnTracker {
    fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn observe_stdin_line(&self, line: &str) {
        if !line.contains("\"session/prompt\"")
            && !line.contains("\"session/cancel\"")
            && !line.contains("\"session/load\"")
        {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(session_id) = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return;
        };

        if method == "session/load" {
            let id = value.get("id").cloned().unwrap_or(Value::Null);
            let mut loads = self
                .loading_sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let ids = loads.entry(session_id.to_owned()).or_default();
            if !id.is_null() && !ids.contains(&id) {
                ids.push(id);
            }
            return;
        }

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match method {
            "session/prompt" => {
                let id = value.get("id").cloned().unwrap_or(Value::Null);
                let entry = guard
                    .entry(session_id.to_owned())
                    .or_insert_with(|| ActiveTurnEntry {
                        prompt_ids: Vec::new(),
                        label: "Thinking…".to_owned(),
                        started_at: Self::now_secs(),
                    });
                if !id.is_null() && !entry.prompt_ids.contains(&id) {
                    entry.prompt_ids.push(id);
                }
                "Thinking…".clone_into(&mut entry.label);
            }
            "session/cancel" => {
                if let Some(entry) = guard.get_mut(session_id) {
                    "Stopping…".clone_into(&mut entry.label);
                }
            }
            _ => {}
        }
    }

    fn observe_stdout_notification(&self, method: &str, value: &Value) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match method {
            "session/update" => {
                let Some(params) = value.get("params") else {
                    return;
                };
                let Some(sid) = params.get("sessionId").and_then(Value::as_str) else {
                    return;
                };
                let Some(entry) = guard.get_mut(sid) else {
                    return;
                };
                let Some(update) = params.get("update") else {
                    return;
                };
                let kind = update
                    .get("sessionUpdate")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match kind {
                    "agent_thought_chunk" => "Thinking…".clone_into(&mut entry.label),
                    "agent_message_chunk" => "Responding…".clone_into(&mut entry.label),
                    "tool_call" | "tool_call_update" => {
                        let status = update
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("in_progress");
                        if matches!(status, "completed" | "failed" | "error") {
                            "Working…".clone_into(&mut entry.label);
                        } else {
                            let title = update
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("tool");
                            let short: String = title.chars().take(32).collect();
                            entry.label = format!("Running {short}…");
                        }
                    }
                    _ => {}
                }
            }
            "session/request_permission" => {
                if let Some(sid) = value
                    .get("params")
                    .and_then(|p| p.get("sessionId"))
                    .and_then(Value::as_str)
                    && let Some(entry) = guard.get_mut(sid)
                {
                    "Waiting for input…".clone_into(&mut entry.label);
                }
            }
            _ => {}
        }
    }

    fn observe_stdout_line(&self, line: &str) -> Option<String> {
        let has_active = !self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        let has_loading = !self
            .loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        if !has_active && !has_loading {
            return None;
        }
        let value: Value = serde_json::from_str(line).ok()?;
        if value.get("method").is_none()
            && let Some(resp_id) = value.get("id")
            && has_loading
        {
            let mut loads = self
                .loading_sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            loads.retain(|_, ids| {
                ids.retain(|id| id != resp_id);
                !ids.is_empty()
            });
        }
        if !has_active {
            return None;
        }
        if let Some(method) = value.get("method").and_then(Value::as_str) {
            self.observe_stdout_notification(method, &value);
            return None;
        }
        // JSON-RPC response: check if it resolves a tracked `session/prompt` request.
        let id = value.get("id");
        let has_stop_reason = value
            .get("result")
            .and_then(|r| r.get("stopReason"))
            .and_then(Value::as_str)
            .is_some();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut finished_sid: Option<String> = None;
        if let Some(resp_id) = id {
            guard.retain(|sid, entry| {
                if let Some(pos) = entry.prompt_ids.iter().position(|p| p == resp_id) {
                    finished_sid = Some(sid.clone());
                    entry.prompt_ids.remove(pos);
                    return !entry.prompt_ids.is_empty();
                }
                true
            });
        }
        if finished_sid.is_none() && has_stop_reason && guard.len() == 1 {
            finished_sid = guard.keys().next().cloned();
            guard.clear();
        }
        finished_sid
    }

    fn snapshot(&self) -> Vec<ActiveTurnInfo> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .iter()
            .map(|(session_id, entry)| ActiveTurnInfo {
                session_id: session_id.clone(),
                label: entry.label.clone(),
                started_at: entry.started_at,
            })
            .collect()
    }

    fn is_loading_session(&self, session_id: &str) -> bool {
        self.loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id)
    }

    fn has_active_turn(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id)
    }

    /// Prevents `session/load` from being forwarded to an ACP subprocess while that session
    /// already has an in-flight `session/prompt` turn (some ACP agents such as `agy acp`
    /// treat `session/load` on an active session as a force-cancel/reset). Returns a synthetic
    /// JSON-RPC success response so clients can hydrate from cached/persisted history without
    /// interrupting the running turn.
    fn try_handle_active_session_load(&self, line: &str) -> Option<String> {
        if !line.contains("\"session/load\"") {
            return None;
        }
        let value = serde_json::from_str::<Value>(line).ok()?;
        if value.get("method").and_then(Value::as_str) != Some("session/load") {
            return None;
        }
        let session_id = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        if !self.has_active_turn(session_id) {
            return None;
        }
        let id = value.get("id")?.clone();
        serde_json::to_string(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "_redstartActiveTurn": true }
        }))
        .ok()
    }

    fn reset(&self) {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

/// Handle to a supervised, persistent ACP stdio subprocess.
#[derive(Clone)]
pub struct AgentHandle {
    stdin_tx: mpsc::Sender<String>,
    stdout_tx: broadcast::Sender<OutboundFrame>,
    running: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
    init_cache: InitCache,
    replay_ring: EventRingBuffer,
    active_turns: ActiveTurnTracker,
}

impl AgentHandle {
    /// Spawns the supervisor task managing the persistent ACP subprocess.
    #[must_use]
    pub fn spawn(command: String, args: Vec<String>, cwd: Option<PathBuf>) -> Self {
        let (stdin_tx, stdin_rx) = mpsc::channel::<String>(STDIN_QUEUE_CAPACITY);
        let (stdout_tx, _) = broadcast::channel::<OutboundFrame>(BROADCAST_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let running = Arc::new(AtomicBool::new(false));
        let init_cache = InitCache::default();
        let replay_ring = EventRingBuffer::default();
        let active_turns = ActiveTurnTracker::default();

        let handle = Self {
            stdin_tx: stdin_tx.clone(),
            stdout_tx: stdout_tx.clone(),
            running: Arc::clone(&running),
            shutdown_tx,
            init_cache: init_cache.clone(),
            replay_ring: replay_ring.clone(),
            active_turns: active_turns.clone(),
        };

        tokio::spawn(supervise_agent(
            command,
            args,
            cwd,
            stdin_tx,
            Arc::new(AsyncMutex::new(stdin_rx)),
            stdout_tx,
            running,
            shutdown_rx,
            init_cache,
            replay_ring,
            active_turns,
        ));

        handle
    }

    /// Checks whether an inbound `initialize` request can be answered directly from cache.
    #[must_use]
    pub fn try_handle_initialize(&self, line: &str) -> Option<String> {
        self.init_cache.try_handle_initialize(line)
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

    /// Returns currently in-flight prompt turns for this agent process.
    #[must_use]
    pub fn active_turns(&self) -> Vec<ActiveTurnInfo> {
        self.active_turns.snapshot()
    }

    /// Returns whether `session_id` currently has an in-flight `session/load` replay.
    #[must_use]
    pub fn is_loading_session(&self, session_id: &str) -> bool {
        self.active_turns.is_loading_session(session_id)
    }

    /// Short-circuits `session/load` requests for sessions that currently have an active
    /// in-flight prompt turn so switching tabs/sessions never cancels running agent work.
    #[must_use]
    pub fn try_handle_active_session_load(&self, line: &str) -> Option<String> {
        self.active_turns.try_handle_active_session_load(line)
    }

    /// Sends a single NDJSON-safe JSON-RPC line to the ACP child process's stdin.
    pub async fn send_line(&self, line: String) -> Result<()> {
        if line.contains('\n') || line.contains('\r') {
            return Err(anyhow!(
                "refusing to write multi-line payload to NDJSON ACP stdin"
            ));
        }
        self.active_turns.observe_stdin_line(&line);
        self.stdin_tx
            .send(line)
            .await
            .map_err(|_| anyhow!("ACP agent supervisor channel closed"))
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

fn is_shutdown(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow() || rx.has_changed().is_err()
}

async fn drain_stale_stdin(stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>) {
    let mut rx = stdin_rx.lock().await;
    while rx.try_recv().is_ok() {}
}

#[allow(clippy::too_many_arguments)]
async fn supervise_agent(
    command: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    stdin_tx: mpsc::Sender<String>,
    stdin_rx: Arc<AsyncMutex<mpsc::Receiver<String>>>,
    stdout_tx: broadcast::Sender<OutboundFrame>,
    running: Arc<AtomicBool>,
    mut shutdown_rx: watch::Receiver<bool>,
    init_cache: InitCache,
    replay_ring: EventRingBuffer,
    active_turns: ActiveTurnTracker,
) {
    let terminal_mgr = TerminalManager::default();
    loop {
        if is_shutdown(&shutdown_rx) {
            break;
        }

        init_cache.reset();
        active_turns.reset();

        match run_once(
            &command,
            &args,
            cwd.as_ref(),
            &stdin_tx,
            &stdin_rx,
            &stdout_tx,
            &running,
            &mut shutdown_rx,
            &init_cache,
            &replay_ring,
            &active_turns,
            &terminal_mgr,
        )
        .await
        {
            Ok(()) => info!("ACP agent process exited cleanly"),
            Err(err) => error!(error = %err, "ACP agent process failed"),
        }

        running.store(false, Ordering::Relaxed);
        init_cache.reset();
        active_turns.reset();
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

/// Reads a single newline-delimited line from `reader` without exceeding `max_bytes` in memory.
///
/// Any bytes past `max_bytes` before the next `\n` are discarded. Non-UTF-8 bytes are decoded
/// lossily so binary garbage on stdout/stderr never terminates the reader loop.
async fn read_bounded_line_lossy<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>>
where
    R: AsyncBufRead + Unpin,
{
    buf.clear();
    let mut truncated = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !truncated {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..nl_pos];
            if !truncated {
                let remaining = max_bytes.saturating_sub(buf.len());
                if chunk.len() <= remaining {
                    buf.extend_from_slice(chunk);
                } else {
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                }
            }
            reader.consume(nl_pos + 1);
            break;
        }
        if !truncated {
            let remaining = max_bytes.saturating_sub(buf.len());
            if available.len() <= remaining {
                buf.extend_from_slice(available);
            } else {
                buf.extend_from_slice(&available[..remaining]);
                truncated = true;
            }
        }
        let len = available.len();
        reader.consume(len);
    }

    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    if truncated {
        warn!(max_bytes, "Truncated oversized line from ACP child process");
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn run_once(
    command: &str,
    args: &[String],
    cwd: Option<&PathBuf>,
    stdin_tx: &mpsc::Sender<String>,
    stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>,
    stdout_tx: &broadcast::Sender<OutboundFrame>,
    running: &Arc<AtomicBool>,
    shutdown_rx: &mut watch::Receiver<bool>,
    init_cache: &InitCache,
    replay_ring: &EventRingBuffer,
    active_turns: &ActiveTurnTracker,
    terminal_mgr: &TerminalManager,
) -> Result<()> {
    let mut cmd = Command::new(command);
    cmd.args(args)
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

    running.store(true, Ordering::Relaxed);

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

    let stdout_sender = stdout_tx.clone();
    let stdout_init_cache = init_cache.clone();
    let stdout_replay_ring = replay_ring.clone();
    let stdout_active_turns = active_turns.clone();
    let stdout_term_mgr = terminal_mgr.clone();
    let stdout_stdin_tx = stdin_tx.clone();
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
                // Spawn terminal RPCs onto a dedicated task so blocking calls like
                // `terminal/wait_for_exit` never stall stdout draining or deadlock `terminal/kill`.
                let mgr = stdout_term_mgr.clone();
                let tx = stdout_stdin_tx.clone();
                tokio::spawn(async move {
                    if let Some(term_reply) = mgr.try_handle_agent_request(&line).await {
                        let _ = tx.send(term_reply).await;
                    }
                });
                continue;
            }
            stdout_init_cache.observe_stdout_line(&line);
            let finished_session_id = stdout_active_turns.observe_stdout_line(&line);
            let seq = stdout_replay_ring.record_if_session_update(&line);
            let _ = stdout_sender.send(OutboundFrame {
                seq,
                line,
                finished_session_id,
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
mod tests {
    use super::*;

    #[test]
    fn caches_initialize_result_and_rewrites_request_id() {
        let cache = InitCache::default();

        // First initialize is forwarded (returns None) and tracked as pending.
        let req1 =
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;
        assert!(cache.try_handle_initialize(req1).is_none());

        // Agent responds with result for id 1.
        let resp1 = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"strict-agent","version":"0.1.0"}}}"#;
        cache.observe_stdout_line(resp1);

        // Second initialize with a different id (including string id) is answered from cache.
        let req2 = r#"{"jsonrpc":"2.0","id":"reconnect-42","method":"initialize","params":{"protocolVersion":1}}"#;
        let cached = cache
            .try_handle_initialize(req2)
            .expect("second initialize should be served from cache");
        let parsed: Value = serde_json::from_str(&cached).expect("valid json");
        assert_eq!(parsed["id"], "reconnect-42");
        assert_eq!(parsed["result"]["agentInfo"]["name"], "strict-agent");

        // Non-initialize requests are never intercepted.
        let prompt = r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{}}"#;
        assert!(cache.try_handle_initialize(prompt).is_none());

        // Reset clears the cache (e.g. on child process restart).
        cache.reset();
        assert!(cache.try_handle_initialize(req2).is_none());
    }

    #[test]
    fn does_not_cache_initialize_error_response() {
        let cache = InitCache::default();
        let req1 = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        assert!(cache.try_handle_initialize(req1).is_none());

        let err_resp = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad params"}}"#;
        cache.observe_stdout_line(err_resp);

        let req2 =
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":1}}"#;
        assert!(cache.try_handle_initialize(req2).is_none());
    }

    #[test]
    fn ring_buffer_records_session_updates_and_replays_after_seq() {
        let ring = EventRingBuffer::default();
        ring.record_if_session_update(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
        assert_eq!(ring.latest_seq(), 0);

        let u1 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":1}}"#;
        let u2 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":2}}"#;
        let u3 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":3}}"#;
        ring.record_if_session_update(u1);
        ring.record_if_session_update(u2);
        ring.record_if_session_update(u3);

        assert_eq!(ring.latest_seq(), 3);
        let replayed = ring.replay_since(1);
        assert_eq!(replayed.len(), 2);
        assert_eq!(replayed[0], (2, u2.to_owned()));
        assert_eq!(replayed[1], (3, u3.to_owned()));
    }

    #[test]
    fn active_turn_tracker_tracks_prompt_updates_and_completion() {
        let tracker = ActiveTurnTracker::default();
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":42,"method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
        );
        let snap = tracker.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].session_id, "s-1");
        assert_eq!(snap[0].label, "Thinking…");

        tracker.observe_stdout_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"tool_call","title":"cargo test","status":"in_progress"}}}"#,
        );
        assert_eq!(tracker.snapshot()[0].label, "Running cargo test…");

        tracker.observe_stdout_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi"}}}}"#,
        );
        assert_eq!(tracker.snapshot()[0].label, "Responding…");

        tracker
            .observe_stdout_line(r#"{"jsonrpc":"2.0","id":42,"result":{"stopReason":"end_turn"}}"#);
        assert_eq!(tracker.snapshot().len(), 0);
    }

    #[test]
    fn short_circuits_session_load_while_turn_is_active_and_allows_after_completion() {
        let tracker = ActiveTurnTracker::default();
        let load_req =
            r#"{"jsonrpc":"2.0","id":7,"method":"session/load","params":{"sessionId":"s-active"}}"#;
        // Idle session: should forward normally.
        assert!(tracker.try_handle_active_session_load(load_req).is_none());

        // Start a prompt on s-active: session/load MUST be short-circuited.
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":10,"method":"session/prompt","params":{"sessionId":"s-active","prompt":[]}}"#,
        );
        let resp = tracker
            .try_handle_active_session_load(load_req)
            .expect("active session/load should short-circuit");
        let parsed: Value = serde_json::from_str(&resp).expect("valid JSON");
        assert_eq!(parsed["id"], 7);
        assert_eq!(parsed["result"]["_redstartActiveTurn"], true);

        // Other idle sessions still forward normally.
        let other_load =
            r#"{"jsonrpc":"2.0","id":8,"method":"session/load","params":{"sessionId":"s-other"}}"#;
        assert!(tracker.try_handle_active_session_load(other_load).is_none());

        // Once the prompt finishes, session/load forwards normally again.
        tracker
            .observe_stdout_line(r#"{"jsonrpc":"2.0","id":10,"result":{"stopReason":"end_turn"}}"#);
        assert!(tracker.try_handle_active_session_load(load_req).is_none());
    }
}
