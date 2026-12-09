//! Lightweight hidden Git tree snapshots (`refs/redstart/checkpoints/<run_id>/<step>`)
//! for zero-`git log`-pollution pre-/post-turn checkpointing, diff summaries, safe rewind,
//! and bounded retention pruning.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use tokio::process::Command;

use crate::git_actions_routes::RepoActionGuard;
use crate::git_review::validate_git_ref_name;
use crate::host_identity::generate_host_id;
use crate::run_types::validate_run_id;
use crate::workspace_cmd::{GIT_COMMAND_TIMEOUT, run_command_output_bounded};

#[path = "run_checkpoints_fs.rs"]
mod fs_cleanup;

use fs_cleanup::{prepare_tree_restore_path, remove_contained_file};

pub const CHECKPOINT_REF_PREFIX: &str = "refs/redstart/checkpoints/";
pub const DEFAULT_CHECKPOINT_RETENTION_DAYS: u64 = 14;
pub const MAX_CHECKPOINTS_PER_REPO: usize = 64;
const MAX_CHECKPOINT_OUT_BYTES: usize = 512 * 1024;
const MAX_CHECKPOINT_PATHLIST_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHECKPOINT_ERR_BYTES: usize = 16 * 1024;

/// Captured hidden Git tree snapshot anchored under `refs/redstart/checkpoints/<run_id>/<step>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedCheckpoint {
    pub checkpoint_ref: String,
    pub commit_sha: String,
    pub repo_root: PathBuf,
}

struct TempIndexGuard(PathBuf);

impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn run_git_env(cwd: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Result<String> {
    run_git_env_bounded(cwd, args, extra_env, MAX_CHECKPOINT_OUT_BYTES).await
}

async fn run_git_env_bounded(
    cwd: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    max_out_bytes: usize,
) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let (stdout, _stderr, truncated) = run_command_output_bounded(
        cmd,
        max_out_bytes,
        MAX_CHECKPOINT_ERR_BYTES,
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    if truncated {
        bail!("git checkpoint output truncated");
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Resolves the Git repository top-level directory containing `cwd`, if any.
pub(crate) async fn resolve_git_repo_root(cwd: &Path) -> Option<PathBuf> {
    if !cwd.is_dir() {
        return None;
    }
    let root = run_git_env(cwd, &["rev-parse", "--show-toplevel"], &[])
        .await
        .ok()?
        .trim()
        .to_owned();
    (!root.is_empty()).then(|| PathBuf::from(root))
}

async fn resolve_git_repo_and_head(cwd: &Path) -> Option<(PathBuf, String)> {
    let repo_root = resolve_git_repo_root(cwd).await?;
    let head = run_git_env(
        &repo_root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        &[],
    )
    .await
    .ok()?
    .trim()
    .to_owned();
    (!head.is_empty()).then_some((repo_root, head))
}

fn validate_checkpoint_ref(checkpoint_ref: &str) -> Result<String> {
    let trimmed = checkpoint_ref.trim();
    if !trimmed.starts_with(CHECKPOINT_REF_PREFIX) {
        bail!("checkpoint ref must start with `{CHECKPOINT_REF_PREFIX}`");
    }
    validate_git_ref_name(trimmed).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(trimmed.to_owned())
}

fn validate_step_tag(step_tag: &str) -> Result<String> {
    let trimmed = step_tag.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        bail!("checkpoint step tag must be 1..=64 chars");
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("checkpoint step tag contains invalid characters");
    }
    Ok(trimmed.to_owned())
}

/// Captures a lightweight hidden Git tree snapshot of the current working tree (tracked edits
/// and non-ignored untracked files) without touching `HEAD`, branches, or the real Git index.
///
/// Returns `Ok(None)` cleanly when `cwd` is not a Git repository or has an unborn `HEAD`.
pub async fn capture_hidden_checkpoint(
    cwd: &Path,
    run_id: &str,
    step_tag: &str,
) -> Result<Option<CapturedCheckpoint>> {
    let clean_run = validate_run_id(run_id)?;
    let clean_step = validate_step_tag(step_tag)?;
    let Some((repo_root, head_sha)) = resolve_git_repo_and_head(cwd).await else {
        return Ok(None);
    };

    let checkpoint_ref = format!("{CHECKPOINT_REF_PREFIX}{clean_run}/{clean_step}");
    validate_checkpoint_ref(&checkpoint_ref)?;

    let idx_path = std::env::temp_dir().join(format!(
        "redstart-ckpt-{}-{}.idx",
        std::process::id(),
        &generate_host_id()[..12]
    ));
    let _guard = TempIndexGuard(idx_path.clone());
    let idx_str = idx_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("non-UTF-8 temp index path"))?;
    let idx_env = [("GIT_INDEX_FILE", idx_str)];

    run_git_env(&repo_root, &["read-tree", "HEAD"], &idx_env)
        .await
        .context("git read-tree HEAD failed")?;
    run_git_env(&repo_root, &["add", "-A"], &idx_env)
        .await
        .context("git add -A into temp index failed")?;
    let tree_sha = run_git_env(&repo_root, &["write-tree"], &idx_env)
        .await
        .context("git write-tree failed")?
        .trim()
        .to_owned();

    let commit_msg = format!("redstart checkpoint {clean_run} {clean_step}");
    let commit_env = [
        ("GIT_AUTHOR_NAME", "Redstart"),
        ("GIT_AUTHOR_EMAIL", "redstart@local"),
        ("GIT_COMMITTER_NAME", "Redstart"),
        ("GIT_COMMITTER_EMAIL", "redstart@local"),
    ];
    let commit_sha = run_git_env(
        &repo_root,
        &["commit-tree", &tree_sha, "-p", &head_sha, "-m", &commit_msg],
        &commit_env,
    )
    .await
    .context("git commit-tree failed")?
    .trim()
    .to_owned();

    run_git_env(
        &repo_root,
        &["update-ref", "--", &checkpoint_ref, &commit_sha],
        &[],
    )
    .await
    .context("git update-ref failed")?;

    Ok(Some(CapturedCheckpoint {
        checkpoint_ref,
        commit_sha,
        repo_root,
    }))
}

/// Summarizes working-tree changes relative to `checkpoint_ref` (or `HEAD` if no checkpoint ref),
/// returning a concise string such as `"3 files changed, 42 insertions(+), 11 deletions(-)"`.
pub async fn compute_checkpoint_diff_summary(
    cwd: &Path,
    checkpoint_ref: Option<&str>,
) -> Option<String> {
    let (repo_root, _head) = resolve_git_repo_and_head(cwd).await?;
    let target = match checkpoint_ref {
        Some(r) => validate_checkpoint_ref(r).ok()?,
        None => "HEAD".to_owned(),
    };
    let shortstat = run_git_env(
        &repo_root,
        &["diff", "--shortstat", "--end-of-options", &target],
        &[],
    )
    .await
    .ok()
    .map_or_default(|s| s.trim().to_owned());

    let untracked = run_git_env(
        &repo_root,
        &["ls-files", "--others", "--exclude-standard"],
        &[],
    )
    .await
    .ok()
    .map_or(0usize, |s| {
        s.lines().filter(|l| !l.trim().is_empty()).count()
    });

    match (shortstat.is_empty(), untracked) {
        (true, 0) => Some("Working tree clean".to_owned()),
        (true, n) => Some(format!(
            "{n} untracked file{}",
            if n == 1 { "" } else { "s" }
        )),
        (false, 0) => Some(shortstat),
        (false, n) => Some(format!("{shortstat} · +{n} untracked")),
    }
}

/// Safely rewinds the repository working tree back to the exact file tree captured at
/// `checkpoint_ref` without moving `HEAD` or mutating commit history.
///
/// Captures a safety backup ref (`refs/redstart/checkpoints/<run_id>/pre-rewind-<ts>`) first so
/// any partial edits made before the rewind remain recoverable.
pub async fn rewind_to_checkpoint(
    cwd: &Path,
    run_id: &str,
    checkpoint_ref: &str,
) -> Result<Option<String>> {
    let clean_run = validate_run_id(run_id)?;
    let valid_ref = validate_checkpoint_ref(checkpoint_ref)?;
    let Some((repo_root, _head)) = resolve_git_repo_and_head(cwd).await else {
        bail!("directory is not a Git repository");
    };

    let Some(_guard) = RepoActionGuard::try_acquire(repo_root.clone()) else {
        bail!("another Git operation is already in progress in this repository");
    };

    // Verify target checkpoint ref still exists before touching the working tree.
    run_git_env(
        &repo_root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &valid_ref,
        ],
        &[],
    )
    .await
    .with_context(|| format!("checkpoint `{valid_ref}` no longer exists"))?;

    // Capture a safety backup of the current state before rewinding.
    let ts = unix_now_secs();
    let backup_ref = capture_hidden_checkpoint(&repo_root, &clean_run, &format!("pre-rewind-{ts}"))
        .await
        .ok()
        .flatten()
        .map(|c| c.checkpoint_ref);

    // Collect all three file lists with a generous cap and fail cleanly before mutating the tree.
    let tree_files_raw = run_git_env_bounded(
        &repo_root,
        &["ls-tree", "-r", "-z", "--name-only", &valid_ref],
        &[],
        MAX_CHECKPOINT_PATHLIST_BYTES,
    )
    .await
    .context("failed reading checkpoint tree")?;
    let untracked_raw = run_git_env_bounded(
        &repo_root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        &[],
        MAX_CHECKPOINT_PATHLIST_BYTES,
    )
    .await
    .context("failed listing untracked files before rewind")?;
    let tracked_raw = run_git_env_bounded(
        &repo_root,
        &["ls-files", "-z"],
        &[],
        MAX_CHECKPOINT_PATHLIST_BYTES,
    )
    .await
    .context("failed listing tracked files before rewind")?;

    let tree_files: HashSet<&str> = tree_files_raw
        .split('\0')
        .filter(|p| !p.is_empty())
        .collect();

    // Remove untracked non-ignored files that were created after the checkpoint.
    for rel in untracked_raw.split('\0').filter(|p| !p.is_empty()) {
        if !tree_files.contains(rel) {
            remove_contained_file(&repo_root, rel);
        }
    }

    // Remove currently tracked files that were not present in the checkpoint tree.
    for rel in tracked_raw.split('\0').filter(|p| !p.is_empty()) {
        if !tree_files.contains(rel) {
            remove_contained_file(&repo_root, rel);
        }
    }

    // Verify no checkpoint target traverses an intermediate symlink and clear any empty
    // directories blocking files that exist in the checkpoint tree (e.g. a file replaced with
    // a directory after the checkpoint).
    for rel in &tree_files {
        prepare_tree_restore_path(&repo_root, rel)?;
    }

    // Restore every file from the checkpoint tree and re-align index to HEAD.
    run_git_env(&repo_root, &["checkout", &valid_ref, "--", "."], &[])
        .await
        .context("git checkout from checkpoint failed")?;
    let _ = run_git_env(&repo_root, &["reset", "--mixed", "--quiet", "HEAD"], &[]).await;

    Ok(backup_ref)
}

/// Prunes expired or excess hidden checkpoint refs under `refs/redstart/checkpoints/` for a repo,
/// strictly preserving any ref present in `protected_refs`.
pub async fn prune_repo_checkpoints<S: std::hash::BuildHasher>(
    cwd: &Path,
    protected_refs: &HashSet<String, S>,
    retention_days: u64,
    max_refs: usize,
) -> usize {
    let Some((repo_root, _head)) = resolve_git_repo_and_head(cwd).await else {
        return 0;
    };
    let Ok(raw) = run_git_env_bounded(
        &repo_root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)\t%(committerdate:unix)",
            CHECKPOINT_REF_PREFIX,
        ],
        &[],
        MAX_CHECKPOINT_PATHLIST_BYTES,
    )
    .await
    else {
        return 0;
    };

    let now = unix_now_secs();
    let max_age_secs = retention_days.saturating_mul(86_400);
    let mut kept = 0usize;
    let mut pruned = 0usize;

    for line in raw.lines() {
        let Some((ref_name, ts_str)) = line.split_once('\t') else {
            continue;
        };
        if !ref_name.starts_with(CHECKPOINT_REF_PREFIX) {
            continue;
        }
        if protected_refs.contains(ref_name) {
            kept += 1;
            continue;
        }
        let ref_ts = ts_str.trim().parse::<u64>().unwrap_or(0);
        let expired = retention_days > 0 && now.saturating_sub(ref_ts) > max_age_secs;
        let over_cap = kept >= max_refs;
        if expired || over_cap {
            if run_git_env(&repo_root, &["update-ref", "-d", "--", ref_name], &[])
                .await
                .is_ok()
            {
                pruned += 1;
            }
        } else {
            kept += 1;
        }
    }
    pruned
}

/// Prunes expired or excess hidden checkpoint refs across all tracked durable-run repositories.
pub async fn prune_all_checkpoints(db: &crate::db::ServerDb) -> usize {
    let Ok((cwds, protected)) = crate::run_store::list_checkpoint_pruning_context(db.pool()).await
    else {
        return 0;
    };
    let mut total = 0usize;
    let mut seen_roots = HashSet::new();
    for cwd in cwds {
        let path = PathBuf::from(&cwd);
        if !path.is_dir() {
            continue;
        }
        if let Some((root, _)) = resolve_git_repo_and_head(&path).await
            && seen_roots.insert(root.clone())
        {
            total += prune_repo_checkpoints(
                &root,
                &protected,
                DEFAULT_CHECKPOINT_RETENTION_DAYS,
                MAX_CHECKPOINTS_PER_REPO,
            )
            .await;
        }
    }
    total
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Spawns a bounded background task to capture and persist a hidden Git checkpoint for a run.
pub(crate) fn spawn_checkpoint_capture(
    permits: std::sync::Arc<tokio::sync::Semaphore>,
    db: crate::db::ServerDb,
    run_id: String,
    cwd: PathBuf,
    is_pre_turn: bool,
    step_tag: &'static str,
) {
    tokio::spawn(async move {
        let Ok(_permit) = permits.acquire_owned().await else {
            return;
        };
        match capture_hidden_checkpoint(&cwd, &run_id, step_tag).await {
            Ok(Some(ckpt)) => {
                let _ = crate::run_store::record_run_checkpoint(
                    db.pool(),
                    &run_id,
                    is_pre_turn,
                    &ckpt.checkpoint_ref,
                    &ckpt.commit_sha,
                )
                .await;
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(run_id = %run_id, step_tag, error = %err, "Failed capturing hidden Git checkpoint");
            }
        }
    });
}
