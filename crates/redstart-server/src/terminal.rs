use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, watch};
use tracing::{debug, warn};

const DEFAULT_OUTPUT_BYTE_LIMIT: usize = 64 * 1024;
const MAX_OUTPUT_BYTE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_CONCURRENT_TERMINALS: usize = 32;
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const KILL_ALL_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug)]
enum ExitState {
    Running,
    Exited(Option<i32>),
}

struct TerminalEntry {
    output: VecDeque<u8>,
    truncated: bool,
    exit_code: Option<i32>,
    exited: bool,
    kill_tx: Option<tokio::sync::oneshot::Sender<()>>,
    exit_rx: watch::Receiver<ExitState>,
}

struct ActiveTerminal {
    entry: Arc<Mutex<TerminalEntry>>,
    _slot_permit: Arc<OwnedSemaphorePermit>,
}

#[derive(Default)]
struct TerminalState {
    generation: u64,
    entries: HashMap<String, ActiveTerminal>,
}

/// Workstation-side ACP `terminal/*` capability manager (`terminal/create`, `terminal/output`,
/// `terminal/wait_for_exit`, `terminal/kill`, `terminal/release`).
#[derive(Clone)]
pub struct TerminalManager {
    next_id: Arc<AtomicU64>,
    slots: Arc<Semaphore>,
    state: Arc<Mutex<TerminalState>>,
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(0)),
            slots: Arc::new(Semaphore::new(MAX_CONCURRENT_TERMINALS)),
            state: Arc::new(Mutex::new(TerminalState::default())),
        }
    }
}

impl TerminalManager {
    /// Returns `true` if an outbound agent JSON-RPC line is a `terminal/*` request with a non-null
    /// `id` that should be handled by this manager instead of broadcast to clients.
    #[must_use]
    pub fn is_terminal_request(line: &str) -> bool {
        if !line.contains("\"terminal/") {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return false;
        };
        method.starts_with("terminal/") && value.get("id").is_some_and(|id| !id.is_null())
    }

    /// Terminates and removes all active terminal subprocesses (e.g., on agent restart/shutdown),
    /// waiting up to `KILL_ALL_WAIT_TIMEOUT` for their process trees to terminate and be reaped.
    pub async fn kill_all(&self) {
        let entries: Vec<ActiveTerminal> = {
            let mut state = self.state.lock().await;
            state.generation = state.generation.wrapping_add(1);
            state.entries.drain().map(|(_, active)| active).collect()
        };
        let mut exit_watchers = Vec::with_capacity(entries.len());
        for active in entries {
            let mut guard = active.entry.lock().await;
            exit_watchers.push(guard.exit_rx.clone());
            if let Some(tx) = guard.kill_tx.take() {
                let _ = tx.send(());
            }
            drop(guard);
            drop(active);
        }
        let _ = tokio::time::timeout(KILL_ALL_WAIT_TIMEOUT, async {
            for mut exit_rx in exit_watchers {
                let _ = exit_rx
                    .wait_for(|state| matches!(state, ExitState::Exited(_)))
                    .await;
            }
        })
        .await;
    }

    /// Checks if an outbound JSON-RPC line from the ACP agent is a `terminal/*` request.
    /// If so, executes it on the workstation and returns the JSON-RPC response string to
    /// write back to the agent's stdin.
    pub async fn try_handle_agent_request(&self, line: &str) -> Option<String> {
        if !line.contains("\"terminal/") {
            return None;
        }
        let value: Value = serde_json::from_str(line).ok()?;
        let method = value.get("method").and_then(Value::as_str)?;
        if !method.starts_with("terminal/") {
            return None;
        }
        let id = value.get("id")?.clone();
        if id.is_null() {
            return None;
        }
        let params = value.get("params").cloned().unwrap_or_else(|| json!({}));

        let result = match method {
            "terminal/create" => self.handle_create(&params).await,
            "terminal/output" => self.handle_output(&params).await,
            "terminal/wait_for_exit" => self.handle_wait_for_exit(&params).await,
            "terminal/kill" => self.handle_kill(&params).await,
            "terminal/release" => self.handle_release(&params).await,
            other => Err(format!("Unsupported terminal method: {other}")),
        };

        let response = match result {
            Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
            Err(msg) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": msg }
            }),
        };
        Some(response.to_string())
    }

    #[allow(clippy::too_many_lines)]
    async fn handle_create(&self, params: &Value) -> Result<Value, String> {
        let slot_permit = Arc::new(Arc::clone(&self.slots).try_acquire_owned().map_err(|_| {
            format!(
                "maximum concurrent terminals ({MAX_CONCURRENT_TERMINALS}) reached; release completed terminals first"
            )
        })?);
        let start_gen = self.state.lock().await.generation;

        let command = params
            .get("command")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing command".to_owned())?;
        let args: Vec<String> =
            params
                .get("args")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                });
        let cwd = params.get("cwd").and_then(Value::as_str);
        let byte_limit = params
            .get("outputByteLimit")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(DEFAULT_OUTPUT_BYTE_LIMIT)
            .clamp(1024, MAX_OUTPUT_BYTE_LIMIT);

        let mut cmd = Command::new(command);
        cmd.args(&args)
            .env_remove("REDSTART_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        if let Some(dir) = cwd
            && !dir.is_empty()
        {
            cmd.current_dir(dir);
        }
        if let Some(env_arr) = params.get("env").and_then(Value::as_array) {
            for item in env_arr {
                if let (Some(k), Some(v)) = (
                    item.get("name").and_then(Value::as_str),
                    item.get("value").and_then(Value::as_str),
                ) {
                    cmd.env(k, v);
                }
            }
        }

        let mut child = cmd
            .spawn()
            .map_err(|err| format!("failed spawning `{command}`: {err}"))?;
        let child_pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let seq = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let term_id = format!("term-{seq}");
        let (kill_tx, mut kill_rx) = tokio::sync::oneshot::channel::<()>();
        let (exit_tx, exit_rx) = watch::channel(ExitState::Running);

        let entry = Arc::new(Mutex::new(TerminalEntry {
            output: VecDeque::new(),
            truncated: false,
            exit_code: None,
            exited: false,
            kill_tx: Some(kill_tx),
            exit_rx,
        }));

        {
            let mut state = self.state.lock().await;
            if state.generation != start_gen {
                drop(state);
                terminate_child_tree(&mut child, child_pid).await;
                let _ = child.wait().await;
                return Err("terminal manager was reset while spawning command".to_owned());
            }
            state.entries.insert(
                term_id.clone(),
                ActiveTerminal {
                    entry: Arc::clone(&entry),
                    _slot_permit: Arc::clone(&slot_permit),
                },
            );
        }

        debug!(terminal_id = %term_id, command, ?args, "Spawned ACP terminal command");

        let mut stdout_task = spawn_pipe_reader(stdout, Arc::clone(&entry), byte_limit);
        let mut stderr_task = spawn_pipe_reader(stderr, Arc::clone(&entry), byte_limit);

        tokio::spawn(async move {
            let monitor_permit = slot_permit;
            let status = tokio::select! {
                res = child.wait() => res.ok(),
                _ = &mut kill_rx => {
                    terminate_child_tree(&mut child, child_pid).await;
                    child.wait().await.ok()
                }
            };
            // Give pipe readers a short bounded window to flush final output, then abort so a
            // detached grandchild holding stdout/stderr open cannot hang `wait_for_exit` forever.
            tokio::join!(
                drain_or_abort(&mut stdout_task),
                drain_or_abort(&mut stderr_task),
            );
            let exit_code = status.and_then(|s| s.code());
            {
                let mut guard = entry.lock().await;
                guard.exited = true;
                guard.exit_code = exit_code;
                guard.kill_tx = None;
            }
            drop(monitor_permit);
            let _ = exit_tx.send(ExitState::Exited(exit_code));
        });

        Ok(json!({ "terminalId": term_id }))
    }

    async fn handle_output(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let entry = self.get_entry(&term_id).await?;
        let guard = entry.lock().await;
        let bytes: Vec<u8> = guard.output.iter().copied().collect();
        let output = String::from_utf8_lossy(&bytes).into_owned();
        let mut out = json!({
            "output": output,
            "truncated": guard.truncated,
        });
        if guard.exited
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert(
                "exitStatus".to_owned(),
                json!({ "exitCode": guard.exit_code }),
            );
        }
        Ok(out)
    }

    async fn handle_wait_for_exit(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let entry = self.get_entry(&term_id).await?;
        let mut exit_rx = {
            let guard = entry.lock().await;
            if guard.exited {
                return Ok(json!({ "exitCode": guard.exit_code }));
            }
            guard.exit_rx.clone()
        };
        let waited = exit_rx
            .wait_for(|state| matches!(state, ExitState::Exited(_)))
            .await
            .ok()
            .and_then(|val| match *val {
                ExitState::Exited(code) => Some(code),
                ExitState::Running => None,
            });
        let exit_code = match waited {
            Some(code) => code,
            None => entry.lock().await.exit_code,
        };
        Ok(json!({ "exitCode": exit_code }))
    }

    async fn handle_kill(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let entry = self.get_entry(&term_id).await?;
        let mut guard = entry.lock().await;
        if let Some(tx) = guard.kill_tx.take() {
            let _ = tx.send(());
        }
        Ok(json!({}))
    }

    async fn handle_release(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let removed = self.state.lock().await.entries.remove(&term_id);
        if let Some(active) = removed {
            let mut guard = active.entry.lock().await;
            if let Some(tx) = guard.kill_tx.take() {
                let _ = tx.send(());
            }
        } else {
            warn!(terminal_id = %term_id, "Release requested for unknown terminalId");
        }
        Ok(json!({}))
    }

    async fn get_entry(&self, term_id: &str) -> Result<Arc<Mutex<TerminalEntry>>, String> {
        self.state
            .lock()
            .await
            .entries
            .get(term_id)
            .map(|active| Arc::clone(&active.entry))
            .ok_or_else(|| format!("unknown terminalId `{term_id}`"))
    }
}

async fn drain_or_abort(handle: &mut tokio::task::JoinHandle<()>) {
    if tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut *handle)
        .await
        .is_err()
    {
        handle.abort();
    }
}

async fn terminate_child_tree(child: &mut tokio::process::Child, child_pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(raw_pid) = child_pid
        .and_then(|id| i32::try_from(id).ok())
        .filter(|&pid| pid > 1)
        && let Some(pgid) = rustix::process::Pid::from_raw(raw_pid)
    {
        let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
    }
    #[cfg(not(unix))]
    let _ = child_pid;
    let _ = child.kill().await;
}

fn extract_terminal_id(params: &Value) -> Result<String, String> {
    params
        .get("terminalId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| "missing terminalId".to_owned())
}

fn spawn_pipe_reader<R>(
    pipe: Option<R>,
    entry: Arc<Mutex<TerminalEntry>>,
    byte_limit: usize,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        if let Some(mut reader) = pipe {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                append_output(&entry, &buf[..n], byte_limit).await;
            }
        }
    })
}

async fn append_output(entry: &Arc<Mutex<TerminalEntry>>, chunk: &[u8], limit: usize) {
    let mut guard = entry.lock().await;
    if chunk.len() >= limit {
        guard.output.clear();
        guard.output.extend(&chunk[chunk.len() - limit..]);
        guard.truncated = true;
        return;
    }
    let overflow = guard
        .output
        .len()
        .saturating_add(chunk.len())
        .saturating_sub(limit);
    if overflow > 0 {
        guard.output.drain(..overflow);
        guard.truncated = true;
    }
    guard.output.extend(chunk);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_command_captures_output_and_waits_for_exit() {
        let mgr = TerminalManager::default();
        let create_req = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "terminal/create",
            "params": { "command": "echo", "args": ["hello-redstart"] }
        })
        .to_string();
        let create_resp: Value = serde_json::from_str(
            &mgr.try_handle_agent_request(&create_req)
                .await
                .expect("handled create"),
        )
        .expect("valid json");
        let term_id = create_resp["result"]["terminalId"]
            .as_str()
            .expect("terminalId")
            .to_owned();

        let wait_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "terminal/wait_for_exit",
            "params": { "terminalId": term_id }
        })
        .to_string();
        let wait_resp: Value = serde_json::from_str(
            &mgr.try_handle_agent_request(&wait_req)
                .await
                .expect("handled wait"),
        )
        .expect("valid json");
        assert_eq!(wait_resp["result"]["exitCode"], 0);

        let out_req = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "terminal/output",
            "params": { "terminalId": term_id }
        })
        .to_string();
        let out_resp: Value = serde_json::from_str(
            &mgr.try_handle_agent_request(&out_req)
                .await
                .expect("handled output"),
        )
        .expect("valid json");
        assert!(
            out_resp["result"]["output"]
                .as_str()
                .unwrap_or("")
                .contains("hello-redstart")
        );

        let release_req = json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "terminal/release",
            "params": { "terminalId": term_id }
        })
        .to_string();
        assert!(mgr.try_handle_agent_request(&release_req).await.is_some());
    }
}
