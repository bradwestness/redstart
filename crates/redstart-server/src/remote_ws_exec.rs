//! Host A jailed workspace executor for reverse `ws_*` MCP calls (`ws_read`, `ws_edit`,
//! `ws_write`, plus delegation to [`crate::remote_ws_search`] for search/exec/git).

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::watch;

use crate::remote_tunnel_client_core::WsRpcHandler;
use crate::remote_tunnel_host_core::WsRpcOutcome;
use crate::remote_ws_search::{
    exec_ws_exec, exec_ws_git_diff, exec_ws_git_status, exec_ws_glob, exec_ws_grep,
};
use crate::workspace::{
    read_regular_file_bounded, resolve_contained_path_async, validate_relative_path,
};
const MAX_READ_BYTES: usize = 128 * 1024;
const MAX_WRITE_BYTES: usize = 512 * 1024;
const MAX_DIR_ENTRIES: usize = 200;
const MAX_SESSION_CWDS: usize = 256;

struct ExecutorCwdState {
    default_cwd: PathBuf,
    session_cwds: HashMap<String, PathBuf>,
    session_cwd_order: VecDeque<String>,
}

/// Host A workspace executor bound to one or more session `cwd` roots.
#[derive(Clone)]
pub struct RemoteWsExecutor {
    cwd_state: Arc<Mutex<ExecutorCwdState>>,
}

impl RemoteWsExecutor {
    #[must_use]
    pub fn new(default_cwd: PathBuf) -> Self {
        Self {
            cwd_state: Arc::new(Mutex::new(ExecutorCwdState {
                default_cwd,
                session_cwds: HashMap::new(),
                session_cwd_order: VecDeque::new(),
            })),
        }
    }

    pub fn set_default_cwd(&self, cwd: PathBuf) {
        self.cwd_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .default_cwd = cwd;
    }

    pub fn bind_session_cwd(&self, session_id: String, cwd: PathBuf) {
        let mut state = self
            .cwd_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = state.session_cwds.get_mut(&session_id) {
            *slot = cwd;
            return;
        }
        while state.session_cwds.len() >= MAX_SESSION_CWDS {
            if let Some(evict) = state.session_cwd_order.pop_front() {
                state.session_cwds.remove(&evict);
            } else {
                break;
            }
        }
        state.session_cwd_order.push_back(session_id.clone());
        state.session_cwds.insert(session_id, cwd);
    }

    pub fn clear_session_cwds(&self) {
        let mut state = self
            .cwd_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.session_cwds.clear();
        state.session_cwd_order.clear();
    }

    #[must_use]
    pub fn resolve_cwd(&self, session_id: Option<&str>) -> PathBuf {
        let state = self
            .cwd_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(sid) = session_id
            && let Some(found) = state.session_cwds.get(sid)
        {
            return found.clone();
        }
        state.default_cwd.clone()
    }
}

impl WsRpcHandler for RemoteWsExecutor {
    fn execute(
        &self,
        session_id: Option<String>,
        tool: String,
        args: Value,
        cancel_rx: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = WsRpcOutcome> + Send>> {
        let cwd = self.resolve_cwd(session_id.as_deref());
        Box::pin(async move {
            match tool.as_str() {
                "ws_read" => exec_ws_read(&cwd, &args).await,
                "ws_edit" => exec_ws_edit(&cwd, &args).await,
                "ws_write" => exec_ws_write(&cwd, &args).await,
                "ws_grep" => exec_ws_grep(&cwd, &args).await,
                "ws_glob" => exec_ws_glob(&cwd, &args).await,
                "ws_exec" => exec_ws_exec(&cwd, &args, cancel_rx).await,
                "ws_git_status" => exec_ws_git_status(&cwd).await,
                "ws_git_diff" => exec_ws_git_diff(&cwd, &args).await,
                _ => WsRpcOutcome::err(format!("unsupported remote workspace tool: {tool}")),
            }
        })
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn u64_arg(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}

async fn exec_ws_read(cwd: &Path, args: &Value) -> WsRpcOutcome {
    let raw_path = str_arg(args, "path").unwrap_or(".").trim();
    let target = if raw_path.is_empty() || raw_path == "." {
        match tokio::fs::canonicalize(cwd).await {
            Ok(p) => p,
            Err(err) => return WsRpcOutcome::err(format!("invalid workspace root: {err}")),
        }
    } else {
        match resolve_contained_path_async(cwd, raw_path).await {
            Ok(p) => p,
            Err(err) => return WsRpcOutcome::err(err),
        }
    };

    let Ok(meta) = tokio::fs::metadata(&target).await else {
        return WsRpcOutcome::err(format!("path not found: {raw_path}"));
    };
    if meta.is_dir() {
        return list_dir_entries(&target, raw_path).await;
    }

    let (bytes, truncated, size_bytes) =
        match read_regular_file_bounded(&target, MAX_READ_BYTES).await {
            Ok(v) => v,
            Err(err) => return WsRpcOutcome::err(err),
        };
    if bytes.contains(&0) {
        return WsRpcOutcome::err(format!(
            "binary file cannot be read as text ({size_bytes} bytes)"
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    let start = u64_arg(args, "start_line")
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(1)
        .max(1);
    let end = u64_arg(args, "end_line")
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(total_lines.max(1))
        .min(total_lines);
    let mut rendered = String::new();
    if start <= end && total_lines > 0 {
        for (idx, line) in lines[(start - 1)..end].iter().enumerate() {
            use std::fmt::Write as _;
            let _ = writeln!(rendered, "{}:{line}", start + idx);
        }
    }
    WsRpcOutcome::ok(json!({
        "path": raw_path,
        "kind": "file",
        "start_line": start,
        "end_line": end,
        "total_lines": total_lines,
        "truncated": truncated,
        "text": rendered,
    }))
}

async fn list_dir_entries(dir: &Path, display_path: &str) -> WsRpcOutcome {
    let mut rd = match tokio::fs::read_dir(dir).await {
        Ok(rd) => rd,
        Err(err) => return WsRpcOutcome::err(format!("failed listing directory: {err}")),
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    while let Ok(Some(entry)) = rd.next_entry().await {
        if entries.len() >= MAX_DIR_ENTRIES {
            truncated = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().await.is_ok_and(|t| t.is_dir());
        entries.push(if is_dir { format!("{name}/") } else { name });
    }
    entries.sort();
    WsRpcOutcome::ok(json!({
        "path": display_path,
        "kind": "directory",
        "entries": entries,
        "truncated": truncated,
        "text": entries.join("\n"),
    }))
}

async fn resolve_write_target_inside_cwd(cwd: &Path, rel_path: &str) -> Result<PathBuf, String> {
    validate_relative_path(rel_path)?;
    let canonical_cwd = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|err| format!("invalid workspace root: {err}"))?;
    let mut cur = canonical_cwd.clone();
    let rel_components: Vec<Component<'_>> = Path::new(rel_path).components().collect();
    for (idx, comp) in rel_components.iter().enumerate() {
        let Component::Normal(seg) = comp else {
            continue;
        };
        cur.push(seg);
        let is_last = idx + 1 == rel_components.len();
        if let Ok(meta) = tokio::fs::symlink_metadata(&cur).await {
            if meta.file_type().is_symlink() {
                return Err("refusing to write through symlink".to_owned());
            }
            let canon = tokio::fs::canonicalize(&cur)
                .await
                .map_err(|err| format!("path resolution failed: {err}"))?;
            if !canon.starts_with(&canonical_cwd) {
                return Err("path escapes workspace root".to_owned());
            }
            if is_last && !meta.file_type().is_file() {
                return Err("target path is not a regular file".to_owned());
            }
        } else if !is_last {
            tokio::fs::create_dir(&cur)
                .await
                .map_err(|err| format!("failed creating parent directory: {err}"))?;
        }
    }
    if !cur.starts_with(&canonical_cwd) {
        return Err("path escapes workspace root".to_owned());
    }
    Ok(cur)
}

async fn atomic_write_file(target: &Path, content: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "target has no parent directory".to_owned())?;
    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix = format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        rand_bytes[0],
        rand_bytes[1],
        rand_bytes[2],
        rand_bytes[3],
        rand_bytes[4],
        rand_bytes[5],
        rand_bytes[6],
        rand_bytes[7]
    );
    let tmp_name = format!(
        ".{}.redstart-tmp-{suffix}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
    );
    let tmp_path = parent.join(tmp_name);
    if let Err(err) = tokio::fs::write(&tmp_path, content).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(format!("failed writing temp file: {err}"));
    }
    if let Err(err) = tokio::fs::rename(&tmp_path, target).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(format!("failed replacing target file: {err}"));
    }
    Ok(())
}

async fn exec_ws_edit(cwd: &Path, args: &Value) -> WsRpcOutcome {
    let Some(rel_path) = str_arg(args, "path")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return WsRpcOutcome::err("missing required `path` argument");
    };
    let Some(old_text) = str_arg(args, "old_text") else {
        return WsRpcOutcome::err("missing required `old_text` argument");
    };
    let Some(new_text) = str_arg(args, "new_text") else {
        return WsRpcOutcome::err("missing required `new_text` argument");
    };
    if old_text.is_empty() {
        return WsRpcOutcome::err(
            "`old_text` must be non-empty; use `ws_write` for whole-file writes",
        );
    }

    let target = match resolve_contained_path_async(cwd, rel_path).await {
        Ok(p) => p,
        Err(err) => return WsRpcOutcome::err(err),
    };
    let (bytes, truncated, _) = match read_regular_file_bounded(&target, MAX_WRITE_BYTES).await {
        Ok(v) => v,
        Err(err) => return WsRpcOutcome::err(err),
    };
    if truncated {
        return WsRpcOutcome::err(format!("file exceeds {MAX_WRITE_BYTES}-byte edit limit"));
    }
    let Ok(existing) = String::from_utf8(bytes) else {
        return WsRpcOutcome::err("target file is not valid UTF-8");
    };
    let matches = existing.match_indices(old_text).count();
    if matches == 0 {
        return WsRpcOutcome::err("`old_text` not found in target file");
    }
    if matches > 1 {
        return WsRpcOutcome::err(format!(
            "`old_text` matched {matches} locations; include more surrounding context"
        ));
    }
    let updated = existing.replacen(old_text, new_text, 1);
    if updated.len() > MAX_WRITE_BYTES {
        return WsRpcOutcome::err(format!(
            "resulting file exceeds {MAX_WRITE_BYTES}-byte limit"
        ));
    }
    if let Err(err) = atomic_write_file(&target, updated.as_bytes()).await {
        return WsRpcOutcome::err(err);
    }
    let diff = format_compact_diff(rel_path, old_text, new_text);
    WsRpcOutcome::ok(json!({
        "path": rel_path,
        "old_text": old_text,
        "new_text": new_text,
        "diff": diff,
        "text": diff,
    }))
}

async fn exec_ws_write(cwd: &Path, args: &Value) -> WsRpcOutcome {
    let Some(rel_path) = str_arg(args, "path")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return WsRpcOutcome::err("missing required `path` argument");
    };
    let Some(content) = str_arg(args, "content") else {
        return WsRpcOutcome::err("missing required `content` argument");
    };
    if content.len() > MAX_WRITE_BYTES {
        return WsRpcOutcome::err(format!("content exceeds {MAX_WRITE_BYTES}-byte limit"));
    }
    let target = match resolve_write_target_inside_cwd(cwd, rel_path).await {
        Ok(p) => p,
        Err(err) => return WsRpcOutcome::err(err),
    };
    let prev = read_regular_file_bounded(&target, MAX_WRITE_BYTES)
        .await
        .ok()
        .and_then(|(b, trunc, _)| (!trunc).then(|| String::from_utf8(b).ok()).flatten());
    if let Err(err) = atomic_write_file(&target, content.as_bytes()).await {
        return WsRpcOutcome::err(err);
    }
    WsRpcOutcome::ok(json!({
        "path": rel_path,
        "bytes_written": content.len(),
        "created": prev.is_none(),
        "old_text": prev.unwrap_or_default(),
        "new_text": content,
        "text": format!("Wrote {} bytes to {rel_path}", content.len()),
    }))
}

fn format_compact_diff(path: &str, old_text: &str, new_text: &str) -> String {
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    for line in old_text.lines() {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in new_text.lines() {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_session_cwd_fifo_evicts_oldest_and_falls_back_to_default() {
        let exec = RemoteWsExecutor::new(PathBuf::from("/default"));
        for i in 0..=MAX_SESSION_CWDS {
            exec.bind_session_cwd(format!("s-{i}"), PathBuf::from(format!("/repo/{i}")));
        }
        assert_eq!(exec.resolve_cwd(Some("s-0")), PathBuf::from("/default"));
        assert_eq!(exec.resolve_cwd(Some("s-1")), PathBuf::from("/repo/1"));
        assert_eq!(
            exec.resolve_cwd(Some(&format!("s-{MAX_SESSION_CWDS}"))),
            PathBuf::from(format!("/repo/{MAX_SESSION_CWDS}"))
        );

        exec.set_default_cwd(PathBuf::from("/new-default"));
        exec.clear_session_cwds();
        assert_eq!(exec.resolve_cwd(Some("s-1")), PathBuf::from("/new-default"));
    }
}
