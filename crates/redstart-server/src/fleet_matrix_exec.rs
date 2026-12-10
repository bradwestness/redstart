//! Isolated command execution inside teleported worktrees and SHA-256-verified artifact pull-back.

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::process::Command;
use tokio::task::JoinHandle;

use crate::auth::{CapabilitySet, RequestAuth};
use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
pub(crate) use crate::fleet_matrix_artifacts::pull_and_verify_matrix_artifact;
use crate::fleet_matrix_types::{
    DEFAULT_MATRIX_TIMEOUT_SECS, MAX_MATRIX_ARTIFACTS_PER_LEG, MAX_MATRIX_COMMAND_BYTES,
    MAX_MATRIX_LOG_BYTES, MAX_MATRIX_TIMEOUT_SECS, MatrixExecArtifactDigest, MatrixExecRequest,
    MatrixExecResponse, MatrixFetchArtifactRequest,
};
use crate::fleet_store::FleetPeerRecord;
use crate::fleet_teleport_client::extract_json_error;
use crate::fleet_transfer::{MAX_TRANSFER_BYTES, sha256_hex, validate_relative_dest_path};
use crate::git_worktree_parse::WORKTREE_CONTAINER_DIR;
use crate::mcp_fleet::parse_fleet_hop;
use crate::workspace_download::{open_regular_file_hardened, resolve_contained_download_path};
use crate::worktree_teleport_types::normalize_canonical_path;
fn err_resp(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

/// Validates that `raw_wt` points to an existing managed `.redstart-worktrees/` directory.
pub(crate) async fn validate_managed_worktree_dir(raw_wt: &str) -> Result<PathBuf> {
    let trimmed = raw_wt.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.chars().any(char::is_control) {
        bail!("invalid worktree_path");
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || !path
            .components()
            .any(|c| c.as_os_str() == WORKTREE_CONTAINER_DIR)
    {
        bail!("worktree_path must be an absolute path inside {WORKTREE_CONTAINER_DIR}");
    }
    let canon = normalize_canonical_path(
        tokio::fs::canonicalize(&path)
            .await
            .context("teleported worktree directory does not exist")?,
    );
    if !canon.is_dir()
        || !canon
            .components()
            .any(|c| c.as_os_str() == WORKTREE_CONTAINER_DIR)
    {
        bail!("canonical worktree path escapes {WORKTREE_CONTAINER_DIR}");
    }
    Ok(canon)
}

/// Drains an async reader completely until EOF while retaining only the last `max_bytes`.
async fn drain_tail_bytes<R: AsyncRead + Unpin>(mut reader: R, max_bytes: usize) -> Vec<u8> {
    let mut ring: VecDeque<u8> = VecDeque::with_capacity(max_bytes.min(16 * 1024));
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if n >= max_bytes {
                    ring.clear();
                    ring.extend(&chunk[n - max_bytes..n]);
                } else {
                    let overflow = (ring.len() + n).saturating_sub(max_bytes);
                    for _ in 0..overflow {
                        let _ = ring.pop_front();
                    }
                    ring.extend(&chunk[..n]);
                }
            }
        }
    }
    ring.into_iter().collect()
}

/// RAII guard that kills the spawned Unix process group and aborts pipe-drainer tasks on drop/cancel.
struct MatrixProcGuard {
    pid: Option<u32>,
    tasks: Vec<JoinHandle<Vec<u8>>>,
    armed: bool,
}

impl MatrixProcGuard {
    fn kill_group(pid: Option<u32>) {
        #[cfg(unix)]
        if let Some(raw_pid) = pid
            && let Ok(raw_i32) = i32::try_from(raw_pid)
            && let Some(pgid) = rustix::process::Pid::from_raw(raw_i32)
        {
            let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
        }
        #[cfg(not(unix))]
        let _ = pid;
    }

    fn take_tasks(&mut self) -> Vec<JoinHandle<Vec<u8>>> {
        std::mem::take(&mut self.tasks)
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for MatrixProcGuard {
    fn drop(&mut self) {
        if self.armed {
            Self::kill_group(self.pid);
        }
        for handle in &self.tasks {
            handle.abort();
        }
    }
}

/// Runs a matrix shell command to completion (or timeout) while draining both stdout and stderr
/// to EOF into fixed-capacity tail buffers (never killing on output size, never causing SIGPIPE).
async fn run_matrix_shell_command(
    mut cmd: Command,
    timeout: Duration,
) -> Result<(Option<i32>, bool, String, String)> {
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .context("failed spawning matrix shell command")?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_task = tokio::spawn(async move {
        match stdout {
            Some(r) => drain_tail_bytes(r, MAX_MATRIX_LOG_BYTES).await,
            None => Vec::new(),
        }
    });
    let err_task = tokio::spawn(async move {
        match stderr {
            Some(r) => drain_tail_bytes(r, MAX_MATRIX_LOG_BYTES).await,
            None => Vec::new(),
        }
    });
    let mut guard = MatrixProcGuard {
        pid,
        tasks: vec![out_task, err_task],
        armed: true,
    };

    let (exit_code, timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => {
            guard.disarm();
            (status.code(), false)
        }
        Ok(Err(err)) => {
            MatrixProcGuard::kill_group(pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            guard.disarm();
            bail!("matrix command wait failed: {err}");
        }
        Err(_) => {
            MatrixProcGuard::kill_group(pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            guard.disarm();
            (None, true)
        }
    };

    let mut tasks = guard.take_tasks();
    let err_handle = tasks.pop();
    let out_handle = tasks.pop();
    let out_bytes = join_or_abort_drain(out_handle).await;
    let err_bytes = join_or_abort_drain(err_handle).await;

    Ok((
        exit_code,
        timed_out,
        String::from_utf8_lossy(&out_bytes).into_owned(),
        String::from_utf8_lossy(&err_bytes).into_owned(),
    ))
}

async fn join_or_abort_drain(handle: Option<JoinHandle<Vec<u8>>>) -> Vec<u8> {
    let Some(mut h) = handle else {
        return Vec::new();
    };
    if let Ok(Ok(bytes)) = tokio::time::timeout(Duration::from_secs(2), &mut h).await {
        bytes
    } else {
        h.abort();
        Vec::new()
    }
}

/// Executes a bounded shell command inside a validated managed worktree and hashes requested artifacts.
pub(crate) async fn execute_local_matrix_command(
    req: &MatrixExecRequest,
) -> Result<MatrixExecResponse> {
    let wt_dir = validate_managed_worktree_dir(&req.worktree_path).await?;
    let cmd_str = req.command.trim();
    if cmd_str.is_empty() || cmd_str.len() > MAX_MATRIX_COMMAND_BYTES {
        bail!("command must be 1..={MAX_MATRIX_COMMAND_BYTES} bytes");
    }
    let timeout_secs = if req.timeout_secs == 0 {
        DEFAULT_MATRIX_TIMEOUT_SECS
    } else {
        req.timeout_secs.clamp(5, MAX_MATRIX_TIMEOUT_SECS)
    };

    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd_str]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", cmd_str]);
        c
    };
    cmd.current_dir(&wt_dir);
    cmd.env_remove("REDSTART_TOKEN");
    cmd.env("CI", "true");
    cmd.env("REDSTART_MATRIX", "1");

    let started = Instant::now();
    let (exit_code, timed_out, stdout_tail, stderr_tail) =
        run_matrix_shell_command(cmd, Duration::from_secs(timeout_secs)).await?;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    let mut artifacts = Vec::new();
    for raw_rel in req.artifact_paths.iter().take(MAX_MATRIX_ARTIFACTS_PER_LEG) {
        let rel = raw_rel.trim();
        if rel.is_empty() {
            continue;
        }
        artifacts.push(inspect_worktree_artifact(&wt_dir, rel).await);
    }

    Ok(MatrixExecResponse {
        exit_code,
        timed_out,
        duration_ms,
        stdout_tail,
        stderr_tail,
        artifacts,
    })
}

async fn inspect_worktree_artifact(wt_dir: &Path, raw_rel: &str) -> MatrixExecArtifactDigest {
    match read_contained_artifact_bytes(wt_dir, raw_rel).await {
        Ok(bytes) => MatrixExecArtifactDigest {
            rel_path: raw_rel.to_owned(),
            sha256: Some(sha256_hex(&bytes)),
            bytes: bytes.len(),
            error: None,
        },
        Err(msg) => MatrixExecArtifactDigest {
            rel_path: raw_rel.to_owned(),
            sha256: None,
            bytes: 0,
            error: Some(msg),
        },
    }
}

pub(crate) async fn read_contained_artifact_bytes(
    wt_dir: &Path,
    raw_rel: &str,
) -> Result<Vec<u8>, String> {
    let rel = validate_relative_dest_path(raw_rel)?;
    let candidate = wt_dir.join(&rel);
    let candidate_str = candidate.to_string_lossy().into_owned();
    let resolved = resolve_contained_download_path(wt_dir, &candidate_str).await?;
    let (file, meta) = open_regular_file_hardened(&resolved).await?;
    let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    if size > MAX_TRANSFER_BYTES {
        return Err(format!(
            "artifact `{raw_rel}` ({size} bytes) exceeds {MAX_TRANSFER_BYTES} byte limit"
        ));
    }
    let mut buf = Vec::with_capacity(size.min(MAX_TRANSFER_BYTES));
    let mut limited = file.take((MAX_TRANSFER_BYTES as u64).saturating_add(1));
    limited
        .read_to_end(&mut buf)
        .await
        .map_err(|e| format!("failed reading artifact `{raw_rel}`: {e}"))?;
    if buf.len() > MAX_TRANSFER_BYTES {
        return Err(format!(
            "artifact `{raw_rel}` exceeds {MAX_TRANSFER_BYTES} byte limit"
        ));
    }
    Ok(buf)
}

/// `POST /api/fleet/matrix/exec` — executes a bounded build/test command in a teleported worktree.
pub(crate) async fn matrix_exec_handler(
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    axum::Json(req): axum::Json<MatrixExecRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(
        CapabilitySet::FLEET_EXEC
            .union(CapabilitySet::WORKSPACE)
            .union(CapabilitySet::HOST_OPS),
    ) {
        return err.into_response();
    }
    if parse_fleet_hop(&headers) > 1 {
        return err_resp(StatusCode::LOOP_DETECTED, "fleet matrix hop limit exceeded");
    }
    match execute_local_matrix_command(&req).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(err) => err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

/// `POST /api/fleet/matrix/fetch-artifact` — streams a single bounded artifact file with SHA-256 header.
pub(crate) async fn matrix_fetch_artifact_handler(
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    axum::Json(req): axum::Json<MatrixFetchArtifactRequest>,
) -> impl IntoResponse {
    if let Err(err) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::WORKSPACE)) {
        return err.into_response();
    }
    if parse_fleet_hop(&headers) > 1 {
        return err_resp(StatusCode::LOOP_DETECTED, "fleet matrix hop limit exceeded");
    }
    let wt_dir = match validate_managed_worktree_dir(&req.worktree_path).await {
        Ok(p) => p,
        Err(err) => return err_resp(StatusCode::BAD_REQUEST, err.to_string()),
    };
    let bytes = match read_contained_artifact_bytes(&wt_dir, &req.rel_path).await {
        Ok(b) => b,
        Err(msg) => return err_resp(StatusCode::BAD_REQUEST, msg),
    };
    let digest = sha256_hex(&bytes);
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(val) = HeaderValue::from_str(&digest) {
        resp_headers.insert(HeaderName::from_static("x-redstart-sha256"), val);
    }
    (StatusCode::OK, resp_headers, bytes).into_response()
}

/// Executes a matrix command on a remote peer over the tailnet.
pub(crate) async fn run_remote_matrix_command(
    peer: &FleetPeerRecord,
    self_host_id: &str,
    req: &MatrixExecRequest,
    next_hop: u8,
) -> Result<MatrixExecResponse> {
    let url = peer_endpoint_url(peer, "/api/fleet/matrix/exec")?;
    let mut headers = peer_headers(peer, Some(self_host_id))?;
    headers.insert(
        HeaderName::from_static("x-redstart-fleet-hop"),
        HeaderValue::from_str(&next_hop.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    let timeout = Duration::from_secs(req.timeout_secs.clamp(5, MAX_MATRIX_TIMEOUT_SECS) + 20);
    let resp = peer_http_client()
        .post(&url)
        .headers(headers)
        .json(req)
        .timeout(timeout)
        .send()
        .await
        .with_context(|| format!("failed executing matrix command on '{}'", peer.name))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, 512 * 1024).await?;
    if !status.is_success() {
        let msg = extract_json_error(&bytes).unwrap_or_else(|| format!("HTTP {status}"));
        bail!("peer '{}' matrix exec failed: {msg}", peer.name);
    }
    serde_json::from_slice(&bytes).context("invalid matrix exec JSON from peer")
}
