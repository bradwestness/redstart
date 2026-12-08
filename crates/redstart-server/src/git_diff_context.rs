//! Remote-agnostic hunk context expansion endpoint (`GET /workspace/diff-context`).
//!
//! Fetches bounded line ranges from either the live working-tree file or a local git revision
//! (`git cat-file blob -- <ref>:<repo_rel_path>`) with host-computed semantic syntax highlighting.

use std::collections::HashMap;
use std::path::Path;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use serde::Serialize;
use tokio::process::Command;

use crate::git_review::{git_all_changes_diff, validate_git_ref_name};
use crate::highlight::{SemanticHighlight, highlight_path_async};
use crate::server::{RouterState, is_authorized, resolve_query_cwd};
use crate::workspace::{read_regular_file_bounded, resolve_contained_path_async};
use crate::workspace_cmd::run_git_stdout_bounded;

/// Routes for stacked multi-file diffs (`/workspace/diff-all`) and hunk context expansion
/// (`/workspace/diff-context`), registered under both root and `/acp` prefixes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/workspace/diff-all", get(workspace_diff_all_handler))
        .route("/acp/workspace/diff-all", get(workspace_diff_all_handler))
        .route(
            "/workspace/diff-context",
            get(workspace_diff_context_handler),
        )
        .route(
            "/acp/workspace/diff-context",
            get(workspace_diff_context_handler),
        )
        .merge(crate::git_worktree_routes::routes())
        .merge(crate::git_actions_routes::routes())
}

async fn workspace_diff_all_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let mode = query.get("mode").map(String::as_str);
    let base = query.get("base").map(String::as_str);
    match git_all_changes_diff(&cwd, mode, base).await {
        Ok(resp) => Json(resp).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn workspace_diff_context_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cwd = resolve_query_cwd(&query);
    let Some(path) = query.get("path").map(String::as_str) else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    let Some(start_line) = query.get("start").and_then(|v| v.parse::<usize>().ok()) else {
        return (
            StatusCode::BAD_REQUEST,
            "missing or invalid start query param",
        )
            .into_response();
    };
    let Some(end_line) = query.get("end").and_then(|v| v.parse::<usize>().ok()) else {
        return (
            StatusCode::BAD_REQUEST,
            "missing or invalid end query param",
        )
            .into_response();
    };
    let git_ref = query.get("ref").map(String::as_str);
    let repo_relative = parse_bool_query_flag(query.get("root_relative").map(String::as_str));
    match git_diff_context(&cwd, path, git_ref, repo_relative, start_line, end_line).await {
        Ok(resp) => Json(resp).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

fn parse_bool_query_flag(raw: Option<&str>) -> bool {
    matches!(raw.map(str::trim), Some("1" | "true" | "TRUE" | "True"))
}

/// Maximum lines returned in a single hunk-context expansion request.
pub(crate) const MAX_CONTEXT_WINDOW_LINES: usize = 80;
/// Maximum source file bytes read when slicing context lines (1 MiB).
const MAX_CONTEXT_FILE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct GitDiffContextResponse {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
    pub lines: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<SemanticHighlight>,
}

/// Validates a workspace-relative path for git object lookup (`<ref>:<path>`).
fn sanitize_relative_git_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.starts_with('-')
        || trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return Err("invalid relative path".to_owned());
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err("path escapes workspace".to_owned());
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err("invalid relative path".to_owned());
    }
    Ok(parts.join("/"))
}

async fn resolve_git_repo_prefix(cwd: &Path) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(["rev-parse", "--show-prefix"]);
    let (bytes, _) = run_git_stdout_bounded(cmd, 4_096)
        .await
        .map_err(|err| format!("not a git repository: {err}"))?;
    let prefix = String::from_utf8_lossy(&bytes)
        .trim_end_matches(&['\r', '\n'][..])
        .to_owned();
    Ok(prefix)
}

async fn read_git_blob(cwd: &Path, spec: &str) -> Result<(Vec<u8>, bool), String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(["cat-file", "blob", "--", spec]);
    run_git_stdout_bounded(cmd, MAX_CONTEXT_FILE_BYTES).await
}

async fn read_context_file_bytes(
    cwd: &Path,
    rel_path: &str,
    git_ref: Option<&str>,
    repo_relative: bool,
) -> Result<(String, Vec<u8>, bool), String> {
    let clean_path = sanitize_relative_git_path(rel_path)?;
    if let Some(raw_ref) = git_ref.map(str::trim).filter(|s| !s.is_empty()) {
        let valid_ref = validate_git_ref_name(raw_ref)?;
        let spec = if repo_relative {
            format!("{valid_ref}:{clean_path}")
        } else {
            let prefix = resolve_git_repo_prefix(cwd).await?;
            format!("{valid_ref}:{prefix}{clean_path}")
        };
        let (bytes, truncated) = read_git_blob(cwd, &spec)
            .await
            .map_err(|_| format!("unable to load `{clean_path}` at `{valid_ref}`"))?;
        return Ok((clean_path, bytes, truncated));
    }

    let resolved = resolve_contained_path_async(cwd, &clean_path).await?;
    let (bytes, truncated, _) =
        read_regular_file_bounded(&resolved, MAX_CONTEXT_FILE_BYTES).await?;
    Ok((clean_path, bytes, truncated))
}

/// Loads a bounded 1-based inclusive slice `[start_line..=end_line]` of a file for diff context
/// expansion, using either the working tree or an explicit local `git_ref`.
///
/// When `repo_relative` is `true` and `git_ref` is `Some(_)`, `rel_path` is resolved relative to
/// the repository root (as emitted by `git show` in Commit Detail); otherwise it is resolved
/// relative to `cwd` (and working-tree reads are always strictly contained in `cwd`).
pub async fn git_diff_context(
    cwd: &Path,
    rel_path: &str,
    git_ref: Option<&str>,
    repo_relative: bool,
    start_line: usize,
    end_line: usize,
) -> Result<GitDiffContextResponse, String> {
    if start_line == 0 || end_line < start_line {
        return Err("invalid line range; expected 1 <= start_line <= end_line".to_owned());
    }
    let clamped_end = end_line.min(start_line.saturating_add(MAX_CONTEXT_WINDOW_LINES - 1));
    let (clean_path, bytes, truncated) =
        read_context_file_bytes(cwd, rel_path, git_ref, repo_relative).await?;
    if bytes.contains(&0) {
        return Err("binary file cannot be expanded".to_owned());
    }

    let text = String::from_utf8_lossy(&bytes);
    let mut all_lines: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect();
    if text.ends_with('\n') && all_lines.last().is_some_and(String::is_empty) {
        all_lines.pop();
    } else if truncated {
        // Drop the potentially partial final line cut off by the 1 MiB read ceiling.
        all_lines.pop();
    }
    let complete_lines = all_lines.len();
    if truncated && clamped_end > complete_lines {
        return Err("file exceeds 1 MiB context expansion limit".to_owned());
    }
    let total_lines = if truncated {
        complete_lines.saturating_add(1)
    } else {
        complete_lines
    };
    if start_line > complete_lines {
        return Ok(GitDiffContextResponse {
            path: clean_path,
            start_line,
            end_line: start_line.saturating_sub(1),
            total_lines,
            lines: Vec::new(),
            highlight: None,
        });
    }

    let actual_end = clamped_end.min(complete_lines);
    let slice: Vec<String> = all_lines[(start_line - 1)..actual_end].to_vec();
    let snippet = slice.join("\n");
    let highlight = highlight_path_async(Some(&clean_path), false, &snippet).await;

    Ok(GitDiffContextResponse {
        path: clean_path,
        start_line,
        end_line: actual_end,
        total_lines,
        lines: slice,
        highlight,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{MAX_CONTEXT_WINDOW_LINES, git_diff_context, parse_bool_query_flag};

    fn run_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_temp_git_repo(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "redstart-diff-ctx-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let sub = dir.join("pkg");
        fs::create_dir_all(&sub).expect("create subdir");
        run_git(&dir, &["init", "-b", "main"]);
        run_git(&dir, &["config", "user.email", "test@example.com"]);
        run_git(&dir, &["config", "user.name", "Test"]);
        (dir, sub)
    }

    #[tokio::test]
    async fn expands_working_tree_and_git_ref_context_with_subdirectory_and_bounds() {
        let (dir, sub) = init_temp_git_repo("bounds");

        let v1 = (1..=100)
            .map(|n| format!("fn line_{n}() -> usize {{ {n} }}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(sub.join("mod.rs"), &v1).expect("write v1");
        run_git(&dir, &["add", "."]);
        run_git(&dir, &["commit", "-m", "initial"]);

        // Modify working tree line 10.
        let v2 = v1.replace("fn line_10()", "fn edited_10()");
        fs::write(sub.join("mod.rs"), &v2).expect("write v2");

        // Working tree read from subdirectory cwd + window clamp check.
        let wt = git_diff_context(&sub, "mod.rs", None, false, 5, 200)
            .await
            .expect("working tree context");
        assert_eq!(wt.start_line, 5);
        assert_eq!(wt.end_line, 5 + MAX_CONTEXT_WINDOW_LINES - 1);
        assert_eq!(wt.total_lines, 100);
        assert_eq!(wt.lines.len(), MAX_CONTEXT_WINDOW_LINES);
        assert!(wt.lines[5].contains("edited_10"));
        assert!(wt.highlight.is_some());

        // Git ref read from HEAD sees original `line_10`.
        let head = git_diff_context(&sub, "mod.rs", Some("HEAD"), false, 9, 11)
            .await
            .expect("HEAD context");
        assert_eq!(head.lines.len(), 3);
        assert!(head.lines[1].contains("line_10"));

        // Path traversal, rev-range injection, tree objects, and invalid refs are rejected.
        assert!(
            git_diff_context(&sub, "../mod.rs", None, false, 1, 5)
                .await
                .is_err()
        );
        assert!(
            git_diff_context(&sub, "mod.rs..HEAD", Some("HEAD"), false, 1, 5)
                .await
                .is_err()
        );
        assert!(
            git_diff_context(&dir, "pkg", Some("HEAD"), false, 1, 5)
                .await
                .is_err()
        );
        assert!(
            git_diff_context(&sub, "pkg", Some("HEAD"), false, 1, 5)
                .await
                .is_err()
        );
        assert!(
            git_diff_context(&sub, "mod.rs", Some("--evil"), false, 1, 5)
                .await
                .is_err()
        );
        assert!(
            git_diff_context(&sub, "mod.rs", None, false, 0, 5)
                .await
                .is_err()
        );

        // Single-file working-tree diff from a subdirectory emits cwd-relative headers.
        let wt_diff = crate::workspace::git_file_diff(&sub, "mod.rs")
            .await
            .expect("git_file_diff from subdir");
        assert!(wt_diff.diff.contains("diff --git a/mod.rs b/mod.rs"));

        // Oversized (>1 MiB) file errors past the 1 MiB boundary instead of returning empty lines.
        let big_line = format!("// {}\n", "x".repeat(95));
        let big_content = big_line.repeat(12_000); // ~1.2 MiB
        fs::write(sub.join("huge.rs"), &big_content).expect("write huge");
        let near_top = git_diff_context(&sub, "huge.rs", None, false, 1, 5)
            .await
            .expect("lines near top of >1 MiB file should still expand");
        assert_eq!(near_top.lines.len(), 5);
        assert!(near_top.total_lines > near_top.end_line);
        let past_cap = git_diff_context(&sub, "huge.rs", None, false, 11_500, 11_520).await;
        assert!(
            past_cap.is_err(),
            "lines past 1 MiB read cap must error rather than returning empty slice"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn disambiguates_shared_filenames_between_repo_root_and_subdirectory() {
        let (dir, sub) = init_temp_git_repo("scope");
        fs::write(dir.join("Cargo.toml"), "[workspace]\nmembers = [\"pkg\"]\n")
            .expect("write root Cargo.toml");
        fs::write(sub.join("Cargo.toml"), "[package]\nname = \"pkg\"\n")
            .expect("write subdir Cargo.toml");
        fs::write(dir.join("root_only.txt"), "root only line\n").expect("write root_only");
        run_git(&dir, &["add", "."]);
        run_git(&dir, &["commit", "-m", "initial"]);

        // `repo_relative = true` (Commit Detail) resolves root `Cargo.toml` and `pkg/Cargo.toml`.
        let root_cargo = git_diff_context(&sub, "Cargo.toml", Some("HEAD"), true, 1, 2)
            .await
            .expect("repo-root Cargo.toml at HEAD");
        assert_eq!(root_cargo.lines[0], "[workspace]");
        let explicit_sub = git_diff_context(&sub, "pkg/Cargo.toml", Some("HEAD"), true, 1, 2)
            .await
            .expect("repo-root pkg/Cargo.toml at HEAD");
        assert_eq!(explicit_sub.lines[0], "[package]");

        // `repo_relative = false` (Branch Compare) resolves `cwd`-relative `pkg/Cargo.toml`
        // and does NOT silently fall back to repo root for files outside `cwd`.
        let sub_cargo = git_diff_context(&sub, "Cargo.toml", Some("HEAD"), false, 1, 2)
            .await
            .expect("subdir Cargo.toml at HEAD");
        assert_eq!(sub_cargo.lines[0], "[package]");
        assert!(
            git_diff_context(&sub, "root_only.txt", Some("HEAD"), false, 1, 2)
                .await
                .is_err()
        );

        // Working-tree reads (`git_ref = None`) always stay contained in `cwd`.
        assert!(
            git_diff_context(&sub, "root_only.txt", None, true, 1, 2)
                .await
                .is_err()
        );

        assert!(parse_bool_query_flag(Some("1")));
        assert!(parse_bool_query_flag(Some("true")));
        assert!(!parse_bool_query_flag(Some("0")));
        assert!(!parse_bool_query_flag(None));

        let _ = fs::remove_dir_all(&dir);
    }
}
