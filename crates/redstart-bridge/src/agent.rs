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

const STDIN_QUEUE_CAPACITY: usize = 256;
const BROADCAST_CAPACITY: usize = 512;
const RESTART_DELAY: Duration = Duration::from_secs(2);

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

        let handle = Self {
            stdin_tx,
            stdout_tx: stdout_tx.clone(),
            running: Arc::clone(&running),
            shutdown_tx,
            init_cache: init_cache.clone(),
        };

        tokio::spawn(supervise_agent(
            command,
            args,
            cwd,
            stdin_rx,
            stdout_tx,
            running,
            shutdown_rx,
            init_cache,
        ));

        handle
    }

    /// Checks whether an inbound `initialize` request can be answered directly from cache.
    #[must_use]
    pub fn try_handle_initialize(&self, line: &str) -> Option<String> {
        self.init_cache.try_handle_initialize(line)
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
    mut stdin_rx: mpsc::Receiver<String>,
    stdout_tx: broadcast::Sender<String>,
    running: Arc<AtomicBool>,
    mut shutdown_rx: watch::Receiver<bool>,
    init_cache: InitCache,
) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        init_cache.reset();

        match run_once(
            &command,
            &args,
            cwd.as_ref(),
            &mut stdin_rx,
            &stdout_tx,
            &running,
            &mut shutdown_rx,
            &init_cache,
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
    stdin_rx: &mut mpsc::Receiver<String>,
    stdout_tx: &broadcast::Sender<String>,
    running: &Arc<AtomicBool>,
    shutdown_rx: &mut watch::Receiver<bool>,
    init_cache: &InitCache,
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
    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stdout).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if !line.trim().is_empty() {
                stdout_init_cache.observe_stdout_line(&line);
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
}
