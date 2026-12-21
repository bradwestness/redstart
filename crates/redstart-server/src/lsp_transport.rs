//! Stdio child-process transport for a single supervised LSP language server.
//!
//! Owns `Content-Length` framed stdin/stdout tasks, stderr draining, child reaping,
//! server-initiated request auto-replies, and bounded push-diagnostic caching.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use redstart_protocol::lsp::{
    LspDiagnosticItem, encode_lsp_frame, parse_publish_diagnostics, path_to_file_uri,
    try_decode_lsp_frame,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tracing::debug;

use crate::lsp_catalog::LspServerSpec;

pub(crate) const MAX_CACHED_DIAG_FILES: usize = 256;
pub(crate) const STDIN_CHANNEL_CAP: usize = 128;
pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const REAPER_GRACE_TIMEOUT: Duration = Duration::from_millis(500);
const READ_CHUNK_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShutdownSignal {
    Running,
    Graceful,
    Force,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct OpenDocState {
    pub(crate) version: i32,
    pub(crate) mtime_nanos: u128,
    pub(crate) len: u64,
    pub(crate) last_access_seq: u64,
}

#[derive(Debug, Default)]
pub(crate) struct LspSharedState {
    pub(crate) pending: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    pub(crate) diagnostics: BTreeMap<String, Vec<LspDiagnosticItem>>,
    pub(crate) open_docs: HashMap<PathBuf, OpenDocState>,
    pub(crate) access_seq: u64,
    pub(crate) diag_event_seq: u64,
    pub(crate) doc_sync_seq: HashMap<String, u64>,
    pub(crate) diag_publish_seq: HashMap<String, u64>,
    pub(crate) supports_pull_diagnostics: bool,
}

impl LspSharedState {
    pub(crate) fn record_doc_sync(&mut self, rel_path: &str) {
        self.diag_event_seq = self.diag_event_seq.saturating_add(1);
        let seq = self.diag_event_seq;
        if self.doc_sync_seq.len() >= MAX_CACHED_DIAG_FILES
            && !self.doc_sync_seq.contains_key(rel_path)
            && let Some(oldest) = self
                .doc_sync_seq
                .iter()
                .min_by_key(|(_, s)| **s)
                .map(|(k, _)| k.clone())
        {
            self.doc_sync_seq.remove(&oldest);
        }
        self.doc_sync_seq.insert(rel_path.to_owned(), seq);
    }

    pub(crate) fn record_published_diagnostics(
        &mut self,
        rel_path: String,
        items: Vec<LspDiagnosticItem>,
    ) {
        if items.is_empty() {
            self.diagnostics.remove(&rel_path);
        } else {
            if self.diagnostics.len() >= MAX_CACHED_DIAG_FILES
                && !self.diagnostics.contains_key(&rel_path)
                && let Some(first_key) = self.diagnostics.keys().next().cloned()
            {
                self.diagnostics.remove(&first_key);
            }
            self.diagnostics.insert(rel_path.clone(), items);
        }
        self.diag_event_seq = self.diag_event_seq.saturating_add(1);
        let seq = self.diag_event_seq;
        if self.diag_publish_seq.len() >= MAX_CACHED_DIAG_FILES
            && !self.diag_publish_seq.contains_key(&rel_path)
            && let Some(oldest) = self
                .diag_publish_seq
                .iter()
                .min_by_key(|(_, s)| **s)
                .map(|(k, _)| k.clone())
        {
            self.diag_publish_seq.remove(&oldest);
        }
        self.diag_publish_seq.insert(rel_path, seq);
    }

    pub(crate) fn is_diagnostics_fresh(&self, rel_path: &str) -> bool {
        let Some(&pub_seq) = self.diag_publish_seq.get(rel_path) else {
            return false;
        };
        let required_seq = self.doc_sync_seq.get(rel_path).copied().unwrap_or(0);
        pub_seq >= required_seq
    }
}

pub(crate) struct SpawnedLspTransport {
    pub(crate) stdin_tx: mpsc::Sender<String>,
    pub(crate) shutdown_tx: watch::Sender<ShutdownSignal>,
    pub(crate) reaped_rx: watch::Receiver<bool>,
    pub(crate) alive: Arc<AtomicBool>,
    pub(crate) shared: Arc<Mutex<LspSharedState>>,
    pub(crate) diag_notify: Arc<Notify>,
}

pub(crate) fn build_lsp_command(spec: &LspServerSpec, workspace_root: &Path) -> Command {
    let mut cmd = Command::new(&spec.command);
    cmd.args(&spec.args)
        .current_dir(workspace_root)
        .env_remove("REDSTART_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

/// Spawns the language server subprocess and its background stdin/stdout/stderr/reaper tasks.
pub(crate) fn spawn_lsp_transport(
    spec: &LspServerSpec,
    workspace_root: &Path,
) -> Result<SpawnedLspTransport, String> {
    let mut cmd = build_lsp_command(spec, workspace_root);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning LSP `{}`: {e}", spec.name))?;
    let child_pid = child.id();
    let child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| "LSP child missing stdin".to_owned())?;
    let child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| "LSP child missing stdout".to_owned())?;
    let child_stderr = child.stderr.take();

    let (stdin_tx, stdin_rx) = mpsc::channel::<String>(STDIN_CHANNEL_CAP);
    let (shutdown_tx, shutdown_rx) = watch::channel(ShutdownSignal::Running);
    let (reaped_tx, reaped_rx) = watch::channel(false);
    let alive = Arc::new(AtomicBool::new(true));
    let shared = Arc::new(Mutex::new(LspSharedState::default()));
    let diag_notify = Arc::new(Notify::new());

    spawn_stdin_writer(child_stdin, stdin_rx, Arc::clone(&alive));
    spawn_stdout_reader(
        child_stdout,
        workspace_root.to_path_buf(),
        Arc::clone(&shared),
        Arc::clone(&diag_notify),
        Arc::clone(&alive),
        stdin_tx.clone(),
    );
    if let Some(stderr) = child_stderr {
        spawn_stderr_drain(stderr);
    }
    spawn_child_reaper(
        child,
        child_pid,
        shutdown_rx,
        reaped_tx,
        Arc::clone(&alive),
        Arc::clone(&shared),
    );

    Ok(SpawnedLspTransport {
        stdin_tx,
        shutdown_tx,
        reaped_rx,
        alive,
        shared,
        diag_notify,
    })
}

pub(crate) fn fail_all_pending(shared: &Arc<Mutex<LspSharedState>>, reason: &str) {
    let waiters: Vec<_> = {
        let mut st = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.pending.drain().map(|(_, tx)| tx).collect()
    };
    for tx in waiters {
        let _ = tx.send(Err(reason.to_owned()));
    }
}

fn spawn_stdin_writer(
    mut stdin: tokio::process::ChildStdin,
    mut rx: mpsc::Receiver<String>,
    alive: Arc<AtomicBool>,
) {
    tokio::spawn(async move {
        while let Some(body) = rx.recv().await {
            let frame = encode_lsp_frame(&body);
            if stdin.write_all(&frame).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
        alive.store(false, Ordering::Release);
    });
}

fn spawn_stdout_reader(
    mut stdout: tokio::process::ChildStdout,
    workspace_root: PathBuf,
    shared: Arc<Mutex<LspSharedState>>,
    diag_notify: Arc<Notify>,
    alive: Arc<AtomicBool>,
    stdin_tx: mpsc::Sender<String>,
) {
    tokio::spawn(async move {
        let mut buf = Vec::with_capacity(READ_CHUNK_BYTES);
        let mut chunk = vec![0u8; READ_CHUNK_BYTES];
        loop {
            match stdout.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    loop {
                        match try_decode_lsp_frame(&mut buf) {
                            Ok(Some(body)) => {
                                handle_inbound_lsp_frame(
                                    &body,
                                    &workspace_root,
                                    &shared,
                                    &diag_notify,
                                    &stdin_tx,
                                );
                            }
                            Ok(None) => break,
                            Err(err) => {
                                debug!(%err, "LSP frame decode error; closing reader");
                                alive.store(false, Ordering::Release);
                                fail_all_pending(&shared, "LSP framing error");
                                return;
                            }
                        }
                    }
                }
            }
        }
        alive.store(false, Ordering::Release);
        fail_all_pending(&shared, "LSP stdout closed");
    });
}

fn handle_inbound_lsp_frame(
    body: &str,
    workspace_root: &Path,
    shared: &Arc<Mutex<LspSharedState>>,
    diag_notify: &Notify,
    stdin_tx: &mpsc::Sender<String>,
) {
    let Ok(msg) = serde_json::from_str::<Value>(body) else {
        return;
    };
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id");

    // Server -> Client response to one of our pending requests.
    if method.is_none()
        && let Some(req_id) = id.and_then(Value::as_u64)
    {
        let tx = {
            let mut st = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.pending.remove(&req_id)
        };
        if let Some(waiter) = tx {
            let outcome = if let Some(err) = msg.get("error") {
                let err_msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("LSP request error")
                    .to_owned();
                Err(err_msg)
            } else {
                Ok(msg.get("result").cloned().unwrap_or(Value::Null))
            };
            let _ = waiter.send(outcome);
        }
        return;
    }

    // Server -> Client request (e.g. `workspace/configuration`, `client/registerCapability`):
    // reply with empty success so the server never stalls waiting on us.
    if method.is_some()
        && let Some(server_id) = id
        && !server_id.is_null()
    {
        let reply = json!({
            "jsonrpc": "2.0",
            "id": server_id,
            "result": Value::Null
        })
        .to_string();
        let _ = stdin_tx.try_send(reply);
        return;
    }

    // Server -> Client notification (`textDocument/publishDiagnostics`).
    if method == Some("textDocument/publishDiagnostics")
        && let Some(params) = msg.get("params")
        && let Some((rel_path, items)) = parse_publish_diagnostics(params, workspace_root)
    {
        {
            let mut st = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.record_published_diagnostics(rel_path, items);
        }
        diag_notify.notify_waiters();
    }
}

fn spawn_stderr_drain(mut stderr: tokio::process::ChildStderr) {
    tokio::spawn(async move {
        let mut sink = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut sink).await {
            if n == 0 {
                break;
            }
        }
    });
}

#[cfg(unix)]
fn kill_lsp_process_group(child_pid: Option<u32>) {
    if let Some(raw_pid) = child_pid
        .and_then(|id| i32::try_from(id).ok())
        .filter(|&pid| pid > 1)
        && let Some(pgid) = rustix::process::Pid::from_raw(raw_pid)
    {
        let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
    }
}

#[cfg(not(unix))]
fn kill_lsp_process_group(_child_pid: Option<u32>) {}

fn spawn_child_reaper(
    mut child: tokio::process::Child,
    child_pid: Option<u32>,
    mut shutdown_rx: watch::Receiver<ShutdownSignal>,
    reaped_tx: watch::Sender<bool>,
    alive: Arc<AtomicBool>,
    shared: Arc<Mutex<LspSharedState>>,
) {
    tokio::spawn(async move {
        tokio::select! {
            _ = child.wait() => {
                kill_lsp_process_group(child_pid);
            }
            res = shutdown_rx.changed() => {
                let graceful = res.is_ok() && *shutdown_rx.borrow() == ShutdownSignal::Graceful;
                let exited_cleanly = if graceful {
                    tokio::time::timeout(REAPER_GRACE_TIMEOUT, child.wait())
                        .await
                        .is_ok()
                } else {
                    false
                };
                kill_lsp_process_group(child_pid);
                if !exited_cleanly {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
        }
        alive.store(false, Ordering::Release);
        fail_all_pending(&shared, "LSP process exited");
        let _ = reaped_tx.send(true);
    });
}

pub(crate) fn build_initialize_params(workspace_root: &Path) -> Value {
    let root_uri = path_to_file_uri(workspace_root);
    let folder_name = workspace_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    json!({
        "processId": std::process::id(),
        "clientInfo": { "name": "redstart-server", "version": crate::SERVER_VERSION },
        "rootUri": root_uri,
        "workspaceFolders": [{ "uri": root_uri, "name": folder_name }],
        "capabilities": {
            "textDocument": {
                "synchronization": { "didSave": true },
                "publishDiagnostics": { "relatedInformation": false },
                "diagnostic": { "dynamicRegistration": false },
                "hover": { "contentFormat": ["markdown", "plaintext"] },
                "definition": { "linkSupport": true },
                "references": {},
                "documentSymbol": { "hierarchicalDocumentSymbolSupport": true }
            },
            "workspace": {
                "symbol": {},
                "workspaceFolders": true
            }
        }
    })
}

pub(crate) fn build_position_params(uri: &str, line: u32, col: u32) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "position": {
            "line": line.saturating_sub(1),
            "character": col.saturating_sub(1)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_lsp_command_strips_redstart_token() {
        let spec = LspServerSpec {
            language: "rust",
            name: "rust-analyzer".to_owned(),
            command: "rust-analyzer".to_owned(),
            args: Vec::new(),
        };
        let cmd = build_lsp_command(&spec, Path::new("."));
        let removed_token = cmd
            .as_std()
            .get_envs()
            .any(|(k, v)| k == "REDSTART_TOKEN" && v.is_none());
        assert!(
            removed_token,
            "LSP child command must explicitly remove REDSTART_TOKEN"
        );
    }

    #[test]
    fn shared_state_tracks_per_file_diagnostic_freshness() {
        let mut st = LspSharedState::default();
        st.record_doc_sync("src/a.rs");
        assert!(!st.is_diagnostics_fresh("src/a.rs"));

        // Publishing diagnostics for a different file does not mark src/a.rs fresh.
        st.record_published_diagnostics("src/b.rs".to_owned(), Vec::new());
        assert!(!st.is_diagnostics_fresh("src/a.rs"));
        assert!(st.is_diagnostics_fresh("src/b.rs"));

        // Publishing empty diagnostics for src/a.rs marks it fresh even with 0 errors.
        st.record_published_diagnostics("src/a.rs".to_owned(), Vec::new());
        assert!(st.is_diagnostics_fresh("src/a.rs"));

        // A subsequent document edit invalidates freshness until a newer publish arrives.
        st.record_doc_sync("src/a.rs");
        assert!(!st.is_diagnostics_fresh("src/a.rs"));
        st.record_published_diagnostics("src/a.rs".to_owned(), Vec::new());
        assert!(st.is_diagnostics_fresh("src/a.rs"));
    }
}
