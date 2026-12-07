use std::path::Path;

use serde::Serialize;
use tokio::process::Command;

use crate::git_graph::{CommitFileStat, build_commit_file_stats};
use crate::git_status::{git_status_summary, trim_incomplete_nul_record};
use crate::highlight::{SemanticHighlight, highlight_path_async};
use crate::workspace::{
    read_regular_file_bounded, resolve_contained_path_async, run_git_stdout_bounded,
    synthesize_untracked_diff,
};
use crate::workspace_cmd::GIT_PATCH_DIFF_FLAGS;

const MAX_ALL_DIFF_BYTES: usize = 256 * 1024;
const MAX_STAT_BYTES: usize = 512 * 1024;
const MAX_UNTRACKED_DIFF_FILES: usize = 64;
const MAX_SINGLE_UNTRACKED_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct GitAllChangesResponse {
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_ref: Option<String>,
    pub diff: String,
    pub truncated: bool,
    pub files: Vec<CommitFileStat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<SemanticHighlight>,
}

/// Validates an optional user-supplied git ref name (rejecting flag injection, path traversal,
/// control characters, or git range/revset metacharacters).
pub(crate) fn validate_git_ref_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("invalid base ref".to_owned());
    }
    if trimmed.starts_with('-')
        || trimmed.starts_with('.')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || Path::new(trimmed)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
    {
        return Err("invalid base ref".to_owned());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
    {
        return Err("invalid base ref".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// Collects a stacked multi-file unified diff for either the working tree (`mode = "working"`)
/// or a remote-agnostic local branch comparison (`mode = "branch"`, `git diff <base>...HEAD`).
pub async fn git_all_changes_diff(
    cwd: &Path,
    mode: Option<&str>,
    explicit_base: Option<&str>,
) -> Result<GitAllChangesResponse, String> {
    let clean_mode = mode
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("working");
    match clean_mode {
        "working" => collect_working_tree_all_diff(cwd).await,
        "branch" => collect_branch_compare_diff(cwd, explicit_base).await,
        _ => Err("invalid diff mode; expected 'working' or 'branch'".to_owned()),
    }
}

async fn collect_working_tree_all_diff(cwd: &Path) -> Result<GitAllChangesResponse, String> {
    let summary = git_status_summary(cwd).await;
    if !summary.is_repo {
        return Err("not a git repository".to_owned());
    }

    let files: Vec<CommitFileStat> = summary
        .files
        .iter()
        .map(|f| CommitFileStat {
            path: f.path.clone(),
            added: f.added,
            removed: f.removed,
            binary: f.binary,
            status: Some(if f.status == "??" {
                "A".to_owned()
            } else {
                f.status.clone()
            }),
            old_path: f.old_path.clone(),
        })
        .collect();

    let (mut diff_text, mut truncated) = run_working_tree_patch(cwd).await;

    // Append synthetic diffs for untracked files within the shared byte budget.
    for (untracked_seen, f) in summary
        .files
        .iter()
        .filter(|f| f.status == "??")
        .enumerate()
    {
        if untracked_seen >= MAX_UNTRACKED_DIFF_FILES || diff_text.len() >= MAX_ALL_DIFF_BYTES {
            truncated = true;
            break;
        }
        let Ok(resolved) = resolve_contained_path_async(cwd, &f.path).await else {
            continue;
        };
        let remaining = MAX_ALL_DIFF_BYTES.saturating_sub(diff_text.len());
        let read_cap = remaining.min(MAX_SINGLE_UNTRACKED_BYTES);
        let Ok((bytes, file_trunc, _)) = read_regular_file_bounded(&resolved, read_cap).await
        else {
            continue;
        };
        let synth = synthesize_untracked_diff(&f.path, &bytes);
        if !diff_text.is_empty() && !diff_text.ends_with('\n') {
            diff_text.push('\n');
        }
        if diff_text.len().saturating_add(synth.len()) > MAX_ALL_DIFF_BYTES {
            truncated = true;
            break;
        }
        diff_text.push_str(&synth);
        if file_trunc {
            truncated = true;
        }
    }

    let (diff, extra_trunc) = truncate_utf8(&diff_text, MAX_ALL_DIFF_BYTES);
    let highlight = highlight_path_async(None, true, &diff).await;
    Ok(GitAllChangesResponse {
        mode: "working".to_owned(),
        base_ref: Some("HEAD".to_owned()),
        head_ref: summary.branch,
        diff,
        truncated: truncated || extra_trunc,
        files,
        highlight,
    })
}

async fn run_working_tree_patch(cwd: &Path) -> (String, bool) {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args([
            "-c",
            "core.quotePath=false",
            "-c",
            "diff.relative=true",
            "diff",
        ])
        .args(GIT_PATCH_DIFF_FLAGS)
        .args(["HEAD", "--", "."]);
    if let Ok((bytes, trunc)) = run_git_stdout_bounded(cmd, MAX_ALL_DIFF_BYTES).await {
        return (String::from_utf8_lossy(&bytes).into_owned(), trunc);
    }

    // Unborn HEAD (brand-new repo with no commits yet): combine staged + unstaged diffs.
    let mut combined = String::new();
    let mut truncated = false;
    for extra in [&["--cached"][..], &[][..]] {
        let mut fallback = Command::new("git");
        fallback
            .arg("-C")
            .arg(cwd)
            .args([
                "-c",
                "core.quotePath=false",
                "-c",
                "diff.relative=true",
                "diff",
            ])
            .args(GIT_PATCH_DIFF_FLAGS)
            .args(extra)
            .args(["--", "."]);
        if let Ok((bytes, trunc)) = run_git_stdout_bounded(fallback, MAX_ALL_DIFF_BYTES).await {
            let chunk = String::from_utf8_lossy(&bytes);
            if !combined.is_empty() && !combined.ends_with('\n') && !chunk.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&chunk);
            truncated |= trunc;
        }
    }
    (combined, truncated)
}

async fn collect_branch_compare_diff(
    cwd: &Path,
    explicit_base: Option<&str>,
) -> Result<GitAllChangesResponse, String> {
    let head_ref = resolve_head_branch(cwd).await?;
    let base_ref = resolve_local_base_ref(cwd, &head_ref, explicit_base).await?;
    let merge_base = resolve_merge_base(cwd, &base_ref).await?;

    let mut stat_cmd = Command::new("git");
    stat_cmd.arg("-C").arg(cwd).args([
        "-c",
        "diff.relative=true",
        "diff",
        "--numstat",
        "-z",
        &merge_base,
        "HEAD",
        "--",
        ".",
    ]);
    let mut ns_cmd = Command::new("git");
    ns_cmd.arg("-C").arg(cwd).args([
        "-c",
        "diff.relative=true",
        "diff",
        "--name-status",
        "-z",
        &merge_base,
        "HEAD",
        "--",
        ".",
    ]);
    let mut patch_cmd = Command::new("git");
    patch_cmd
        .arg("-C")
        .arg(cwd)
        .args([
            "-c",
            "core.quotePath=false",
            "-c",
            "diff.relative=true",
            "diff",
        ])
        .args(GIT_PATCH_DIFF_FLAGS)
        .args([&merge_base, "HEAD", "--", "."]);

    let (stat_res, ns_res, patch_res) = tokio::join!(
        run_git_stdout_bounded(stat_cmd, MAX_STAT_BYTES),
        run_git_stdout_bounded(ns_cmd, MAX_STAT_BYTES),
        run_git_stdout_bounded(patch_cmd, MAX_ALL_DIFF_BYTES),
    );

    let files = match stat_res {
        Ok((bytes, stat_truncated)) => {
            let usable_stat = if stat_truncated {
                trim_incomplete_nul_record(&bytes)
            } else {
                bytes.as_slice()
            };
            let ns_owned;
            let usable_ns = match ns_res {
                Ok((b, ns_truncated)) => {
                    ns_owned = b;
                    if ns_truncated {
                        trim_incomplete_nul_record(&ns_owned)
                    } else {
                        ns_owned.as_slice()
                    }
                }
                Err(_) => &[],
            };
            build_commit_file_stats(usable_stat, usable_ns)
        }
        Err(_) => Vec::new(),
    };

    let (patch_bytes, was_truncated) = patch_res?;
    let raw_diff = String::from_utf8_lossy(&patch_bytes);
    let (diff, extra_trunc) = truncate_utf8(&raw_diff, MAX_ALL_DIFF_BYTES);
    let highlight = highlight_path_async(None, true, &diff).await;

    Ok(GitAllChangesResponse {
        mode: "branch".to_owned(),
        base_ref: Some(base_ref),
        head_ref: Some(head_ref),
        diff,
        truncated: was_truncated || extra_trunc,
        files,
        highlight,
    })
}

async fn resolve_head_branch(cwd: &Path) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--abbrev-ref", "HEAD"]);
    let (bytes, _) = run_git_stdout_bounded(cmd, 1024)
        .await
        .map_err(|_| "not a git repository or no commits yet".to_owned())?;
    let name = String::from_utf8_lossy(&bytes).trim().to_owned();
    if name.is_empty() {
        Ok("HEAD".to_owned())
    } else {
        Ok(name)
    }
}

async fn verify_commit_ref(cwd: &Path, reference: &str) -> bool {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args([
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{reference}^{{commit}}"),
    ]);
    run_git_stdout_bounded(cmd, 512).await.is_ok()
}

async fn resolve_local_base_ref(
    cwd: &Path,
    head_ref: &str,
    explicit_base: Option<&str>,
) -> Result<String, String> {
    if let Some(raw) = explicit_base.map(str::trim).filter(|s| !s.is_empty()) {
        let valid = validate_git_ref_name(raw)?;
        if verify_commit_ref(cwd, &valid).await {
            return Ok(valid);
        }
        return Err(format!("base ref `{valid}` not found"));
    }

    let mut candidates: Vec<String> = Vec::new();
    // 1. Remote default branch pointer if configured (e.g. origin/main), remote-agnostic.
    let mut sym_cmd = Command::new("git");
    sym_cmd.arg("-C").arg(cwd).args([
        "symbolic-ref",
        "--quiet",
        "--short",
        "refs/remotes/origin/HEAD",
    ]);
    if let Ok((bytes, _)) = run_git_stdout_bounded(sym_cmd, 512).await {
        let sym = String::from_utf8_lossy(&bytes).trim().to_owned();
        if !sym.is_empty() {
            candidates.push(sym);
        }
    }
    // 2. Common local default branches (preferring a branch distinct from current HEAD).
    for name in ["main", "master", "develop", "trunk"] {
        if name != head_ref {
            candidates.push(name.to_owned());
        }
    }
    // 3. Upstream tracking ref of current branch (useful when on main ahead of origin/main).
    let mut up_cmd = Command::new("git");
    up_cmd.arg("-C").arg(cwd).args([
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        "@{upstream}",
    ]);
    if let Ok((bytes, _)) = run_git_stdout_bounded(up_cmd, 512).await {
        let up = String::from_utf8_lossy(&bytes).trim().to_owned();
        if !up.is_empty() && !candidates.contains(&up) {
            candidates.push(up);
        }
    }

    for cand in candidates {
        if verify_commit_ref(cwd, &cand).await {
            return Ok(cand);
        }
    }
    // Final fallback: compare against HEAD~1 if the repo only has a single local branch.
    if verify_commit_ref(cwd, "HEAD~1").await {
        return Ok("HEAD~1".to_owned());
    }
    Err("no base branch found to compare against".to_owned())
}

async fn resolve_merge_base(cwd: &Path, base_ref: &str) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(["merge-base", base_ref, "HEAD"]);
    let (bytes, _) = run_git_stdout_bounded(cmd, 512)
        .await
        .map_err(|err| format!("failed resolving merge-base with `{base_ref}`: {err}"))?;
    let hash = String::from_utf8_lossy(&bytes).trim().to_owned();
    if hash.is_empty() {
        return Err(format!("empty merge-base for `{base_ref}`"));
    }
    Ok(hash)
}

fn truncate_utf8(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

#[cfg(test)]
#[path = "git_review_tests.rs"]
mod tests;
