use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{Mutex, Notify};
use tracing::{debug, warn};

const DEFAULT_OUTPUT_BYTE_LIMIT: usize = 64 * 1024;

struct TerminalEntry {
    output: String,
    truncated: bool,
    exit_code: Option<i32>,
    exited: bool,
    kill_tx: Option<tokio::sync::oneshot::Sender<()>>,
    exit_notify: Arc<Notify>,
}

/// Workstation-side ACP `terminal/*` capability manager (`terminal/create`, `terminal/output`,
/// `terminal/wait_for_exit`, `terminal/kill`, `terminal/release`).
#[derive(Clone, Default)]
pub struct TerminalManager {
    next_id: Arc<AtomicU64>,
    entries: Arc<Mutex<HashMap<String, Arc<Mutex<TerminalEntry>>>>>,
}

impl TerminalManager {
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

    async fn handle_create(&self, params: &Value) -> Result<Value, String> {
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
            .unwrap_or(DEFAULT_OUTPUT_BYTE_LIMIT);

        let mut cmd = Command::new(command);
        cmd.args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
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
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let seq = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let term_id = format!("term-{seq}");
        let (kill_tx, mut kill_rx) = tokio::sync::oneshot::channel::<()>();
        let exit_notify = Arc::new(Notify::new());

        let entry = Arc::new(Mutex::new(TerminalEntry {
            output: String::new(),
            truncated: false,
            exit_code: None,
            exited: false,
            kill_tx: Some(kill_tx),
            exit_notify: Arc::clone(&exit_notify),
        }));

        self.entries
            .lock()
            .await
            .insert(term_id.clone(), Arc::clone(&entry));

        debug!(terminal_id = %term_id, command, ?args, "Spawned ACP terminal command");

        let stdout_task = spawn_pipe_reader(stdout, Arc::clone(&entry), byte_limit);
        let stderr_task = spawn_pipe_reader(stderr, Arc::clone(&entry), byte_limit);

        tokio::spawn(async move {
            let status = tokio::select! {
                res = child.wait() => res.ok(),
                _ = &mut kill_rx => {
                    let _ = child.kill().await;
                    child.wait().await.ok()
                }
            };
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            let mut guard = entry.lock().await;
            guard.exited = true;
            guard.exit_code = status.and_then(|s| s.code());
            guard.kill_tx = None;
            exit_notify.notify_waiters();
        });

        Ok(json!({ "terminalId": term_id }))
    }

    async fn handle_output(&self, params: &Value) -> Result<Value, String> {
        let term_id = extract_terminal_id(params)?;
        let entry = self.get_entry(&term_id).await?;
        let guard = entry.lock().await;
        let mut out = json!({
            "output": guard.output,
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
        loop {
            let notify = {
                let guard = entry.lock().await;
                if guard.exited {
                    return Ok(json!({ "exitCode": guard.exit_code }));
                }
                Arc::clone(&guard.exit_notify)
            };
            notify.notified().await;
        }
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
        let removed = self.entries.lock().await.remove(&term_id);
        if let Some(entry) = removed {
            let mut guard = entry.lock().await;
            if let Some(tx) = guard.kill_tx.take() {
                let _ = tx.send(());
            }
        } else {
            warn!(terminal_id = %term_id, "Release requested for unknown terminalId");
        }
        Ok(json!({}))
    }

    async fn get_entry(&self, term_id: &str) -> Result<Arc<Mutex<TerminalEntry>>, String> {
        self.entries
            .lock()
            .await
            .get(term_id)
            .cloned()
            .ok_or_else(|| format!("unknown terminalId `{term_id}`"))
    }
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
    let text = String::from_utf8_lossy(chunk);
    let mut guard = entry.lock().await;
    guard.output.push_str(&text);
    if guard.output.len() > limit {
        let drop_at = guard.output.len() - limit;
        let mut boundary = drop_at;
        while boundary < guard.output.len() && !guard.output.is_char_boundary(boundary) {
            boundary += 1;
        }
        guard.output.drain(..boundary);
        guard.truncated = true;
    }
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
