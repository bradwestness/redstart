//! Shared typed REST API client for `/workspace/*` git, files, dirs, diff, and commit endpoints.

use serde_json::Value;

use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, PREVIEW_READ_TIMEOUT_MS, core_http_get_bytes, core_http_get_json,
    percent_encode,
};
use crate::workspace_api_models::{
    CoreCommitDetail, CoreCommitFileStat, CoreDirectoryEntry, CoreDirectoryList,
    CoreFileNestingGroup, CoreFilePreview, CoreGitFileChange, CoreGitGraphCommit, CoreGitHistory,
    CoreGitStatus, CoreWorkspaceFiles,
};
use crate::workspace_api_parse::{
    opt_bool, opt_i32, opt_i64, opt_non_blank, opt_str_or, parse_edges, parse_i32_list,
    parse_semantic_highlight_value, parse_semantic_rail_row, parse_string_list,
};

/// Fetches `/workspace/git` status for `cwd`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_git_status(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
) -> Option<CoreGitStatus> {
    let qs = format!("cwd={}", percent_encode(cwd));
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/git",
        &qs,
        DEFAULT_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let files = obj
        .get("files")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let path = opt_non_blank(o, "path")?;
                    Some(CoreGitFileChange {
                        path,
                        status: opt_str_or(o, "status", "M"),
                        staged: opt_bool(o, "staged", false),
                        added: opt_i32(o, "added", 0),
                        removed: opt_i32(o, "removed", 0),
                        binary: opt_bool(o, "binary", false),
                        generated: opt_bool(o, "generated", false),
                        vendored: opt_bool(o, "vendored", false),
                        old_path: opt_non_blank(o, "old_path"),
                        index_status: opt_non_blank(o, "index_status"),
                        worktree_status: opt_non_blank(o, "worktree_status"),
                    })
                })
                .collect()
        });
    Some(CoreGitStatus {
        is_repo: opt_bool(&obj, "is_repo", false),
        branch: opt_non_blank(&obj, "branch"),
        ahead: opt_i32(&obj, "ahead", 0),
        behind: opt_i32(&obj, "behind", 0),
        files,
    })
}

/// Fetches `/workspace/history` multi-branch commit rail graph.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_git_history(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    path: Option<String>,
    include_checkpoints: bool,
) -> Option<CoreGitHistory> {
    let mut qs = format!("cwd={}", percent_encode(cwd));
    if let Some(p) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        qs.push_str("&path=");
        qs.push_str(&percent_encode(p));
    }
    if include_checkpoints {
        qs.push_str("&include_checkpoints=1");
    }
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/history",
        &qs,
        DEFAULT_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let commits = obj
        .get("commits")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter(|c| c.is_object())
                .map(|o| CoreGitGraphCommit {
                    hash: opt_str_or(o, "hash", ""),
                    short_hash: opt_str_or(o, "short_hash", ""),
                    parents: parse_string_list(o, "parents"),
                    author: opt_str_or(o, "author", ""),
                    timestamp: opt_i64(o, "timestamp", 0),
                    subject: opt_str_or(o, "subject", ""),
                    refs: parse_string_list(o, "refs"),
                    col: opt_i32(o, "col", 0),
                    color_idx: opt_i32(o, "color_idx", 0),
                    pass_through: parse_i32_list(o, "pass_through"),
                    in_edges: parse_edges(o, "in_edges"),
                    out_edges: parse_edges(o, "out_edges"),
                    rail: o.get("rail").and_then(parse_semantic_rail_row),
                })
                .collect()
        });
    Some(CoreGitHistory {
        is_repo: opt_bool(&obj, "is_repo", false),
        path: opt_non_blank(&obj, "path"),
        include_checkpoints: opt_bool(&obj, "include_checkpoints", include_checkpoints),
        max_lanes: opt_i32(&obj, "max_lanes", 1),
        commits,
        rail_palette: parse_string_list(&obj, "rail_palette"),
    })
}

/// Fetches `/workspace/commit` detail + highlighted diff for a commit hash.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_commit_diff(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    hash: &str,
    path: Option<String>,
) -> Option<CoreFilePreview> {
    let mut qs = format!("cwd={}&hash={}", percent_encode(cwd), percent_encode(hash));
    if let Some(p) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        qs.push_str("&path=");
        qs.push_str(&percent_encode(p));
    }
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/commit",
        &qs,
        PREVIEW_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let commit_hash = opt_non_blank(&obj, "hash").unwrap_or_else(|| hash.to_owned());
    let short_fallback: String = commit_hash.chars().take(7).collect();
    let files = obj
        .get("files")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let fpath = opt_non_blank(f, "path")?;
                    Some(CoreCommitFileStat {
                        path: fpath,
                        added: opt_i32(f, "added", 0),
                        removed: opt_i32(f, "removed", 0),
                        binary: opt_bool(f, "binary", false),
                        status: opt_non_blank(f, "status"),
                        old_path: opt_non_blank(f, "old_path"),
                    })
                })
                .collect()
        });
    let detail = if obj.get("subject").is_some() || obj.get("author").is_some() {
        Some(CoreCommitDetail {
            short_hash: opt_non_blank(&obj, "short_hash").unwrap_or_else(|| short_fallback.clone()),
            hash: commit_hash,
            parents: parse_string_list(&obj, "parents"),
            author: opt_str_or(&obj, "author", ""),
            author_email: opt_str_or(&obj, "author_email", ""),
            timestamp: opt_i64(&obj, "timestamp", 0),
            subject: opt_str_or(&obj, "subject", ""),
            body: opt_str_or(&obj, "body", ""),
            files,
        })
    } else {
        None
    };
    Some(CoreFilePreview {
        path: opt_non_blank(&obj, "path").unwrap_or(short_fallback),
        content: opt_str_or(&obj, "diff", ""),
        is_diff: true,
        truncated: opt_bool(&obj, "truncated", false),
        is_binary: false,
        mime_type: "text/plain".to_owned(),
        size_bytes: 0,
        raw_bytes: None,
        commit_detail: detail,
        highlight: obj
            .get("highlight")
            .and_then(parse_semantic_highlight_value),
        tab_size: None,
    })
}

/// Fetches `/workspace/dirs` directory listing.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_directories(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    path: Option<String>,
) -> Option<CoreDirectoryList> {
    let mut qs = format!("cwd={}", percent_encode(cwd));
    if let Some(p) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        qs.push_str("&path=");
        qs.push_str(&percent_encode(p));
    }
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/dirs",
        &qs,
        DEFAULT_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let entries = obj
        .get("entries")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let name = opt_non_blank(o, "name")?;
                    let entry_path = opt_non_blank(o, "path")?;
                    Some(CoreDirectoryEntry {
                        name,
                        path: entry_path,
                        is_git_repo: opt_bool(o, "is_git_repo", false),
                    })
                })
                .collect()
        });
    Some(CoreDirectoryList {
        current_dir: opt_str_or(&obj, "current_dir", cwd),
        parent_dir: opt_non_blank(&obj, "parent_dir"),
        filter: opt_str_or(&obj, "filter", ""),
        exists: opt_bool(&obj, "exists", false),
        entries,
    })
}

/// Fetches `/workspace/diff` for a single file.
#[uniffi::export]
#[must_use]
pub fn core_fetch_git_diff(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    path: &str,
) -> Option<CoreFilePreview> {
    let qs = format!("cwd={}&path={}", percent_encode(cwd), percent_encode(path));
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/diff",
        &qs,
        PREVIEW_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    Some(CoreFilePreview {
        path: opt_str_or(&obj, "path", path),
        content: opt_str_or(&obj, "diff", ""),
        is_diff: true,
        truncated: opt_bool(&obj, "truncated", false),
        is_binary: false,
        mime_type: "text/plain".to_owned(),
        size_bytes: 0,
        raw_bytes: None,
        commit_detail: None,
        highlight: obj
            .get("highlight")
            .and_then(parse_semantic_highlight_value),
        tab_size: obj
            .get("tab_size")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .filter(|&v| (1..=16).contains(&v)),
    })
}

/// Fetches `/workspace/files` file search results along with VS Code file-nesting & explorer options.
#[uniffi::export]
#[must_use]
pub fn core_fetch_workspace_files_with_options(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    query: &str,
    include_excluded: bool,
) -> Option<CoreWorkspaceFiles> {
    let mut qs = format!("cwd={}", percent_encode(cwd));
    let q = query.trim();
    if !q.is_empty() {
        qs.push_str("&q=");
        qs.push_str(&percent_encode(q));
    }
    if include_excluded {
        qs.push_str("&include_excluded=1");
    }
    let raw = core_http_get_json(
        ws_url,
        token,
        "/workspace/files",
        &qs,
        DEFAULT_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let files = parse_string_list(&obj, "files");
    let truncated = opt_bool(&obj, "truncated", false);
    let compact_folders = opt_bool(&obj, "compact_folders", true);
    let nested_expand_default = opt_bool(&obj, "nested_expand_default", false);
    let excluded_count = opt_i32(&obj, "excluded_count", 0).max(0);
    let mut nested_children = obj
        .get("nested_children")
        .and_then(Value::as_object)
        .map_or_default(|map| {
            map.iter()
                .filter_map(|(parent, val)| {
                    if parent.trim().is_empty() {
                        return None;
                    }
                    let children: Vec<String> = val
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(ToOwned::to_owned)
                        .collect();
                    if children.is_empty() {
                        return None;
                    }
                    Some(CoreFileNestingGroup {
                        parent: parent.clone(),
                        children,
                    })
                })
                .collect::<Vec<_>>()
        });
    nested_children.sort_by(|a, b| a.parent.cmp(&b.parent));
    Some(CoreWorkspaceFiles {
        files,
        truncated,
        nested_children,
        compact_folders,
        nested_expand_default,
        excluded_count,
    })
}

/// Fetches `/workspace/files` file search results along with optional VS Code file-nesting groups.
#[uniffi::export]
#[must_use]
pub fn core_fetch_workspace_files(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    query: &str,
) -> Option<CoreWorkspaceFiles> {
    core_fetch_workspace_files_with_options(ws_url, token, cwd, query, false)
}

/// Fetches `/workspace/files` file search results.
#[uniffi::export]
#[must_use]
pub fn core_fetch_files(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    query: &str,
) -> Option<Vec<String>> {
    core_fetch_workspace_files(ws_url, token, cwd, query).map(|res| res.files)
}

/// Fetches `/workspace/file` (and `/workspace/raw` for raster images).
#[uniffi::export]
#[must_use]
pub fn core_fetch_file_content(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    path: &str,
) -> Option<CoreFilePreview> {
    let qs = format!("cwd={}&path={}", percent_encode(cwd), percent_encode(path));
    let raw = core_http_get_json(
        ws_url,
        token.clone(),
        "/workspace/file",
        &qs,
        PREVIEW_READ_TIMEOUT_MS,
    )?;
    let obj: Value = serde_json::from_str(&raw).ok()?;
    let is_binary = opt_bool(&obj, "is_binary", false);
    let mime_type = opt_str_or(&obj, "mime_type", "text/plain");
    let raw_bytes = if is_binary && mime_type.starts_with("image/") && mime_type != "image/svg+xml"
    {
        core_http_get_bytes(ws_url, token, "/workspace/raw", &qs)
    } else {
        None
    };
    Some(CoreFilePreview {
        path: opt_str_or(&obj, "path", path),
        content: opt_str_or(&obj, "content", ""),
        is_diff: false,
        truncated: opt_bool(&obj, "truncated", false),
        is_binary,
        mime_type,
        size_bytes: opt_i64(&obj, "size_bytes", 0),
        raw_bytes,
        commit_detail: None,
        highlight: obj
            .get("highlight")
            .and_then(parse_semantic_highlight_value),
        tab_size: obj
            .get("tab_size")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .filter(|&v| (1..=16).contains(&v)),
    })
}

/// Fetches raw workspace media bytes from `/workspace/raw`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_raw_media(
    ws_url: &str,
    token: Option<String>,
    cwd: &str,
    path: &str,
) -> Option<Vec<u8>> {
    let qs = format!("cwd={}&path={}", percent_encode(cwd), percent_encode(path));
    core_http_get_bytes(ws_url, token, "/workspace/raw", &qs)
}
