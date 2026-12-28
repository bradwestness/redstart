use std::collections::HashMap;
use std::path::Path;

use axum::Json;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::process::Command;

pub(crate) use crate::git_status_parse::{
    GitFileAttrs, count_text_lines, normalize_status_paths_for_prefix, parse_check_attr_z,
    parse_name_status_z, parse_numstat_z, parse_porcelain_z_status, strip_repo_prefix,
    trim_incomplete_nul_record,
};
#[cfg(test)]
pub(crate) use crate::git_status_parse::{parse_numstat, parse_porcelain_status};
use crate::workspace::{
    is_likely_binary, read_regular_file_bounded, resolve_contained_path_async,
    run_git_stdout_bounded,
};
use crate::workspace_cmd::{GIT_COMMAND_TIMEOUT, run_command_stdout_with_stdin_bounded};

const MAX_GIT_STATUS_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_GIT_STATUS_FILES: usize = 2_000;
const MAX_UNTRACKED_STAT_FILES: usize = 128;
const MAX_UNTRACKED_LINE_BYTES: usize = 256 * 1024;

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitFileChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub added: u32,
    pub removed: u32,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub generated: bool,
    #[serde(default)]
    pub vendored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitStatusResponse {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<GitFileChange>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NumstatEntry {
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
}

fn empty_git_status() -> GitStatusResponse {
    GitStatusResponse {
        is_repo: false,
        branch: None,
        ahead: 0,
        behind: 0,
        files: Vec::new(),
    }
}

async fn git_repo_prefix(cwd: &Path) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(["rev-parse", "--show-prefix"]);
    let (bytes, truncated) = run_git_stdout_bounded(cmd, 64 * 1024).await.ok()?;
    if truncated {
        return None;
    }
    let trimmed = String::from_utf8_lossy(&bytes)
        .trim_end_matches(['\r', '\n'])
        .replace('\\', "/");
    Some(if trimmed.is_empty() || trimmed.ends_with('/') {
        trimmed
    } else {
        format!("{trimmed}/")
    })
}

async fn fetch_git_numstats(cwd: &Path, prefix: &str) -> HashMap<String, NumstatEntry> {
    let mut numstats: HashMap<String, NumstatEntry> = HashMap::new();
    for args in [
        ["-c", "diff.relative=false", "diff", "--numstat", "-z"].as_slice(),
        [
            "-c",
            "diff.relative=false",
            "diff",
            "--cached",
            "--numstat",
            "-z",
        ]
        .as_slice(),
    ] {
        let mut diff_cmd = Command::new("git");
        diff_cmd.arg("-C").arg(cwd).args(args);
        if !prefix.is_empty() {
            diff_cmd.args(["--", "."]);
        }
        if let Ok((diff_bytes, diff_truncated)) =
            run_git_stdout_bounded(diff_cmd, MAX_GIT_STATUS_BYTES).await
        {
            let usable_diff = if diff_truncated {
                trim_incomplete_nul_record(&diff_bytes)
            } else {
                diff_bytes.as_slice()
            };
            for (raw_path, stat) in parse_numstat_z(usable_diff) {
                let Some(path) = strip_repo_prefix(&raw_path, prefix) else {
                    continue;
                };
                let entry = numstats.entry(path).or_default();
                entry.added = entry.added.saturating_add(stat.added);
                entry.removed = entry.removed.saturating_add(stat.removed);
                entry.binary |= stat.binary;
            }
        }
    }
    numstats
}

/// Collects git branch, ahead/behind counts, and changed file list with accurate line/binary stats,
/// rename origin paths, distinct index/worktree statuses, and expanded untracked files.
pub async fn git_status_summary(cwd: &Path) -> GitStatusResponse {
    let Some(prefix) = git_repo_prefix(cwd).await else {
        return empty_git_status();
    };
    let mut status_cmd = Command::new("git");
    status_cmd
        .arg("-C")
        .arg(cwd)
        .args(["status", "--porcelain=v1", "-b", "-uall", "-z"]);
    if !prefix.is_empty() {
        status_cmd.args(["--", "."]);
    }
    let Ok((stdout_bytes, status_truncated)) =
        run_git_stdout_bounded(status_cmd, MAX_GIT_STATUS_BYTES).await
    else {
        return empty_git_status();
    };
    let usable_bytes = if status_truncated {
        trim_incomplete_nul_record(&stdout_bytes)
    } else {
        stdout_bytes.as_slice()
    };
    let mut parsed = parse_porcelain_z_status(usable_bytes);
    if !prefix.is_empty() {
        normalize_status_paths_for_prefix(&mut parsed.files, &prefix);
    }
    if parsed.files.is_empty() {
        return parsed;
    }

    let (numstats, attrs_by_path) = tokio::join!(
        fetch_git_numstats(cwd, &prefix),
        fetch_git_file_attributes(cwd, &parsed.files),
    );

    let mut untracked_inspected = 0usize;
    for file in &mut parsed.files {
        let attrs = attrs_by_path.get(&file.path);
        file.generated = attrs.is_some_and(|a| a.generated);
        file.vendored = attrs.is_some_and(|a| a.vendored);
        let forced_binary = attrs.is_some_and(|a| a.binary_or_no_diff);
        if forced_binary {
            file.binary = true;
            file.added = 0;
            file.removed = 0;
        } else if file.status == "??" {
            if untracked_inspected < MAX_UNTRACKED_STAT_FILES {
                untracked_inspected += 1;
                if let Some((added, binary)) = count_untracked_file_stats(cwd, &file.path).await {
                    file.added = added;
                    file.binary = binary;
                }
            }
        } else if let Some(stat) = numstats.get(&file.path) {
            file.added = stat.added;
            file.removed = stat.removed;
            file.binary = stat.binary;
        }
    }
    parsed
}

async fn fetch_git_file_attributes(
    cwd: &Path,
    files: &[GitFileChange],
) -> HashMap<String, GitFileAttrs> {
    if files.is_empty() {
        return HashMap::new();
    }
    let mut stdin_bytes = Vec::with_capacity(files.len() * 32);
    for file in files {
        if !file.path.is_empty() && !file.path.contains('\0') {
            stdin_bytes.extend_from_slice(file.path.as_bytes());
            stdin_bytes.push(0);
        }
    }
    if stdin_bytes.is_empty() {
        return HashMap::new();
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args([
        "check-attr",
        "--stdin",
        "-z",
        "linguist-generated",
        "linguist-vendored",
        "binary",
        "diff",
    ]);
    let Ok((stdout, truncated)) = run_command_stdout_with_stdin_bounded(
        cmd,
        stdin_bytes,
        MAX_GIT_STATUS_BYTES,
        GIT_COMMAND_TIMEOUT,
    )
    .await
    else {
        return HashMap::new();
    };
    let usable = if truncated {
        trim_incomplete_nul_record(&stdout)
    } else {
        stdout.as_slice()
    };
    parse_check_attr_z(usable)
}

/// Evaluates `linguist-language`, `binary`, and `diff` attributes for a single workspace path.
pub(crate) async fn fetch_git_single_file_attrs(cwd: &Path, rel_path: &str) -> GitFileAttrs {
    if rel_path.is_empty() || rel_path.contains('\0') {
        return GitFileAttrs::default();
    }
    let mut stdin_bytes = Vec::with_capacity(rel_path.len() + 1);
    stdin_bytes.extend_from_slice(rel_path.as_bytes());
    stdin_bytes.push(0);
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args([
        "check-attr",
        "--stdin",
        "-z",
        "linguist-language",
        "binary",
        "diff",
    ]);
    let Ok((stdout, truncated)) =
        run_command_stdout_with_stdin_bounded(cmd, stdin_bytes, 64 * 1024, GIT_COMMAND_TIMEOUT)
            .await
    else {
        return GitFileAttrs::default();
    };
    let usable = if truncated {
        trim_incomplete_nul_record(&stdout)
    } else {
        stdout.as_slice()
    };
    parse_check_attr_z(usable)
        .remove(rel_path)
        .unwrap_or_default()
}

async fn count_untracked_file_stats(cwd: &Path, rel_path: &str) -> Option<(u32, bool)> {
    let resolved = resolve_contained_path_async(cwd, rel_path).await.ok()?;
    let (bytes, _truncated, _size) = read_regular_file_bounded(&resolved, MAX_UNTRACKED_LINE_BYTES)
        .await
        .ok()?;
    if is_likely_binary(rel_path, &bytes) {
        return Some((0, true));
    }
    let lines = count_text_lines(&bytes);
    Some((u32::try_from(lines).unwrap_or(u32::MAX), false))
}

/// Computes a deterministic weak HTTP `ETag` for a [`GitStatusResponse`] snapshot.
#[must_use]
pub fn git_status_etag(status: &GitStatusResponse) -> String {
    let serialized = serde_json::to_vec(status).unwrap_or_default();
    let digest = Sha256::digest(&serialized);
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("W/\"{hex}\"")
}

/// Returns `true` when the request's `If-None-Match` header matches `etag` (RFC 9110 weak comparison).
#[must_use]
pub fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    let target = strip_weak_prefix(etag.trim());
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .any(|candidate| candidate == "*" || strip_weak_prefix(candidate) == target)
}

fn strip_weak_prefix(tag: &str) -> &str {
    tag.strip_prefix("W/").unwrap_or(tag)
}

fn apply_etag_headers(resp: &mut Response, etag: &str) {
    if let Ok(val) = HeaderValue::from_str(etag) {
        resp.headers_mut().insert(header::ETAG, val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
}

/// Builds a conditional JSON response (`200 OK` or `304 Not Modified`) for `/workspace/git`.
pub async fn git_status_json_response(headers: &HeaderMap, cwd: &Path) -> Response {
    let status = git_status_summary(cwd).await;
    let etag = git_status_etag(&status);
    let mut resp = if etag_matches(headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(status).into_response()
    };
    apply_etag_headers(&mut resp, &etag);
    resp
}

/// Builds a conditional HTML partial response (`200 OK` or `304 Not Modified`) for `/partials/git-changes`.
pub async fn git_changes_partial_response(headers: &HeaderMap, cwd: &Path) -> Response {
    let status = git_status_summary(cwd).await;
    let etag = git_status_etag(&status);
    let mut resp = if etag_matches(headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        crate::web_git_changes::render_git_changes_panel(&status).into_response()
    };
    apply_etag_headers(&mut resp, &etag);
    resp
}

#[cfg(test)]
#[path = "git_status_tests.rs"]
mod tests;
