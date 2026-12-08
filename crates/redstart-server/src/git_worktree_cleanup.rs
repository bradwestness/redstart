//! Safe linked Git worktree removal, prunable metadata cleanup, and verified branch deletion.

use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::git_review::validate_git_ref_name;
use crate::git_worktree::{
    MAX_WORKTREE_OUTPUT_BYTES, MAX_WORKTREE_STDERR_BYTES, compute_ahead_behind_and_merged,
    git_worktree_porcelain_list, resolve_default_base_ref, run_git_checked, worktree_is_dirty,
};
use crate::git_worktree_parse::{
    CleanupWorktreeResponse, PorcelainWorktree, WorktreeError,
    infer_candidate_repos_for_missing_worktree, managed_worktree_root_for,
    resolve_path_best_effort,
};
use crate::workspace_cmd::{GIT_COMMAND_TIMEOUT, run_command_output_bounded};

struct CleanupTarget {
    main_repo: PathBuf,
    resolved_path: PathBuf,
    entry: PorcelainWorktree,
    dir_exists: bool,
}

async fn resolve_cleanup_target(
    worktree_path: &Path,
    repo_hints: &[PathBuf],
) -> Result<CleanupTarget, WorktreeError> {
    if let Ok(canon_target) = tokio::fs::canonicalize(worktree_path).await {
        let entries = git_worktree_porcelain_list(&canon_target).await?;
        let main_repo = tokio::fs::canonicalize(Path::new(&entries[0].path))
            .await
            .map_err(|err| WorktreeError::Internal(format!("invalid main repo: {err}")))?;
        if canon_target == main_repo {
            return Err(WorktreeError::BadRequest(
                "Cannot remove the primary repository working tree.".to_owned(),
            ));
        }
        let entry = entries
            .iter()
            .skip(1)
            .find(|e| resolve_path_best_effort(Path::new(&e.path)) == canon_target)
            .cloned()
            .ok_or_else(|| {
                WorktreeError::NotFound(
                    "Target path is not a registered linked Git worktree.".to_owned(),
                )
            })?;
        return Ok(CleanupTarget {
            main_repo,
            resolved_path: canon_target,
            entry,
            dir_exists: true,
        });
    }

    let resolved_target = resolve_path_best_effort(worktree_path);
    let mut candidates: Vec<PathBuf> = repo_hints.to_vec();
    for inferred in infer_candidate_repos_for_missing_worktree(&resolved_target)
        .into_iter()
        .chain(infer_candidate_repos_for_missing_worktree(worktree_path))
    {
        if !candidates.contains(&inferred) {
            candidates.push(inferred);
        }
    }
    for cand in candidates {
        if !cand.is_dir() {
            continue;
        }
        let Ok(entries) = git_worktree_porcelain_list(&cand).await else {
            continue;
        };
        let Ok(main_repo) = tokio::fs::canonicalize(Path::new(&entries[0].path)).await else {
            continue;
        };
        if resolved_target == main_repo {
            return Err(WorktreeError::BadRequest(
                "Cannot remove the primary repository working tree.".to_owned(),
            ));
        }
        if let Some(entry) = entries.iter().skip(1).find(|e| {
            let ep = Path::new(&e.path);
            resolve_path_best_effort(ep) == resolved_target && (e.prunable || !ep.exists())
        }) {
            return Ok(CleanupTarget {
                main_repo,
                resolved_path: resolved_target,
                entry: entry.clone(),
                dir_exists: false,
            });
        }
    }
    Err(WorktreeError::NotFound(
        "Worktree directory does not exist.".to_owned(),
    ))
}

async fn maybe_delete_worktree_branch(
    main_repo: &Path,
    entry: &PorcelainWorktree,
    base_ref: Option<&str>,
    force: bool,
) -> (Option<String>, Option<String>) {
    let Some(branch) = entry.branch.as_deref().filter(|b| !b.is_empty()) else {
        return (None, None);
    };
    if branch == "main"
        || branch == "master"
        || Some(branch) == base_ref
        || validate_git_ref_name(branch).is_err()
    {
        return (None, None);
    }
    let verified_merged = force
        || compute_ahead_behind_and_merged(main_repo, Some(branch), "", base_ref)
            .await
            .2;
    let flag = if verified_merged { "-D" } else { "-d" };
    match run_git_checked(main_repo, &["branch", flag, "--", branch]).await {
        Ok(_) => (Some(branch.to_owned()), None),
        Err(err) => {
            let detail = err.lines().next().unwrap_or("branch is not fully merged");
            (None, Some(format!("Branch '{branch}' was kept: {detail}")))
        }
    }
}

/// Safely removes a linked Git worktree (never the main working tree) and optionally deletes its
/// local branch.
///
/// # Errors
/// Returns [`WorktreeError`] if the path is not a linked worktree, is dirty/locked without `force`,
/// or `git worktree remove` / `prune` fails.
pub async fn cleanup_worktree(
    worktree_path: &Path,
    delete_branch: bool,
    force: bool,
) -> Result<CleanupWorktreeResponse, WorktreeError> {
    cleanup_worktree_with_hints(worktree_path, &[], delete_branch, force).await
}

/// Like [`cleanup_worktree`], accepting candidate `repo_hints` to locate the main repository when
/// pruning a worktree whose directory has already been removed from disk.
///
/// # Errors
/// Returns [`WorktreeError`] if the path is not a linked worktree, is dirty/locked without `force`,
/// or `git worktree remove` / `prune` fails.
pub async fn cleanup_worktree_with_hints(
    worktree_path: &Path,
    repo_hints: &[PathBuf],
    delete_branch: bool,
    force: bool,
) -> Result<CleanupWorktreeResponse, WorktreeError> {
    let target = resolve_cleanup_target(worktree_path, repo_hints).await?;
    if target.entry.locked && !force {
        return Err(WorktreeError::Conflict(
            "Worktree is locked. Unlock it or enable force cleanup.".to_owned(),
        ));
    }
    let wt_str = target.resolved_path.to_string_lossy().into_owned();
    if target.dir_exists {
        if !force && worktree_is_dirty(&target.resolved_path).await {
            return Err(WorktreeError::Conflict(
                "Worktree has uncommitted changes. Commit/stash them or enable force cleanup."
                    .to_owned(),
            ));
        }
        let mut rm_cmd = Command::new("git");
        rm_cmd
            .arg("-C")
            .arg(&target.main_repo)
            .args(["worktree", "remove"]);
        if force {
            rm_cmd.arg("--force");
            if target.entry.locked {
                rm_cmd.arg("--force");
            }
        }
        rm_cmd.args(["--", &wt_str]);
        run_command_output_bounded(
            rm_cmd,
            MAX_WORKTREE_OUTPUT_BYTES,
            MAX_WORKTREE_STDERR_BYTES,
            GIT_COMMAND_TIMEOUT,
        )
        .await
        .map_err(|err| WorktreeError::Conflict(format!("git worktree remove failed: {err}")))?;
        let _ = run_git_checked(&target.main_repo, &["worktree", "prune"]).await;
    } else {
        if target.entry.locked && force {
            run_git_checked(
                &target.main_repo,
                &["worktree", "unlock", "--", &target.entry.path],
            )
            .await
            .map_err(|err| WorktreeError::Conflict(format!("git worktree unlock failed: {err}")))?;
        }
        run_git_checked(&target.main_repo, &["worktree", "prune"])
            .await
            .map_err(|err| WorktreeError::Conflict(format!("git worktree prune failed: {err}")))?;
    }

    let base_ref = resolve_default_base_ref(&target.main_repo).await;
    let (removed_branch, branch_delete_warning) = if delete_branch {
        maybe_delete_worktree_branch(&target.main_repo, &target.entry, base_ref.as_deref(), force)
            .await
    } else {
        (None, None)
    };
    if let Some(root) = managed_worktree_root_for(&target.main_repo) {
        let _ = tokio::fs::remove_dir(&root).await;
    }
    Ok(CleanupWorktreeResponse {
        removed_path: wt_str,
        main_repo_path: target.main_repo.to_string_lossy().into_owned(),
        deleted_branch: removed_branch,
        pruned: true,
        branch_delete_warning,
    })
}
