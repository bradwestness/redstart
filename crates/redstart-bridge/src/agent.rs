use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{debug, error, info, warn};

use crate::terminal::TerminalManager;

const STDIN_QUEUE_CAPACITY: usize = 256;
const BROADCAST_CAPACITY: usize = 512;
const REPLAY_RING_CAPACITY: usize = 512;
const RESTART_DELAY: Duration = Duration::from_secs(2);

#[derive(Default)]
struct RingState {
    next_seq: u64,
    events: VecDeque<(u64, String)>,
}

/// Bounded ring buffer storing recent `session/update` notifications keyed by monotonic sequence ID
/// so reconnecting mobile clients can catch up without losing streamed output.
#[derive(Clone, Default)]
struct EventRingBuffer {
    inner: Arc<Mutex<RingState>>,
}

impl EventRingBuffer {
    fn record_if_session_update(&self, line: &str) {
        if !line.contains("\"session/update\"") {
            return;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.next_seq += 1;
        let seq = guard.next_seq;
        if guard.events.len() >= REPLAY_RING_CAPACITY {
            guard.events.pop_front();
        }
        guard.events.push_back((seq, line.to_owned()));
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
            guard.cached_result = Some(result.clone());
            guard.pending_ids.clear();
            info!("Cached ACP initialize result for current agent process");
        } else if value.get("error").is_some() {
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

/// Handle to a supervised, persistent ACP stdio subprocess.
#[derive(Clone)]
pub struct AgentHandle {
    stdin_tx: mpsc::Sender<String>,
    stdout_tx: broadcast::Sender<String>,
    running: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
    init_cache: InitCache,
    replay_ring: EventRingBuffer,
}

impl AgentHandle {
    /// Spawns the supervisor task managing the persistent ACP subprocess.
    #[must_use]
    pub fn spawn(command: String, args: Vec<String>, cwd: Option<PathBuf>) -> Self {
        let (stdin_tx, stdin_rx) = mpsc::channel::<String>(STDIN_QUEUE_CAPACITY);
        let (stdout_tx, _) = broadcast::channel::<String>(BROADCAST_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let running = Arc::new(AtomicBool::new(false));
        let init_cache = InitCache::default();
        let replay_ring = EventRingBuffer::default();

        let handle = Self {
            stdin_tx: stdin_tx.clone(),
            stdout_tx: stdout_tx.clone(),
            running: Arc::clone(&running),
            shutdown_tx,
            init_cache: init_cache.clone(),
            replay_ring: replay_ring.clone(),
        };

        tokio::spawn(supervise_agent(
            command,
            args,
            cwd,
            stdin_tx,
            stdin_rx,
            stdout_tx,
            running,
            shutdown_rx,
            init_cache,
            replay_ring,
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

    /// Sends a single JSON-RPC line to the ACP child process's stdin.
    pub async fn send_line(&self, line: String) -> Result<()> {
        self.stdin_tx
            .send(line)
            .await
            .map_err(|_| anyhow!("ACP agent supervisor channel closed"))
    }

    /// Subscribes to JSON-RPC lines emitted by the ACP child process's stdout.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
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

#[allow(clippy::too_many_arguments)]
async fn supervise_agent(
    command: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    stdin_tx: mpsc::Sender<String>,
    mut stdin_rx: mpsc::Receiver<String>,
    stdout_tx: broadcast::Sender<String>,
    running: Arc<AtomicBool>,
    mut shutdown_rx: watch::Receiver<bool>,
    init_cache: InitCache,
    replay_ring: EventRingBuffer,
) {
    let terminal_mgr = TerminalManager::default();
    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        init_cache.reset();

        match run_once(
            &command,
            &args,
            cwd.as_ref(),
            &stdin_tx,
            &mut stdin_rx,
            &stdout_tx,
            &running,
            &mut shutdown_rx,
            &init_cache,
            &replay_ring,
            &terminal_mgr,
        )
        .await
        {
            Ok(()) => info!("ACP agent process exited cleanly"),
            Err(err) => error!(error = %err, "ACP agent process failed"),
        }

        running.store(false, Ordering::Relaxed);
        init_cache.reset();

        if *shutdown_rx.borrow() {
            break;
        }

        warn!(
            delay_secs = RESTART_DELAY.as_secs(),
            "Restarting persistent ACP agent process"
        );
        tokio::select! {
            () = tokio::time::sleep(RESTART_DELAY) => {}
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_once(
    command: &str,
    args: &[String],
    cwd: Option<&PathBuf>,
    stdin_tx: &mpsc::Sender<String>,
    stdin_rx: &mut mpsc::Receiver<String>,
    stdout_tx: &broadcast::Sender<String>,
    running: &Arc<AtomicBool>,
    shutdown_rx: &mut watch::Receiver<bool>,
    init_cache: &InitCache,
    replay_ring: &EventRingBuffer,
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

    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if !line.trim().is_empty() {
                warn!(target: "acp_stderr", "{line}");
            }
        }
    });

    let stdout_sender = stdout_tx.clone();
    let stdout_init_cache = init_cache.clone();
    let stdout_replay_ring = replay_ring.clone();
    let stdout_term_mgr = terminal_mgr.clone();
    let stdout_stdin_tx = stdin_tx.clone();
    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stdout).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if !line.trim().is_empty() {
                if let Some(term_reply) = stdout_term_mgr.try_handle_agent_request(&line).await {
                    let _ = stdout_stdin_tx.send(term_reply).await;
                    continue;
                }
                stdout_init_cache.observe_stdout_line(&line);
                stdout_replay_ring.record_if_session_update(&line);
                let _ = stdout_sender.send(line);
            }
        }
    });

    let result = loop {
        tokio::select! {
            maybe_line = stdin_rx.recv() => {
                let Some(line) = maybe_line else {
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
            }
            status = child.wait() => {
                match status {
                    Ok(exit) if exit.success() => break Ok(()),
                    Ok(exit) => break Err(anyhow!("ACP child exited with status {exit}")),
                    Err(err) => break Err(anyhow!("error waiting for ACP child: {err}")),
                }
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    let _ = child.kill().await;
                    break Ok(());
                }
            }
        }
    };

    stdout_task.abort();
    stderr_task.abort();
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
}
