//! Pure JSON parsers and URL safety validation for `/workspace/git*` responses.

use reqwest::Url;
use serde_json::{Value, json};

use super::git_actions_models::{
    CoreGitActionResult, CoreGitBranchEntry, CoreGitRepoMeta, CoreGitStashEntry,
    CoreRemoteActionUrl,
};
use crate::http_client::{has_forbidden_url_chars, raw_authority_has_at};
use crate::workspace_api_models::{CoreGitFileChange, CoreGitStatus};
use crate::workspace_api_parse::{opt_bool, opt_i32, opt_str_or, opt_trimmed};

const MAX_GIT_BRANCHES: usize = 512;
const MAX_GIT_STASHES: usize = 256;
const MAX_GIT_REMOTES: usize = 64;
const MAX_GIT_FILES: usize = 4_096;
const MAX_REMOTE_URLS: usize = 16;

/// Returns `true` if `raw_url` is a safe `https://` or loopback `http://` URL without userinfo.
#[uniffi::export]
#[must_use]
pub fn core_is_safe_remote_action_url(raw_url: &str) -> bool {
    if raw_url.chars().any(char::is_control) {
        return false;
    }
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || has_forbidden_url_chars(trimmed) || raw_authority_has_at(trimmed) {
        return false;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    match parsed.scheme() {
        "https" => true,
        "http" => matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]"),
        _ => false,
    }
}

/// Parses `GET /workspace/git/meta` JSON into a [`CoreGitRepoMeta`].
#[uniffi::export]
#[must_use]
pub fn core_parse_git_repo_meta(raw_json: &str) -> Option<CoreGitRepoMeta> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let remotes = obj
        .get("remotes")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_GIT_REMOTES)
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        });
    let branches = obj
        .get("branches")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_GIT_BRANCHES)
                .filter(|v| v.is_object())
                .filter_map(|b| {
                    let name = opt_trimmed(b, "name")?;
                    Some(CoreGitBranchEntry {
                        name,
                        is_current: opt_bool(b, "is_current", false),
                        upstream: opt_trimmed(b, "upstream"),
                        ahead: opt_i32(b, "ahead", 0),
                        behind: opt_i32(b, "behind", 0),
                    })
                })
                .collect()
        });
    let stashes = obj
        .get("stashes")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_GIT_STASHES)
                .enumerate()
                .filter(|(_, v)| v.is_object())
                .filter_map(|(i, s)| {
                    let ref_name = opt_trimmed(s, "ref_name")?;
                    let default_idx = i32::try_from(i).unwrap_or(i32::MAX);
                    Some(CoreGitStashEntry {
                        ref_name,
                        index: opt_i32(s, "index", default_idx),
                        message: opt_str_or(s, "message", "").trim().to_owned(),
                        age: opt_str_or(s, "age", "").trim().to_owned(),
                    })
                })
                .collect()
        });
    Some(CoreGitRepoMeta {
        is_repo: opt_bool(&obj, "is_repo", false),
        repo_root: opt_trimmed(&obj, "repo_root"),
        branch: opt_trimmed(&obj, "branch"),
        detached: opt_bool(&obj, "detached", false),
        upstream: opt_trimmed(&obj, "upstream"),
        remotes,
        ahead: opt_i32(&obj, "ahead", 0),
        behind: opt_i32(&obj, "behind", 0),
        branches,
        stashes,
        staged_count: opt_i32(&obj, "staged_count", 0),
        unstaged_count: opt_i32(&obj, "unstaged_count", 0),
        untracked_count: opt_i32(&obj, "untracked_count", 0),
    })
}

/// Parses a `/workspace/git/*` POST JSON response into a [`CoreGitActionResult`].
#[uniffi::export]
#[must_use]
pub fn core_parse_git_action_result(raw_json: &str) -> Option<CoreGitActionResult> {
    let trimmed = raw_json.trim();
    let obj: Value = if trimmed.is_empty() {
        json!({})
    } else {
        serde_json::from_str(trimmed).ok()?
    };
    if !obj.is_object() {
        return None;
    }
    let remote_urls = obj
        .get("remote_urls")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_REMOTE_URLS)
                .filter(|v| v.is_object())
                .filter_map(|u| {
                    let raw = u.get("url")?.as_str()?;
                    if !core_is_safe_remote_action_url(raw) {
                        return None;
                    }
                    let url = raw.trim().to_owned();
                    let label =
                        opt_trimmed(u, "label").unwrap_or_else(|| "Open Pull Request".to_owned());
                    Some(CoreRemoteActionUrl { url, label })
                })
                .collect()
        });
    Some(CoreGitActionResult {
        ok: opt_bool(&obj, "ok", true),
        action: opt_str_or(&obj, "action", ""),
        summary: opt_str_or(&obj, "summary", "Git action completed."),
        output: opt_str_or(&obj, "output", ""),
        remote_urls,
    })
}

/// Parses `GET /workspace/git` JSON into a [`CoreGitStatus`].
#[uniffi::export]
#[must_use]
pub fn core_parse_git_status(raw_json: &str) -> Option<CoreGitStatus> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let files = obj
        .get("files")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_GIT_FILES)
                .filter(|v| v.is_object())
                .filter_map(|o| {
                    let path = o.get("path").and_then(Value::as_str)?;
                    if path.trim().is_empty() {
                        return None;
                    }
                    Some(CoreGitFileChange {
                        path: path.to_owned(),
                        status: opt_str_or(o, "status", "M"),
                        staged: opt_bool(o, "staged", false),
                        added: opt_i32(o, "added", 0),
                        removed: opt_i32(o, "removed", 0),
                        binary: opt_bool(o, "binary", false),
                        generated: opt_bool(o, "generated", false),
                        vendored: opt_bool(o, "vendored", false),
                        old_path: opt_trimmed(o, "old_path"),
                        index_status: opt_trimmed(o, "index_status"),
                        worktree_status: opt_trimmed(o, "worktree_status"),
                    })
                })
                .collect()
        });
    Some(CoreGitStatus {
        is_repo: opt_bool(&obj, "is_repo", false),
        branch: opt_trimmed(&obj, "branch"),
        ahead: opt_i32(&obj, "ahead", 0),
        behind: opt_i32(&obj, "behind", 0),
        files,
    })
}
