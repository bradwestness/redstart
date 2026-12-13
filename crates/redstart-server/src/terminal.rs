//! Workstation-side ACP `terminal/*` capability manager (`terminal/create`, `terminal/output`,
//! `terminal/wait_for_exit`, `terminal/kill`, `terminal/release`).
//!
//! All state transitions live in [`crate::terminal_world::TerminalWorld`] behind a single leaf
//! `std::sync::Mutex` that is never held across `.await` points or blocking process/pipe I/O.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{oneshot, watch};
use tracing::{debug, warn};

use crate::agent_frame_security::frame_has_json_escapes;
#[cfg(test)]
use crate::terminal_world::MAX_CONCURRENT_TERMINALS;
use crate::terminal_world::{CreateReservation, ExitState, TerminalWorld, WaitForExitHandle};

const DEFAULT_OUTPUT_BYTE_LIMIT: usize = 64 * 1024;
const MAX_OUTPUT_BYTE_LIMIT: usize = 2 * 1024 * 1024;
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const KILL_ALL_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

struct CreateCommandSpec {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
    byte_limit: usize,
}

/// RAII capacity guard ensuring a reserved terminal slot is released if spawn fails, is cancelled
/// mid-`.await`, or panics before [`Self::finish_terminal`] runs.
struct SlotReservationGuard {
    world: Arc<Mutex<TerminalWorld>>,
    armed: bool,
}

impl SlotReservationGuard {
    fn new(world: Arc<Mutex<TerminalWorld>>) -> Self {
        Self { world, armed: true }
    }

    fn finish_terminal(mut self, term_id: &str, exit_code: Option<i32>) {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .finish_terminal(term_id, exit_code);
        self.armed = false;
    }
}

impl Drop for SlotReservationGuard {
    fn drop(&mut self) {
        if self.armed {
            self.world
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .release_reserved_slot();
        }
    }
}

/// Workstation-side ACP `terminal/*` capability manager (`terminal/create`, `terminal/output`,
/// `terminal/wait_for_exit`, `terminal/kill`, `terminal/release`).
#[derive(Clone, Default)]
pub struct TerminalManager {
    world: Arc<Mutex<TerminalWorld>>,
}

impl TerminalManager {
    /// Returns `true` if an outbound agent JSON-RPC line is a `terminal/*` request with a non-null
    /// `id` that should be handled by this manager instead of broadcast to clients.
    #[must_use]
    pub fn is_terminal_request(line: &str) -> bool {
        parse_terminal_request(line).is_some()
    }

    /// Terminates and removes all active terminal subprocesses (allowing subsequent creates),
    /// waiting up to `KILL_ALL_WAIT_TIMEOUT` for their process trees to terminate and be reaped.
    pub async fn kill_all(&self) {
        self.kill_all_inner(false).await;
    }

    /// Permanently seals this manager against any further `terminal/create` spawns and terminates
    /// all active terminal subprocesses (used when an ACP child process exits, restarts, or shuts
    /// down so detached `terminal/create` tasks can never spawn orphaned subprocesses).
    pub async fn close(&self) {
        self.kill_all_inner(true).await;
    }

    async fn kill_all_inner(&self, close: bool) {
        let batch = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain_for_reset(close);
        for tx in batch.kill_txs {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(KILL_ALL_WAIT_TIMEOUT, async {
            for mut exit_rx in batch.exit_watchers {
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
        let (method, id, params) = parse_terminal_request(line)?;

        let result = match method.as_str() {
            "terminal/create" => self.handle_create(&params).await,
            "terminal/output" => self.handle_output(&params),
            "terminal/wait_for_exit" => self.handle_wait_for_exit(&params).await,
            "terminal/kill" => self.handle_kill(&params),
            "terminal/release" => self.handle_release(&params),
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

    fn reserve_slot(&self) -> Result<(CreateReservation, SlotReservationGuard), String> {
        let reservation = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .begin_create()?;
        Ok((
            reservation,
            SlotReservationGuard::new(Arc::clone(&self.world)),
        ))
    }

    async fn handle_create(&self, params: &Value) -> Result<Value, String> {
        let (reservation, slot_guard) = self.reserve_slot()?;
        let spec = parse_create_spec(params)?;
        let mut child = spawn_terminal_command(&spec)?;
        let child_pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (kill_tx, mut kill_rx) = oneshot::channel::<()>();
        let (exit_tx, exit_rx) = watch::channel(ExitState::Running);

        let committed = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .commit_create(reservation, spec.byte_limit, kill_tx, exit_rx);

        let Ok(term_id) = committed else {
            terminate_child_tree(&mut child, child_pid).await;
            let _ = child.wait().await;
            drop(slot_guard);
            return Err("terminal manager was reset while spawning command".to_owned());
        };

        debug!(
            terminal_id = %term_id,
            command = %spec.command,
            args = ?spec.args,
            "Spawned ACP terminal command"
        );

        let mut stdout_task = spawn_pipe_reader(stdout, Arc::clone(&self.world), term_id.clone());
        let mut stderr_task = spawn_pipe_reader(stderr, Arc::clone(&self.world), term_id.clone());
        let monitor_term_id = term_id.clone();

        tokio::spawn(async move {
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
            slot_guard.finish_terminal(&monitor_term_id, exit_code);
            let _ = exit_tx.send(ExitState::Exited(exit_code));
        });

        Ok(json!({ "terminalId": term_id }))
    }

    fn handle_output(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let snap = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .read_output(&term_id)?;
        let output = String::from_utf8_lossy(&snap.bytes).into_owned();
        let mut out = json!({
            "output": output,
            "truncated": snap.truncated,
        });
        if snap.exited
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert(
                "exitStatus".to_owned(),
                json!({ "exitCode": snap.exit_code }),
            );
        }
        Ok(out)
    }

    async fn handle_wait_for_exit(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let handle = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .prepare_wait_for_exit(&term_id)?;
        let mut exit_rx = match handle {
            WaitForExitHandle::AlreadyExited(code) => return Ok(json!({ "exitCode": code })),
            WaitForExitHandle::Pending(rx) => rx,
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
            None => self
                .world
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .exit_code(&term_id),
        };
        Ok(json!({ "exitCode": exit_code }))
    }

    fn handle_kill(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let kill_tx = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_kill_sender(&term_id)?;
        if let Some(tx) = kill_tx {
            let _ = tx.send(());
        }
        Ok(json!({}))
    }

    fn handle_release(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let outcome = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .release(&term_id);
        if let Some(tx) = outcome.kill_tx {
            let _ = tx.send(());
        }
        if !outcome.existed {
            warn!(terminal_id = %term_id, "Release requested for unknown terminalId");
        }
        Ok(json!({}))
    }

    #[cfg(test)]
    fn active_entry_count(&self) -> usize {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active_entry_count()
    }

    #[cfg(test)]
    fn available_slots(&self) -> usize {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .available_slots()
    }
}

fn parse_create_spec(params: &Value) -> Result<CreateCommandSpec, String> {
    let command = params
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| "missing command".to_owned())?;
    let args: Vec<String> = params
        .get("args")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        });
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let byte_limit = params
        .get("outputByteLimit")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(DEFAULT_OUTPUT_BYTE_LIMIT)
        .clamp(1024, MAX_OUTPUT_BYTE_LIMIT);
    let mut env = Vec::new();
    if let Some(env_arr) = params.get("env").and_then(Value::as_array) {
        for item in env_arr {
            if let (Some(k), Some(v)) = (
                item.get("name").and_then(Value::as_str),
                item.get("value").and_then(Value::as_str),
            ) {
                env.push((k.to_owned(), v.to_owned()));
            }
        }
    }
    Ok(CreateCommandSpec {
        command,
        args,
        cwd,
        env,
        byte_limit,
    })
}

fn spawn_terminal_command(spec: &CreateCommandSpec) -> Result<tokio::process::Child, String> {
    let mut cmd = Command::new(&spec.command);
    cmd.args(&spec.args)
        .env_remove("REDSTART_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    if let Some(dir) = &spec.cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.spawn()
        .map_err(|err| format!("failed spawning `{}`: {err}", spec.command))
}

fn parse_terminal_request(line: &str) -> Option<(String, Value, Value)> {
    if !frame_has_json_escapes(line) && !line.contains("\"terminal/") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    let method = value
        .get("method")
        .and_then(Value::as_str)
        .filter(|m| m.starts_with("terminal/"))?
        .to_owned();
    let id = value.get("id").filter(|id| !id.is_null())?.clone();
    let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
    Some((method, id, params))
}

async fn drain_or_abort(handle: &mut tokio::task::JoinHandle<()>) {
    if tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut *handle)
        .await
        .is_err()
    {
        handle.abort();
    }
}

pub(crate) async fn terminate_child_tree(
    child: &mut tokio::process::Child,
    child_pid: Option<u32>,
) {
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
    world: Arc<Mutex<TerminalWorld>>,
    term_id: String,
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
                world
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .append_output(&term_id, &buf[..n]);
            }
        }
    })
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
