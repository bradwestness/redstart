//! Remote-agnostic Git stash, branch switching/creation, and fetch/pull/push operations.

use std::path::Path;
use std::time::Duration;

use crate::git_actions::{combine_trimmed_output, resolve_repo_root, run_git_checked};
use crate::git_actions_parse::{
    GitActionError, GitActionResponse, extract_remote_pr_urls, validate_branch_name,
    validate_remote_name, validate_stash_ref,
};
use crate::git_status::git_status_summary;
use crate::workspace_cmd::GIT_COMMAND_TIMEOUT;

const GIT_NETWORK_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_STASH_MSG_LEN: usize = 200;

/// Pushes, pops, or drops a Git stash entry.
///
/// # Errors
/// Returns [`GitActionError`] if validation fails, drop confirmation is missing, or `git stash` fails.
pub async fn git_stash(
    cwd: &Path,
    action: &str,
    message: Option<&str>,
    include_untracked: bool,
    stash_ref: Option<&str>,
    confirmed: bool,
) -> Result<GitActionResponse, GitActionError> {
    let repo_root = resolve_repo_root(cwd).await?;
    let (stdout, stderr, summary) = match action {
        "push" => {
            let mut args: Vec<&str> = vec!["stash", "push"];
            if include_untracked {
                args.push("-u");
            }
            let clean_msg = message
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(MAX_STASH_MSG_LEN).collect::<String>());
            if let Some(ref m) = clean_msg {
                if m.bytes().any(|b| b == 0) {
                    return Err(GitActionError::BadRequest(
                        "Invalid stash message.".to_owned(),
                    ));
                }
                args.push("-m");
                args.push(m.as_str());
            }
            let (out, err) = run_git_checked(&repo_root, &args, GIT_COMMAND_TIMEOUT).await?;
            (out, err, "Stashed working-tree changes.".to_owned())
        }
        "pop" => {
            let mut args: Vec<&str> = vec!["stash", "pop"];
            let valid_ref = match stash_ref.map(str::trim).filter(|s| !s.is_empty()) {
                Some(r) => Some(validate_stash_ref(r)?),
                None => None,
            };
            if let Some(ref r) = valid_ref {
                args.push(r.as_str());
            }
            let (out, err) = run_git_checked(&repo_root, &args, GIT_COMMAND_TIMEOUT).await?;
            let label = valid_ref.as_deref().unwrap_or("latest stash");
            (out, err, format!("Applied & popped {label}."))
        }
        "drop" => {
            if !confirmed {
                return Err(GitActionError::BadRequest(
                    "Explicit confirmation is required before dropping a stash.".to_owned(),
                ));
            }
            let r = validate_stash_ref(stash_ref.unwrap_or("stash@{0}"))?;
            let (out, err) =
                run_git_checked(&repo_root, &["stash", "drop", &r], GIT_COMMAND_TIMEOUT).await?;
            (out, err, format!("Dropped {r}."))
        }
        _ => {
            return Err(GitActionError::BadRequest(
                "Unsupported stash action (expected push, pop, or drop).".to_owned(),
            ));
        }
    };
    let status = git_status_summary(cwd).await;
    Ok(GitActionResponse {
        ok: true,
        action: format!("stash:{action}"),
        summary,
        output: combine_trimmed_output(&stdout, &stderr),
        remote_urls: Vec::new(),
        status,
    })
}

/// Switches to an existing local branch or creates and switches to a new branch.
///
/// # Errors
/// Returns [`GitActionError`] if the branch name is invalid or `git switch` fails.
pub async fn git_branch(
    cwd: &Path,
    action: &str,
    name: &str,
    start_point: Option<&str>,
) -> Result<GitActionResponse, GitActionError> {
    let repo_root = resolve_repo_root(cwd).await?;
    let branch = validate_branch_name(name)?;
    run_git_checked(
        &repo_root,
        &["check-ref-format", "--branch", &branch],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_err(|_| GitActionError::BadRequest(format!("Invalid Git branch name: '{branch}'.")))?;

    let (stdout, stderr, summary) = match action {
        "switch" => {
            let (out, err) =
                run_git_checked(&repo_root, &["switch", "--", &branch], GIT_COMMAND_TIMEOUT)
                    .await?;
            (out, err, format!("Switched to branch {branch}."))
        }
        "create" => {
            let start = match start_point.map(str::trim).filter(|s| !s.is_empty()) {
                Some(sp) => Some(validate_branch_name(sp)?),
                None => None,
            };
            let mut args: Vec<&str> = vec!["switch", "-c", &branch];
            if let Some(ref sp) = start {
                args.push(sp.as_str());
            }
            let (out, err) = run_git_checked(&repo_root, &args, GIT_COMMAND_TIMEOUT).await?;
            (out, err, format!("Created & switched to {branch}."))
        }
        _ => {
            return Err(GitActionError::BadRequest(
                "Unsupported branch action (expected switch or create).".to_owned(),
            ));
        }
    };
    let status = git_status_summary(cwd).await;
    Ok(GitActionResponse {
        ok: true,
        action: format!("branch:{action}"),
        summary,
        output: combine_trimmed_output(&stdout, &stderr),
        remote_urls: Vec::new(),
        status,
    })
}

/// Runs remote-agnostic `git fetch`, fast-forward-only `git pull --ff-only`, or non-force `git push`.
///
/// # Errors
/// Returns [`GitActionError`] if push confirmation is missing, remote validation fails, or `git` fails.
pub async fn git_sync(
    cwd: &Path,
    action: &str,
    set_upstream: bool,
    remote: Option<&str>,
    confirmed: bool,
) -> Result<GitActionResponse, GitActionError> {
    let repo_root = resolve_repo_root(cwd).await?;
    let validated_remote = match remote.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => Some(validate_remote_name(r)?),
        None => None,
    };

    let (stdout, stderr, summary, remote_urls) = match action {
        "fetch" => {
            let args: Vec<&str> = match validated_remote.as_deref() {
                Some(r) => vec!["fetch", "--prune", "--", r],
                None => vec!["fetch", "--prune", "--all"],
            };
            let (out, err) = run_git_checked(&repo_root, &args, GIT_NETWORK_TIMEOUT).await?;
            (
                out,
                err,
                "Fetched updates from remote.".to_owned(),
                Vec::new(),
            )
        }
        "pull" => {
            let (out, err) =
                run_git_checked(&repo_root, &["pull", "--ff-only"], GIT_NETWORK_TIMEOUT).await?;
            (
                out,
                err,
                "Fast-forward pulled latest commits.".to_owned(),
                Vec::new(),
            )
        }
        "push" => {
            if !confirmed {
                return Err(GitActionError::BadRequest(
                    "Explicit confirmation is required before pushing to a remote.".to_owned(),
                ));
            }
            let args: Vec<&str> = if set_upstream {
                let target_remote = validated_remote.as_deref().unwrap_or("origin");
                vec!["push", "-u", "--", target_remote, "HEAD"]
            } else if let Some(r) = validated_remote.as_deref() {
                vec!["push", "--", r, "HEAD"]
            } else {
                vec!["push"]
            };
            let (out, err) = run_git_checked(&repo_root, &args, GIT_NETWORK_TIMEOUT).await?;
            let combined = combine_trimmed_output(&out, &err);
            let urls = extract_remote_pr_urls(&combined);
            let msg = if urls.is_empty() {
                "Pushed commits to remote.".to_owned()
            } else {
                "Pushed commits — remote provided a PR/MR link.".to_owned()
            };
            (out, err, msg, urls)
        }
        _ => {
            return Err(GitActionError::BadRequest(
                "Unsupported sync action (expected fetch, pull, or push).".to_owned(),
            ));
        }
    };
    let status = git_status_summary(cwd).await;
    Ok(GitActionResponse {
        ok: true,
        action: format!("sync:{action}"),
        summary,
        output: combine_trimmed_output(&stdout, &stderr),
        remote_urls,
        status,
    })
}
