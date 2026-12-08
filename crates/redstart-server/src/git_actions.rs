//! Pure-`git` quick workspace actions (remote-agnostic across GitHub, GitLab, Forgejo, SSH & local repos).

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

pub use crate::git_actions_parse::{
    GitActionError, GitActionResponse, GitBranchEntry, GitRepoMetaResponse, GitStashEntry,
    RemoteActionUrl, extract_remote_pr_urls, parse_branches_output, parse_stashes_output,
    validate_branch_name, validate_git_rel_path, validate_remote_name, validate_stash_ref,
};
pub use crate::git_actions_remote::{git_branch, git_stash, git_sync};
use crate::git_status::git_status_summary;
use crate::git_worktree_parse::resolve_path_best_effort;
use crate::workspace_cmd::{GIT_COMMAND_TIMEOUT, run_command_output_bounded};

const MAX_ACTION_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_COMMIT_MSG_BYTES: usize = 16 * 1024;
const MAX_PATHS_PER_ACTION: usize = 256;

fn git_cmd(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GCM_INTERACTIVE", "never");
    cmd
}

pub(crate) async fn run_git_checked(
    repo_root: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(String, String), GitActionError> {
    let mut cmd = git_cmd(repo_root);
    cmd.args(args);
    let (stdout, stderr, _trunc) = run_command_output_bounded(
        cmd,
        MAX_ACTION_OUTPUT_BYTES,
        MAX_ACTION_OUTPUT_BYTES,
        timeout,
    )
    .await
    .map_err(GitActionError::GitFailed)?;
    Ok((
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    ))
}

pub(crate) fn combine_trimmed_output(stdout: &str, stderr: &str) -> String {
    let a = stdout.trim();
    let b = stderr.trim();
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (false, true) => a.to_owned(),
        (true, false) => b.to_owned(),
        (false, false) => format!("{a}\n{b}"),
    }
}

/// Resolves the canonical repository top-level directory for `cwd`.
pub async fn resolve_repo_root(cwd: &Path) -> Result<PathBuf, GitActionError> {
    let (stdout, _) = run_git_checked(cwd, &["rev-parse", "--show-toplevel"], GIT_COMMAND_TIMEOUT)
        .await
        .map_err(|_| {
            GitActionError::NotRepo("This directory is not a Git repository.".to_owned())
        })?;
    let raw = stdout.trim();
    if raw.is_empty() {
        return Err(GitActionError::NotRepo(
            "This directory is not a Git repository.".to_owned(),
        ));
    }
    Ok(resolve_path_best_effort(Path::new(raw)))
}

async fn has_head_commit(repo_root: &Path) -> bool {
    run_git_checked(
        repo_root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .is_ok()
}

fn validate_path_list(paths: &[String]) -> Result<Vec<String>, GitActionError> {
    if paths.is_empty() || paths.len() > MAX_PATHS_PER_ACTION {
        return Err(GitActionError::BadRequest(format!(
            "Provide between 1 and {MAX_PATHS_PER_ACTION} file paths."
        )));
    }
    paths.iter().map(|p| validate_git_rel_path(p)).collect()
}

/// Collects branches, stashes, remotes, upstream tracking, and staged/unstaged counts for `cwd`.
pub async fn git_repo_meta(cwd: &Path) -> GitRepoMetaResponse {
    let Ok(repo_root) = resolve_repo_root(cwd).await else {
        return GitRepoMetaResponse {
            is_repo: false,
            repo_root: None,
            branch: None,
            detached: false,
            upstream: None,
            remotes: Vec::new(),
            ahead: 0,
            behind: 0,
            branches: Vec::new(),
            stashes: Vec::new(),
            staged_count: 0,
            unstaged_count: 0,
            untracked_count: 0,
        };
    };

    let status = git_status_summary(cwd).await;
    let branches_out = run_git_checked(
        &repo_root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(HEAD)\t%(refname:short)\t%(upstream:short)\t%(upstream:track)",
            "refs/heads",
        ],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_or_default(|(out, _)| out);
    let branches = parse_branches_output(&branches_out);

    let stashes_out = run_git_checked(
        &repo_root,
        &["stash", "list", "--format=%gd\t%cr\t%gs"],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_or_default(|(out, _)| out);
    let stashes = parse_stashes_output(&stashes_out);

    let remotes: Vec<String> = run_git_checked(&repo_root, &["remote"], GIT_COMMAND_TIMEOUT)
        .await
        .map_or_default(|(out, _)| {
            out.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        });

    let current_branch = branches.iter().find(|b| b.is_current);
    let detached = current_branch.is_none() && status.branch.as_deref() == Some("HEAD");
    let upstream = current_branch.and_then(|b| b.upstream.clone());

    let mut staged_count = 0usize;
    let mut unstaged_count = 0usize;
    let mut untracked_count = 0usize;
    for f in &status.files {
        if f.status == "??" {
            untracked_count += 1;
            continue;
        }
        let has_idx = f.index_status.is_some() || f.staged;
        let has_wt = f.worktree_status.is_some() || !has_idx;
        if has_idx {
            staged_count += 1;
        }
        if has_wt {
            unstaged_count += 1;
        }
    }

    GitRepoMetaResponse {
        is_repo: true,
        repo_root: Some(repo_root.display().to_string()),
        branch: status.branch,
        detached,
        upstream,
        remotes,
        ahead: status.ahead,
        behind: status.behind,
        branches,
        stashes,
        staged_count,
        unstaged_count,
        untracked_count,
    }
}

/// Stages specified files (relative to `cwd`) or all changes in the repository.
pub async fn git_stage(
    cwd: &Path,
    paths: &[String],
    all: bool,
) -> Result<GitActionResponse, GitActionError> {
    let repo_root = resolve_repo_root(cwd).await?;
    let (stdout, stderr) = if all {
        run_git_checked(&repo_root, &["add", "-A"], GIT_COMMAND_TIMEOUT).await?
    } else {
        let valid = validate_path_list(paths)?;
        let mut args: Vec<&str> = vec!["add", "--"];
        args.extend(valid.iter().map(String::as_str));
        run_git_checked(cwd, &args, GIT_COMMAND_TIMEOUT).await?
    };
    let status = git_status_summary(cwd).await;
    let summary = if all {
        "Staged all changes.".to_owned()
    } else if paths.len() == 1 {
        format!("Staged {}.", paths[0])
    } else {
        format!("Staged {} files.", paths.len())
    };
    Ok(GitActionResponse {
        ok: true,
        action: "stage".to_owned(),
        summary,
        output: combine_trimmed_output(&stdout, &stderr),
        remote_urls: Vec::new(),
        status,
    })
}

async fn cwd_repo_prefix(cwd: &Path) -> String {
    let Ok((stdout, _)) =
        run_git_checked(cwd, &["rev-parse", "--show-prefix"], GIT_COMMAND_TIMEOUT).await
    else {
        return String::new();
    };
    let trimmed = stdout.trim_end_matches(['\r', '\n']).replace('\\', "/");
    if trimmed.is_empty() || trimmed.ends_with('/') {
        trimmed
    } else {
        format!("{trimmed}/")
    }
}

async fn expand_unstage_paths_for_renames(
    repo_root: &Path,
    cwd: &Path,
    valid: &[String],
) -> Vec<String> {
    let prefix = cwd_repo_prefix(cwd).await;
    let status_root = git_status_summary(repo_root).await;
    let mut out = Vec::with_capacity(valid.len());
    let mut push_unique = |path: String| {
        if !path.is_empty() && !path.contains('\0') && !out.contains(&path) {
            out.push(path);
        }
    };
    for rel in valid {
        let repo_rel = if prefix.is_empty() {
            rel.clone()
        } else {
            format!("{prefix}{rel}")
        };
        push_unique(repo_rel.clone());
        if let Some(entry) = status_root.files.iter().find(|f| f.path == repo_rel)
            && entry.index_status.as_deref() == Some("R")
            && let Some(old_path) = entry.old_path.as_deref()
        {
            push_unique(old_path.to_owned());
        }
    }
    out
}

/// Unstages specified files or all staged changes (handling both normal and unborn repos).
pub async fn git_unstage(
    cwd: &Path,
    paths: &[String],
    all: bool,
) -> Result<GitActionResponse, GitActionError> {
    let repo_root = resolve_repo_root(cwd).await?;
    let has_head = has_head_commit(&repo_root).await;
    let (stdout, stderr) = if all {
        if has_head {
            run_git_checked(&repo_root, &["reset", "HEAD", "--"], GIT_COMMAND_TIMEOUT).await?
        } else {
            run_git_checked(
                &repo_root,
                &["rm", "--cached", "-r", "--ignore-unmatch", "--", "."],
                GIT_COMMAND_TIMEOUT,
            )
            .await?
        }
    } else {
        let valid = validate_path_list(paths)?;
        if has_head {
            let restore_paths = expand_unstage_paths_for_renames(&repo_root, cwd, &valid).await;
            let mut args: Vec<&str> = vec!["restore", "--staged", "--"];
            args.extend(restore_paths.iter().map(String::as_str));
            run_git_checked(&repo_root, &args, GIT_COMMAND_TIMEOUT).await?
        } else {
            let mut args: Vec<&str> = vec!["rm", "--cached", "-r", "--ignore-unmatch", "--"];
            args.extend(valid.iter().map(String::as_str));
            run_git_checked(cwd, &args, GIT_COMMAND_TIMEOUT).await?
        }
    };
    let status = git_status_summary(cwd).await;
    let summary = if all {
        "Unstaged all changes.".to_owned()
    } else if paths.len() == 1 {
        format!("Unstaged {}.", paths[0])
    } else {
        format!("Unstaged {} files.", paths.len())
    };
    Ok(GitActionResponse {
        ok: true,
        action: "unstage".to_owned(),
        summary,
        output: combine_trimmed_output(&stdout, &stderr),
        remote_urls: Vec::new(),
        status,
    })
}

/// Discards unstaged modifications or deletes explicitly named untracked files after confirmation.
pub async fn git_discard(
    cwd: &Path,
    paths: &[String],
    confirmed: bool,
) -> Result<GitActionResponse, GitActionError> {
    if !confirmed {
        return Err(GitActionError::BadRequest(
            "Explicit confirmation is required before discarding working-tree changes.".to_owned(),
        ));
    }
    let _repo_root = resolve_repo_root(cwd).await?;
    let valid = validate_path_list(paths)?;
    let status_before = git_status_summary(cwd).await;
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    for p in &valid {
        if let Some(entry) = status_before.files.iter().find(|f| f.path == *p) {
            if entry.status == "??" {
                untracked.push(p.clone());
            } else {
                tracked.push(p.clone());
            }
        }
    }
    if tracked.is_empty() && untracked.is_empty() {
        return Err(GitActionError::BadRequest(
            "Selected path(s) have no unstaged changes to discard.".to_owned(),
        ));
    }
    let mut outputs = Vec::new();
    if !tracked.is_empty() {
        let mut args: Vec<&str> = vec!["restore", "--worktree", "--"];
        args.extend(tracked.iter().map(String::as_str));
        let (out, err) = run_git_checked(cwd, &args, GIT_COMMAND_TIMEOUT).await?;
        let combined = combine_trimmed_output(&out, &err);
        if !combined.is_empty() {
            outputs.push(combined);
        }
    }
    if !untracked.is_empty() {
        let mut args: Vec<&str> = vec!["clean", "-f", "--"];
        args.extend(untracked.iter().map(String::as_str));
        let (out, err) = run_git_checked(cwd, &args, GIT_COMMAND_TIMEOUT).await?;
        let combined = combine_trimmed_output(&out, &err);
        if !combined.is_empty() {
            outputs.push(combined);
        }
    }
    let status = git_status_summary(cwd).await;
    let count = tracked.len() + untracked.len();
    let summary = if count == 1 {
        format!("Discarded changes in {}.", valid[0])
    } else {
        format!("Discarded changes in {count} files.")
    };
    Ok(GitActionResponse {
        ok: true,
        action: "discard".to_owned(),
        summary,
        output: outputs.join("\n"),
        remote_urls: Vec::new(),
        status,
    })
}

/// Creates a Git commit from currently staged changes (or stages all first if `stage_all` is true).
pub async fn git_commit(
    cwd: &Path,
    message: &str,
    stage_all: bool,
) -> Result<GitActionResponse, GitActionError> {
    let msg = message.trim();
    if msg.is_empty() {
        return Err(GitActionError::BadRequest(
            "Commit message cannot be empty.".to_owned(),
        ));
    }
    if msg.len() > MAX_COMMIT_MSG_BYTES || msg.bytes().any(|b| b == 0) {
        return Err(GitActionError::BadRequest(
            "Commit message is invalid or exceeds 16 KiB.".to_owned(),
        ));
    }
    let repo_root = resolve_repo_root(cwd).await?;
    if stage_all {
        run_git_checked(&repo_root, &["add", "-A"], GIT_COMMAND_TIMEOUT).await?;
    }
    let (stdout, stderr) =
        run_git_checked(&repo_root, &["commit", "-m", msg], GIT_COMMAND_TIMEOUT).await?;
    let short_sha = run_git_checked(
        &repo_root,
        &["rev-parse", "--short", "HEAD"],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_or_default(|(s, _)| s.trim().to_owned());
    let status = git_status_summary(cwd).await;
    let summary = if short_sha.is_empty() {
        "Committed changes.".to_owned()
    } else {
        format!("Committed {short_sha}.")
    };
    Ok(GitActionResponse {
        ok: true,
        action: "commit".to_owned(),
        summary,
        output: combine_trimmed_output(&stdout, &stderr),
        remote_urls: Vec::new(),
        status,
    })
}
