//! Host A jailed workspace search, shell execution, and git reverse `ws_*` handlers
//! (`ws_grep`, `ws_glob`, `ws_exec`, `ws_git_status`, `ws_git_diff`).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;

use crate::remote_tunnel_host_core::WsRpcOutcome;
use crate::workspace::{resolve_contained_path_async, validate_relative_path};
use crate::workspace_cmd::{GIT_COMMAND_TIMEOUT, GIT_PATCH_DIFF_FLAGS, run_command_output_bounded};

const MAX_GLOB_RESULTS: usize = 250;
const MAX_GLOB_WALK_FILES: usize = 10_000;
const MAX_GREP_BYTES: usize = 128 * 1024;
const MAX_EXEC_STDOUT_BYTES: usize = 128 * 1024;
const MAX_EXEC_STDERR_BYTES: usize = 32 * 1024;
const DEFAULT_EXEC_TIMEOUT_SECS: u64 = 30;
const MAX_EXEC_TIMEOUT_SECS: u64 = 120;
const MAX_DIFF_BYTES: usize = 128 * 1024;

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn u64_arg(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}

pub(crate) async fn exec_ws_grep(cwd: &Path, args: &Value) -> WsRpcOutcome {
    let Some(pattern) = str_arg(args, "pattern").filter(|s| !s.is_empty()) else {
        return WsRpcOutcome::err("missing required `pattern` argument");
    };
    let case_sensitive = args
        .get("case_sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let search_root = match str_arg(args, "path")
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
    {
        Some(rel) => match resolve_contained_path_async(cwd, rel).await {
            Ok(p) => p,
            Err(err) => return WsRpcOutcome::err(err),
        },
        None => match tokio::fs::canonicalize(cwd).await {
            Ok(p) => p,
            Err(err) => return WsRpcOutcome::err(format!("invalid workspace root: {err}")),
        },
    };

    let mut cmd = Command::new("rg");
    cmd.current_dir(cwd)
        .arg("--line-number")
        .arg("--no-heading")
        .arg("--color=never")
        .arg("--max-count=50");
    if !case_sensitive {
        cmd.arg("--ignore-case");
    }
    if let Some(glob) = str_arg(args, "glob")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.arg("--glob").arg(glob);
    }
    cmd.arg("--").arg(pattern).arg(&search_root);

    match run_rg_allowing_no_match(cmd, MAX_GREP_BYTES, Duration::from_secs(15)).await {
        Ok((stdout, truncated)) => WsRpcOutcome::ok(json!({
            "pattern": pattern,
            "truncated": truncated,
            "text": String::from_utf8_lossy(&stdout).into_owned(),
        })),
        Err(err) => WsRpcOutcome::err(format!("ws_grep failed: {err}")),
    }
}

async fn run_rg_allowing_no_match(
    mut cmd: Command,
    max_stdout: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, bool), String> {
    cmd.env_remove("REDSTART_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed spawning rg: {err}"))?;
    let pid = child.id();
    let out_task = spawn_bounded_reader(child.stdout.take(), max_stdout);
    let err_task = spawn_bounded_reader(child.stderr.take(), 8 * 1024);
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(s)) => s,
        Ok(Err(err)) => return Err(format!("rg wait failed: {err}")),
        Err(_) => {
            crate::terminal::terminate_child_tree(&mut child, pid).await;
            let _ = child.wait().await;
            out_task.abort();
            err_task.abort();
            return Err("rg timed out".to_owned());
        }
    };
    let mut out = drain_or_abort(out_task).await;
    let err_bytes = drain_or_abort(err_task).await;
    let code = status.code().unwrap_or(-1);
    if code == 0 || code == 1 {
        let truncated = out.len() > max_stdout;
        out.truncate(max_stdout);
        Ok((out, truncated))
    } else {
        let detail = String::from_utf8_lossy(&err_bytes).trim().to_owned();
        Err(if detail.is_empty() {
            format!("exit status {code}")
        } else {
            detail
        })
    }
}

async fn drain_or_abort(task: tokio::task::JoinHandle<Vec<u8>>) -> Vec<u8> {
    let mut handle = task;
    if let Ok(Ok(bytes)) = tokio::time::timeout(Duration::from_millis(250), &mut handle).await {
        bytes
    } else {
        handle.abort();
        Vec::new()
    }
}

pub(crate) async fn exec_ws_glob(cwd: &Path, args: &Value) -> WsRpcOutcome {
    let pattern = str_arg(args, "pattern").unwrap_or("*").trim().to_owned();
    let start_dir = match str_arg(args, "path")
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
    {
        Some(rel) => match resolve_contained_path_async(cwd, rel).await {
            Ok(p) => p,
            Err(err) => return WsRpcOutcome::err(err),
        },
        None => match tokio::fs::canonicalize(cwd).await {
            Ok(p) => p,
            Err(err) => return WsRpcOutcome::err(format!("invalid workspace root: {err}")),
        },
    };
    let canonical_root = match tokio::fs::canonicalize(cwd).await {
        Ok(p) => p,
        Err(err) => return WsRpcOutcome::err(format!("invalid workspace root: {err}")),
    };

    let res = tokio::task::spawn_blocking(move || {
        let mut stack = vec![start_dir];
        let mut matches = Vec::new();
        let mut visited = 0usize;
        let mut truncated = false;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                visited += 1;
                if visited > MAX_GLOB_WALK_FILES || matches.len() >= MAX_GLOB_RESULTS {
                    truncated = true;
                    break;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if ft.is_dir() {
                    if !matches!(name.as_str(), ".git" | "node_modules" | "target") {
                        stack.push(entry.path());
                    }
                    continue;
                }
                if let Ok(rel) = entry.path().strip_prefix(&canonical_root) {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    if glob_matches(&pattern, &rel_str) {
                        matches.push(rel_str);
                    }
                }
            }
            if truncated {
                break;
            }
        }
        matches.sort();
        (matches, truncated)
    })
    .await;

    match res {
        Ok((matches, truncated)) => WsRpcOutcome::ok(json!({
            "matches": matches,
            "truncated": truncated,
            "text": matches.join("\n"),
        })),
        Err(err) => WsRpcOutcome::err(format!("ws_glob worker failed: {err}")),
    }
}

fn glob_matches(pattern: &str, path: &str) -> bool {
    if pattern.is_empty() || pattern == "*" || pattern == "**" || pattern == "**/*" {
        return true;
    }
    if let Some(ext) = pattern.strip_prefix("**/") {
        return glob_matches(ext, path)
            || path
                .rsplit('/')
                .next()
                .is_some_and(|name| wildcard_match(ext, name));
    }
    wildcard_match(pattern, path)
        || path
            .rsplit('/')
            .next()
            .is_some_and(|name| wildcard_match(pattern, name))
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star_idx {
            pi = s + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn spawn_bounded_reader<R>(stream: Option<R>, max_bytes: usize) -> tokio::task::JoinHandle<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(s) = stream {
            let _ = s
                .take(u64::try_from(max_bytes + 1).unwrap_or(u64::MAX))
                .read_to_end(&mut buf)
                .await;
        }
        buf
    })
}

pub(crate) async fn exec_ws_exec(
    cwd: &Path,
    args: &Value,
    mut cancel_rx: watch::Receiver<bool>,
) -> WsRpcOutcome {
    let Some(command) = str_arg(args, "command")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return WsRpcOutcome::err("missing required `command` argument");
    };
    let timeout_secs = u64_arg(args, "timeout_secs")
        .unwrap_or(DEFAULT_EXEC_TIMEOUT_SECS)
        .clamp(1, MAX_EXEC_TIMEOUT_SECS);
    let canonical_cwd = match tokio::fs::canonicalize(cwd).await {
        Ok(p) => p,
        Err(err) => return WsRpcOutcome::err(format!("invalid workspace root: {err}")),
    };

    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(command);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command);
        c
    };

    cmd.current_dir(&canonical_cwd)
        .env_remove("REDSTART_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    if *cancel_rx.borrow() {
        return WsRpcOutcome::err("command cancelled");
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => return WsRpcOutcome::err(format!("failed spawning command: {err}")),
    };
    let child_pid = child.id();
    let out_task = spawn_bounded_reader(child.stdout.take(), MAX_EXEC_STDOUT_BYTES);
    let err_task = spawn_bounded_reader(child.stderr.take(), MAX_EXEC_STDERR_BYTES);

    let wait_res = tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()) => {
            match res {
                Ok(Ok(status)) => Ok(status.code().unwrap_or(-1)),
                Ok(Err(err)) => Err(format!("command wait failed: {err}")),
                Err(_) => {
                    crate::terminal::terminate_child_tree(&mut child, child_pid).await;
                    let _ = child.wait().await;
                    Err(format!("command timed out after {timeout_secs}s"))
                }
            }
        }
        () = async { let _ = cancel_rx.wait_for(|v| *v).await; } => {
            crate::terminal::terminate_child_tree(&mut child, child_pid).await;
            let _ = child.wait().await;
            Err("command cancelled".to_owned())
        }
    };

    let mut out_bytes = drain_or_abort(out_task).await;
    let mut err_bytes = drain_or_abort(err_task).await;
    let truncated =
        out_bytes.len() > MAX_EXEC_STDOUT_BYTES || err_bytes.len() > MAX_EXEC_STDERR_BYTES;
    out_bytes.truncate(MAX_EXEC_STDOUT_BYTES);
    err_bytes.truncate(MAX_EXEC_STDERR_BYTES);
    let stdout_str = String::from_utf8_lossy(&out_bytes).into_owned();
    let stderr_str = String::from_utf8_lossy(&err_bytes).into_owned();

    match wait_res {
        Ok(exit_code) => {
            let mut combined = stdout_str.clone();
            if !stderr_str.is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&stderr_str);
            }
            WsRpcOutcome::ok(json!({
                "command": command,
                "exit_code": exit_code,
                "stdout": stdout_str,
                "stderr": stderr_str,
                "truncated": truncated,
                "text": combined,
            }))
        }
        Err(msg) => WsRpcOutcome::err(msg),
    }
}

pub(crate) async fn exec_ws_git_status(cwd: &Path) -> WsRpcOutcome {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd).args(["status", "--short", "--branch"]);
    match run_command_output_bounded(cmd, MAX_DIFF_BYTES, 8 * 1024, GIT_COMMAND_TIMEOUT).await {
        Ok((stdout, _stderr, truncated)) => WsRpcOutcome::ok(json!({
            "truncated": truncated,
            "text": String::from_utf8_lossy(&stdout).into_owned(),
        })),
        Err(err) => WsRpcOutcome::err(format!("ws_git_status failed: {err}")),
    }
}

pub(crate) async fn exec_ws_git_diff(cwd: &Path, args: &Value) -> WsRpcOutcome {
    let staged = args.get("staged").and_then(Value::as_bool).unwrap_or(false);
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .args([
            "-c",
            "core.quotePath=false",
            "-c",
            "diff.relative=true",
            "--literal-pathspecs",
            "diff",
        ])
        .args(GIT_PATCH_DIFF_FLAGS);
    if staged {
        cmd.arg("--cached");
    }
    if let Some(rel) = str_arg(args, "path")
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
    {
        if let Err(err) = validate_relative_path(rel) {
            return WsRpcOutcome::err(err);
        }
        cmd.arg("--").arg(rel);
    }
    match run_command_output_bounded(cmd, MAX_DIFF_BYTES, 8 * 1024, GIT_COMMAND_TIMEOUT).await {
        Ok((stdout, _stderr, truncated)) => WsRpcOutcome::ok(json!({
            "truncated": truncated,
            "text": String::from_utf8_lossy(&stdout).into_owned(),
        })),
        Err(err) => WsRpcOutcome::err(format!("ws_git_diff failed: {err}")),
    }
}
