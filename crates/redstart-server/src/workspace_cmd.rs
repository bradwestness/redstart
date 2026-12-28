use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

pub(crate) const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const GPU_COMMAND_TIMEOUT: Duration = Duration::from_secs(4);
/// Canonical patch-rendering flags that override user `diff.noprefix`, `diff.mnemonicPrefix`,
/// `diff.external`, and `color.diff` configs so diff boundaries always use `a/... b/...`.
pub(crate) const GIT_PATCH_DIFF_FLAGS: &[&str] = &[
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];
const MAX_STDERR_BYTES: usize = 16 * 1024;
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Executes an external command with `stdin` closed, `REDSTART_TOKEN` stripped, `kill_on_drop`,
/// bounded stdout/stderr capture, and a hard wall-clock timeout that kills and reaps the child
/// process tree on timeout, truncation, or I/O error.
pub async fn run_command_stdout_bounded(
    cmd: Command,
    max_bytes: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, bool), String> {
    let (stdout, _stderr, truncated) =
        run_command_output_bounded(cmd, max_bytes, MAX_STDERR_BYTES, timeout).await?;
    Ok((stdout, truncated))
}

/// Executes an external command with `stdin` closed, `REDSTART_TOKEN` stripped, `kill_on_drop`,
/// bounded stdout and stderr capture, and a hard wall-clock timeout that kills and reaps the
/// child process tree on timeout, stdout truncation, or I/O error.
pub async fn run_command_output_bounded(
    mut cmd: Command,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, Vec<u8>, bool), String> {
    cmd.env_remove("REDSTART_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed spawning command: {err}"))?;
    let child_pid = child.id();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "command stdout not piped".to_owned())?;
    let stderr = child.stderr.take();

    let stderr_limit = u64::try_from(max_stderr_bytes).unwrap_or(16 * 1024);
    let mut stderr_task = tokio::spawn(async move {
        let mut err_buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(stderr_limit).read_to_end(&mut err_buf).await;
        }
        err_buf
    });

    let limit = u64::try_from(max_stdout_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    let mut out = Vec::new();

    let wait_result = tokio::time::timeout(timeout, async {
        stdout
            .take(limit)
            .read_to_end(&mut out)
            .await
            .map_err(|err| format!("failed reading command stdout: {err}"))?;

        if out.len() > max_stdout_bytes {
            out.truncate(max_stdout_bytes);
            terminate_and_reap(&mut child, child_pid).await;
            return Ok(None);
        }

        let status = child
            .wait()
            .await
            .map_err(|err| format!("failed waiting for command: {err}"))?;
        Ok(Some(status))
    })
    .await;

    match wait_result {
        Ok(Ok(None)) => {
            stderr_task.abort();
            Ok((out, Vec::new(), true))
        }
        Ok(Ok(Some(status))) => {
            let err_bytes = if let Ok(Ok(bytes)) =
                tokio::time::timeout(STDERR_DRAIN_TIMEOUT, &mut stderr_task).await
            {
                bytes
            } else {
                stderr_task.abort();
                Vec::new()
            };
            if !status.success() {
                let err_msg = String::from_utf8_lossy(&err_bytes).trim().to_owned();
                let detail = if err_msg.is_empty() {
                    format!("exit status {status}")
                } else {
                    err_msg
                };
                return Err(detail);
            }
            Ok((out, err_bytes, false))
        }
        Ok(Err(err)) => {
            terminate_and_reap(&mut child, child_pid).await;
            stderr_task.abort();
            Err(err)
        }
        Err(_) => {
            terminate_and_reap(&mut child, child_pid).await;
            stderr_task.abort();
            Err(format!("command timed out after {}ms", timeout.as_millis()))
        }
    }
}

pub(crate) async fn run_git_stdout_bounded(
    cmd: Command,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), String> {
    run_command_stdout_bounded(cmd, max_bytes, GIT_COMMAND_TIMEOUT).await
}

/// Executes a command while piping `stdin_bytes` concurrently to prevent OS pipe deadlocks,
/// enforcing bounded stdout capture, `REDSTART_TOKEN` scrubbing, and process-group teardown.
pub(crate) async fn run_command_stdout_with_stdin_bounded(
    mut cmd: Command,
    stdin_bytes: Vec<u8>,
    max_stdout_bytes: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, bool), String> {
    cmd.env_remove("REDSTART_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed spawning command: {err}"))?;
    let child_pid = child.id();
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "command stdin not piped".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "command stdout not piped".to_owned())?;
    let stderr = child.stderr.take();

    let stdin_task = tokio::spawn(async move {
        let _ = stdin.write_all(&stdin_bytes).await;
        let _ = stdin.shutdown().await;
    });
    let stderr_limit = u64::try_from(MAX_STDERR_BYTES).unwrap_or(16 * 1024);
    let stderr_task = tokio::spawn(async move {
        let mut err_buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(stderr_limit).read_to_end(&mut err_buf).await;
        }
        err_buf
    });

    let limit = u64::try_from(max_stdout_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    let mut out = Vec::new();
    let wait_result = tokio::time::timeout(timeout, async {
        stdout
            .take(limit)
            .read_to_end(&mut out)
            .await
            .map_err(|err| format!("failed reading command stdout: {err}"))?;
        if out.len() > max_stdout_bytes {
            out.truncate(max_stdout_bytes);
            terminate_and_reap(&mut child, child_pid).await;
            return Ok(None);
        }
        let status = child
            .wait()
            .await
            .map_err(|err| format!("failed waiting for command: {err}"))?;
        Ok(Some(status))
    })
    .await;

    stdin_task.abort();
    match wait_result {
        Ok(Ok(None)) => {
            stderr_task.abort();
            Ok((out, true))
        }
        Ok(Ok(Some(status))) => {
            stderr_task.abort();
            if !status.success() {
                return Err(format!("exit status {status}"));
            }
            Ok((out, false))
        }
        Ok(Err(err)) => {
            terminate_and_reap(&mut child, child_pid).await;
            stderr_task.abort();
            Err(err)
        }
        Err(_) => {
            terminate_and_reap(&mut child, child_pid).await;
            stderr_task.abort();
            Err(format!("command timed out after {}ms", timeout.as_millis()))
        }
    }
}

async fn terminate_and_reap(child: &mut tokio::process::Child, child_pid: Option<u32>) {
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
    let _ = child.wait().await;
}
