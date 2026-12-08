//! Isolated Git worktree creation, discovery, merge/dirty status inspection, and safe cleanup.

use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::git_review::validate_git_ref_name;
pub use crate::git_worktree_cleanup::{cleanup_worktree, cleanup_worktree_with_hints};
pub use crate::git_worktree_parse::{
    CleanupWorktreeResponse, CreateWorktreeResponse, WorktreeError, WorktreeInfo,
    WorktreeListResponse, derive_worktree_dir_slug, sanitize_worktree_branch,
};
use crate::git_worktree_parse::{
    PorcelainWorktree, WORKTREE_CONTAINER_DIR, is_path_managed, parse_worktree_porcelain,
    resolve_path_best_effort,
};
use crate::workspace_cmd::{
    GIT_COMMAND_TIMEOUT, run_command_output_bounded, run_git_stdout_bounded,
};

pub(crate) const MAX_WORKTREE_OUTPUT_BYTES: usize = 512 * 1024;
pub(crate) const MAX_WORKTREE_STDERR_BYTES: usize = 16 * 1024;
const MAX_REPORTED_WORKTREES: usize = 64;

pub(crate) async fn run_git_checked(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(args);
    let (stdout, _stderr, truncated) = run_command_output_bounded(
        cmd,
        MAX_WORKTREE_OUTPUT_BYTES,
        MAX_WORKTREE_STDERR_BYTES,
        GIT_COMMAND_TIMEOUT,
    )
    .await?;
    if truncated {
        return Err("git output truncated".to_owned());
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

async fn git_ref_exists(repo: &Path, rev: &str) -> bool {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options", rev]);
    run_git_stdout_bounded(cmd, 4096).await.is_ok()
}

pub(crate) async fn resolve_default_base_ref(main_repo: &Path) -> Option<String> {
    if let Ok(raw) = run_git_checked(
        main_repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .await
    {
        let trimmed = raw.trim();
        if let Some(short) = trimmed.strip_prefix("origin/") {
            if git_ref_exists(main_repo, &format!("refs/heads/{short}")).await {
                return Some(short.to_owned());
            }
            if git_ref_exists(main_repo, &format!("refs/remotes/{trimmed}")).await {
                return Some(trimmed.to_owned());
            }
        }
    }
    for cand in ["main", "master"] {
        if git_ref_exists(main_repo, &format!("refs/heads/{cand}")).await {
            return Some(cand.to_owned());
        }
    }
    if let Ok(raw) = run_git_checked(main_repo, &["symbolic-ref", "--short", "HEAD"]).await {
        let cur = raw.trim();
        if !cur.is_empty() {
            return Some(cur.to_owned());
        }
    }
    git_ref_exists(main_repo, "HEAD")
        .await
        .then(|| "HEAD".to_owned())
}

pub(crate) async fn git_worktree_porcelain_list(
    cwd: &Path,
) -> Result<Vec<PorcelainWorktree>, WorktreeError> {
    let raw = run_git_checked(cwd, &["worktree", "list", "--porcelain"])
        .await
        .map_err(|_| WorktreeError::NotRepo("Directory is not a Git repository.".to_owned()))?;
    let parsed = parse_worktree_porcelain(&raw);
    if parsed.is_empty() {
        return Err(WorktreeError::NotRepo(
            "Directory is not a Git repository.".to_owned(),
        ));
    }
    Ok(parsed)
}

pub(crate) async fn worktree_is_dirty(wt_path: &Path) -> bool {
    if !wt_path.is_dir() {
        return false;
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(wt_path)
        .args(["status", "--porcelain=v1", "--untracked-files=normal"]);
    match run_git_stdout_bounded(cmd, 64 * 1024).await {
        Ok((bytes, _)) => !bytes.iter().all(u8::is_ascii_whitespace),
        Err(_) => false,
    }
}

async fn qualify_ref(main_repo: &Path, name: &str) -> String {
    let local = format!("refs/heads/{name}");
    if git_ref_exists(main_repo, &local).await {
        local
    } else {
        name.to_owned()
    }
}

pub(crate) async fn compute_ahead_behind_and_merged(
    main_repo: &Path,
    branch: Option<&str>,
    head_sha: &str,
    base_ref: Option<&str>,
) -> (u32, u32, bool) {
    let Some(base) = base_ref else {
        return (0, 0, false);
    };
    let clean_branch = branch.map(str::trim).filter(|b| !b.is_empty());
    if clean_branch == Some(base) {
        return (0, 0, true);
    }
    let target_rev = match clean_branch {
        Some(b) => format!("refs/heads/{b}"),
        None if !head_sha.is_empty() => head_sha.to_owned(),
        None => return (0, 0, false),
    };
    let qualified_base = qualify_ref(main_repo, base).await;
    if target_rev == qualified_base {
        return (0, 0, true);
    }
    let range = format!("{qualified_base}...{target_rev}");
    let Ok(out) = run_git_checked(
        main_repo,
        &["rev-list", "--left-right", "--count", &range, "--"],
    )
    .await
    else {
        return (0, 0, false);
    };
    let mut parts = out.split_whitespace();
    let (Some(behind), Some(ahead)) = (
        parts.next().and_then(|s| s.parse::<u32>().ok()),
        parts.next().and_then(|s| s.parse::<u32>().ok()),
    ) else {
        return (0, 0, false);
    };
    if ahead == 0 {
        return (0, behind, true);
    }
    let mut anc_cmd = Command::new("git");
    anc_cmd.arg("-C").arg(main_repo).args([
        "merge-base",
        "--is-ancestor",
        &target_rev,
        &qualified_base,
    ]);
    if run_git_stdout_bounded(anc_cmd, 4096).await.is_ok() {
        return (ahead, behind, true);
    }
    let cherry_merged =
        match run_git_checked(main_repo, &["cherry", &qualified_base, &target_rev]).await {
            Ok(out) => {
                let lines: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
                !lines.is_empty() && lines.iter().all(|l| l.starts_with("- "))
            }
            Err(_) => false,
        };
    (ahead, behind, cherry_merged)
}

async fn enrich_worktree(
    entry: &PorcelainWorktree,
    idx: usize,
    main_repo: &Path,
    main_repo_str: &str,
    base_ref: Option<&str>,
) -> WorktreeInfo {
    let wt_path = PathBuf::from(&entry.path);
    let canon_wt = resolve_path_best_effort(&wt_path);
    let path_str = canon_wt.to_string_lossy().into_owned();
    let is_main = idx == 0;
    let is_managed = !is_main && is_path_managed(&canon_wt, main_repo);
    let is_dirty = if entry.prunable {
        false
    } else {
        worktree_is_dirty(&canon_wt).await
    };
    let head_sha = entry.head.chars().take(7).collect::<String>();
    let (ahead, behind, is_merged) = if is_main {
        (0, 0, false)
    } else {
        compute_ahead_behind_and_merged(
            main_repo,
            entry.branch.as_deref(),
            entry.head.as_str(),
            base_ref,
        )
        .await
    };

    WorktreeInfo {
        path: path_str,
        main_repo_path: main_repo_str.to_owned(),
        branch: entry.branch.clone(),
        head_sha,
        is_main,
        is_managed,
        is_dirty,
        is_merged,
        base_ref: base_ref.map(ToOwned::to_owned),
        ahead,
        behind,
        locked: entry.locked,
        prunable: entry.prunable,
    }
}

/// Lists all Git worktrees for the repository containing `cwd`.
pub async fn list_repo_worktrees(cwd: &Path) -> WorktreeListResponse {
    let Ok(entries) = git_worktree_porcelain_list(cwd).await else {
        return WorktreeListResponse {
            is_repo: false,
            main_repo_path: None,
            default_base_ref: None,
            worktrees: Vec::new(),
        };
    };
    let raw_main = PathBuf::from(&entries[0].path);
    let main_repo = tokio::fs::canonicalize(&raw_main).await.unwrap_or(raw_main);
    let main_repo_str = main_repo.to_string_lossy().into_owned();
    let base_ref = resolve_default_base_ref(&main_repo).await;

    let mut worktrees = Vec::with_capacity(entries.len().min(MAX_REPORTED_WORKTREES));
    for (idx, entry) in entries.iter().take(MAX_REPORTED_WORKTREES).enumerate() {
        worktrees.push(
            enrich_worktree(entry, idx, &main_repo, &main_repo_str, base_ref.as_deref()).await,
        );
    }
    WorktreeListResponse {
        is_repo: true,
        main_repo_path: Some(main_repo_str),
        default_base_ref: base_ref,
        worktrees,
    }
}

async fn verify_no_symlink_components(
    base_parent: &Path,
    subdirs: &[&str],
) -> Result<(), WorktreeError> {
    let mut cur = base_parent.to_path_buf();
    for seg in subdirs {
        cur.push(seg);
        if let Ok(meta) = tokio::fs::symlink_metadata(&cur).await
            && meta.file_type().is_symlink()
        {
            return Err(WorktreeError::BadRequest(
                "Refusing to create worktree through a symlinked directory.".to_owned(),
            ));
        }
    }
    Ok(())
}

async fn allocate_unique_branch(
    main_repo: &Path,
    requested_branch: Option<&str>,
) -> Result<String, WorktreeError> {
    let (base_branch, is_auto) = sanitize_worktree_branch(requested_branch)?;
    for attempt in 0..=8u32 {
        let candidate = if attempt == 0 {
            base_branch.clone()
        } else {
            format!("{base_branch}-{attempt}")
        };
        if !git_ref_exists(main_repo, &format!("refs/heads/{candidate}")).await {
            run_git_checked(main_repo, &["check-ref-format", "--branch", &candidate])
                .await
                .map_err(|_| {
                    WorktreeError::BadRequest(format!("Invalid Git branch name '{candidate}'."))
                })?;
            return Ok(candidate);
        }
        if !is_auto {
            return Err(WorktreeError::Conflict(format!(
                "Branch '{candidate}' already exists."
            )));
        }
    }
    Err(WorktreeError::Conflict(
        "Unable to allocate a unique worktree branch name.".to_owned(),
    ))
}

async fn allocate_worktree_dir(main_repo: &Path, branch: &str) -> Result<PathBuf, WorktreeError> {
    let parent = main_repo
        .parent()
        .ok_or_else(|| WorktreeError::Internal("Repository has no parent directory.".to_owned()))?;
    let repo_name = main_repo
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| WorktreeError::Internal("Invalid repository directory name.".to_owned()))?;
    let safe_repo = derive_worktree_dir_slug(repo_name);
    verify_no_symlink_components(parent, &[WORKTREE_CONTAINER_DIR, &safe_repo]).await?;

    let container = parent.join(WORKTREE_CONTAINER_DIR).join(&safe_repo);
    tokio::fs::create_dir_all(&container)
        .await
        .map_err(|err| WorktreeError::Internal(format!("Failed creating worktree root: {err}")))?;
    let canon_container = tokio::fs::canonicalize(&container)
        .await
        .map_err(|err| WorktreeError::Internal(format!("Invalid worktree root: {err}")))?;

    let slug = derive_worktree_dir_slug(branch);
    for attempt in 0..=20u32 {
        let name = if attempt == 0 {
            slug.clone()
        } else {
            format!("{slug}-{attempt}")
        };
        let cand = canon_container.join(&name);
        if !tokio::fs::try_exists(&cand).await.unwrap_or(true) {
            if cand.parent() != Some(canon_container.as_path()) {
                return Err(WorktreeError::BadRequest(
                    "Computed worktree directory escaped container.".to_owned(),
                ));
            }
            return Ok(cand);
        }
    }
    Err(WorktreeError::Conflict(
        "Worktree directory already exists for this branch.".to_owned(),
    ))
}

/// Creates a new isolated Git worktree on a fresh branch off `base_ref` (defaults to `main`).
///
/// # Errors
/// Returns [`WorktreeError`] if `cwd` is not a repo, the branch/ref is invalid or already exists,
/// or `git worktree add` fails.
pub async fn create_worktree(
    cwd: &Path,
    requested_branch: Option<&str>,
    requested_base: Option<&str>,
) -> Result<WorktreeInfo, WorktreeError> {
    let entries = git_worktree_porcelain_list(cwd).await?;
    let raw_main = PathBuf::from(&entries[0].path);
    let main_repo = tokio::fs::canonicalize(&raw_main)
        .await
        .map_err(|err| WorktreeError::Internal(format!("invalid main repository path: {err}")))?;

    let base_ref = match requested_base.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            validate_git_ref_name(custom).map_err(WorktreeError::BadRequest)?;
            custom.to_owned()
        }
        None => resolve_default_base_ref(&main_repo).await.ok_or_else(|| {
            WorktreeError::BadRequest("Repository has no base commit yet.".to_owned())
        })?,
    };
    if !git_ref_exists(&main_repo, &format!("{base_ref}^{{commit}}")).await {
        return Err(WorktreeError::BadRequest(format!(
            "Base ref '{base_ref}' does not resolve to a commit."
        )));
    }

    let branch = allocate_unique_branch(&main_repo, requested_branch).await?;
    let target_path = allocate_worktree_dir(&main_repo, &branch).await?;
    let target_str = target_path.to_string_lossy().into_owned();

    let mut add_cmd = Command::new("git");
    add_cmd.arg("-C").arg(&main_repo).args([
        "worktree",
        "add",
        "-b",
        &branch,
        "--",
        &target_str,
        &base_ref,
    ]);
    run_command_output_bounded(
        add_cmd,
        MAX_WORKTREE_OUTPUT_BYTES,
        MAX_WORKTREE_STDERR_BYTES,
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_err(|err| WorktreeError::Internal(format!("git worktree add failed: {err}")))?;

    let canon_target = tokio::fs::canonicalize(&target_path)
        .await
        .unwrap_or(target_path);
    let list = list_repo_worktrees(&main_repo).await;
    let target_canon_str = canon_target.to_string_lossy();
    list.worktrees
        .into_iter()
        .find(|w| w.path == target_canon_str.as_ref())
        .ok_or_else(|| {
            WorktreeError::Internal(
                "Worktree was created but not found in git worktree list.".to_owned(),
            )
        })
}
