//! Source-side Git inspection, ephemeral WIP checkpoint capture, and delta `git bundle` packing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use crate::fleet_transfer::sha256_hex;
use crate::host_identity::generate_host_id;
use crate::host_manifest::sanitize_git_remote_url;
use crate::run_checkpoints::{CHECKPOINT_REF_PREFIX, resolve_git_repo_root};
use crate::workspace_cmd::GIT_COMMAND_TIMEOUT;
use crate::worktree_teleport_types::{
    MAX_NEGOTIATE_CANDIDATES, MAX_TELEPORT_CHECKPOINTS, TELEPORT_BUNDLE_TIMEOUT,
    TELEPORT_REF_PREFIX, TempFileGuard, compute_hardened_diff_summary, is_valid_git_sha,
    repo_git_lock, run_hardened_git, sanitize_teleport_slug, teleport_repo_key,
    write_private_temp_file,
};
/// Inspected metadata for a source Git worktree ready to teleport.
#[derive(Debug, Clone)]
pub struct SourceRepoInfo {
    pub repo_root: PathBuf,
    pub repo_name: String,
    pub git_remote_url: Option<String>,
    pub repo_key: String,
    pub branch: String,
    pub head_sha: String,
    pub candidate_shas: Vec<String>,
    pub is_dirty: bool,
    pub diff_summary: Option<String>,
}

/// Packed Git bundle payload plus digest and metadata for transport to a sibling peer.
#[derive(Debug, Clone)]
pub struct PackedWorktreeBundle {
    pub pack_id: String,
    pub head_sha: String,
    pub has_wip: bool,
    pub checkpoint_count: usize,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub diff_summary: Option<String>,
}

/// Inspects the Git repository containing `cwd`, gathering `HEAD`, dirty status, and base candidates.
pub async fn inspect_source_repo(cwd: &Path) -> Result<SourceRepoInfo> {
    let repo_root = resolve_git_repo_root(cwd)
        .await
        .ok_or_else(|| anyhow::anyhow!("working directory is not inside a Git repository"))?;

    let head_sha = run_hardened_git(
        &repo_root,
        &["rev-parse", "--verify", "HEAD"],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .context("repository has no commits (unborn HEAD)")?
    .trim()
    .to_owned();
    if !is_valid_git_sha(&head_sha) {
        bail!("invalid HEAD commit SHA");
    }

    let branch = run_hardened_git(
        &repo_root,
        &["symbolic-ref", "--short", "HEAD"],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .map_or_else(|_| "detached".to_owned(), |s| s.trim().to_owned());

    let git_remote_url = run_hardened_git(
        &repo_root,
        &["config", "--get", "remote.origin.url"],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .ok()
    .map(|s| sanitize_git_remote_url(s.trim()))
    .filter(|s| !s.is_empty());

    let repo_name = resolve_canonical_repo_name(&repo_root).await;
    let repo_key = teleport_repo_key(git_remote_url.as_deref(), &repo_name);

    let status_out = run_hardened_git(
        &repo_root,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--",
            ".",
            ":!.redstart-worktrees",
            ":!.redstart-artifacts",
        ],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .unwrap_or_default();
    let is_dirty = !status_out.trim().is_empty();
    let diff_summary = if is_dirty {
        compute_hardened_diff_summary(&repo_root).await
    } else {
        None
    };

    let candidate_shas = collect_base_candidates(&repo_root, &head_sha).await;

    Ok(SourceRepoInfo {
        repo_root,
        repo_name,
        git_remote_url,
        repo_key,
        branch,
        head_sha,
        candidate_shas,
        is_dirty,
        diff_summary,
    })
}

async fn resolve_canonical_repo_name(repo_root: &Path) -> String {
    if let Ok(common_dir) = run_hardened_git(
        repo_root,
        &["rev-parse", "--git-common-dir"],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    {
        let trimmed = common_dir.trim();
        let common_path = if Path::new(trimmed).is_absolute() {
            PathBuf::from(trimmed)
        } else {
            repo_root.join(trimmed)
        };
        if let Ok(canon) = tokio::fs::canonicalize(&common_path).await
            && canon.file_name().and_then(|n| n.to_str()) == Some(".git")
            && let Some(parent_name) = canon
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
            && !parent_name.is_empty()
        {
            return parent_name.to_owned();
        }
    }
    repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("repo")
        .to_owned()
}

async fn collect_base_candidates(repo_root: &Path, head_sha: &str) -> Vec<String> {
    let (mut seen, mut out) = (HashSet::new(), Vec::with_capacity(MAX_NEGOTIATE_CANDIDATES));
    let mut push_sha = |sha: String| {
        let s = sha.trim().to_ascii_lowercase();
        if out.len() < MAX_NEGOTIATE_CANDIDATES && is_valid_git_sha(&s) && seen.insert(s.clone()) {
            out.push(s);
        }
    };
    push_sha(head_sha.to_owned());
    for r in ["origin/main", "origin/master", "main", "master"] {
        if let Ok(mb) = run_hardened_git(
            repo_root,
            &["merge-base", "HEAD", r],
            &[],
            GIT_COMMAND_TIMEOUT,
        )
        .await
        {
            push_sha(mb);
        }
    }
    if let Ok(revs) = run_hardened_git(
        repo_root,
        &["rev-list", "--first-parent", "-n", "16", "HEAD"],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    {
        revs.lines().for_each(|l| push_sha(l.to_owned()));
    }
    out
}

async fn capture_ephemeral_wip_commit(
    repo_root: &Path,
    head_sha: &str,
    pack_id: &str,
) -> Result<String> {
    let idx_path =
        std::env::temp_dir().join(format!("redstart-tp-{}-{pack_id}.idx", std::process::id()));
    write_private_temp_file(&idx_path, &[]).context("failed creating private temp git index")?;
    let _idx_guard = TempFileGuard(idx_path.clone());
    let idx_str = idx_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("non-UTF-8 temporary index path"))?;
    let idx_env = [("GIT_INDEX_FILE", idx_str)];

    run_hardened_git(
        repo_root,
        &["read-tree", "HEAD"],
        &idx_env,
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .context("git read-tree HEAD failed")?;
    run_hardened_git(
        repo_root,
        &[
            "add",
            "-A",
            "--",
            ".",
            ":!.redstart-worktrees",
            ":!.redstart-artifacts",
        ],
        &idx_env,
        TELEPORT_BUNDLE_TIMEOUT,
    )
    .await
    .context("git add -A into temp index failed")?;
    let tree_sha = run_hardened_git(repo_root, &["write-tree"], &idx_env, GIT_COMMAND_TIMEOUT)
        .await
        .context("git write-tree failed")?
        .trim()
        .to_owned();

    let commit_env = [
        ("GIT_AUTHOR_NAME", "Redstart Teleport"),
        ("GIT_AUTHOR_EMAIL", "redstart@local"),
        ("GIT_COMMITTER_NAME", "Redstart Teleport"),
        ("GIT_COMMITTER_EMAIL", "redstart@local"),
    ];
    let msg = format!("redstart worktree teleport wip {pack_id}");
    let commit_sha = run_hardened_git(
        repo_root,
        &["commit-tree", &tree_sha, "-p", head_sha, "-m", &msg],
        &commit_env,
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .context("git commit-tree failed")?
    .trim()
    .to_owned();
    if !is_valid_git_sha(&commit_sha) {
        bail!("invalid WIP snapshot commit SHA");
    }
    Ok(commit_sha)
}

async fn list_recent_checkpoint_refs(repo_root: &Path) -> Vec<String> {
    let Ok(out) = run_hardened_git(
        repo_root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)",
            CHECKPOINT_REF_PREFIX,
        ],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    else {
        return Vec::new();
    };
    out.lines()
        .map(str::trim)
        .filter(|r| r.starts_with(CHECKPOINT_REF_PREFIX) && !r.contains(".."))
        .take(MAX_TELEPORT_CHECKPOINTS)
        .map(str::to_owned)
        .collect()
}

async fn delete_temp_refs(repo_root: &Path, refs: &[String]) {
    for r in refs {
        if let Err(err) = run_hardened_git(
            repo_root,
            &["update-ref", "-d", r],
            &[],
            GIT_COMMAND_TIMEOUT,
        )
        .await
        {
            tracing::warn!(ref_name = %r, error = %err, "failed deleting temporary teleport ref");
        }
    }
}

/// Packs an ephemeral delta (or full) Git bundle containing `HEAD`, optional WIP snapshot,
/// and optional `refs/redstart/checkpoints/*` refs.
pub async fn pack_worktree_bundle(
    repo: &SourceRepoInfo,
    common_base_sha: Option<&str>,
    include_wip: bool,
    include_checkpoints: bool,
    max_bytes: usize,
) -> Result<PackedWorktreeBundle> {
    let lock = repo_git_lock(&repo.repo_root);
    let _repo_guard = lock.lock().await;
    let pack_id = sanitize_teleport_slug(&generate_host_id()[..12]);
    let head_ref = format!("{TELEPORT_REF_PREFIX}pack-{pack_id}/head");
    let wip_ref = format!("{TELEPORT_REF_PREFIX}pack-{pack_id}/wip");

    let mut created_refs = Vec::new();
    let result = pack_worktree_bundle_inner(
        repo,
        common_base_sha,
        include_wip,
        include_checkpoints,
        max_bytes,
        &pack_id,
        &head_ref,
        &wip_ref,
        &mut created_refs,
    )
    .await;
    delete_temp_refs(&repo.repo_root, &created_refs).await;
    result
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn pack_worktree_bundle_inner(
    repo: &SourceRepoInfo,
    common_base_sha: Option<&str>,
    include_wip: bool,
    include_checkpoints: bool,
    max_bytes: usize,
    pack_id: &str,
    head_ref: &str,
    wip_ref: &str,
    created_refs: &mut Vec<String>,
) -> Result<PackedWorktreeBundle> {
    let mut has_wip = false;
    let mut wip_sha = None;
    if include_wip && repo.is_dirty {
        let sha = capture_ephemeral_wip_commit(&repo.repo_root, &repo.head_sha, pack_id).await?;
        wip_sha = Some(sha);
        has_wip = true;
    }

    let checkpoints = if include_checkpoints {
        list_recent_checkpoint_refs(&repo.repo_root).await
    } else {
        Vec::new()
    };

    let valid_base = match common_base_sha
        .map(str::trim)
        .filter(|s| is_valid_git_sha(s))
    {
        Some(base) => {
            let is_anc = run_hardened_git(
                &repo.repo_root,
                &["merge-base", "--is-ancestor", base, &repo.head_sha],
                &[],
                GIT_COMMAND_TIMEOUT,
            )
            .await
            .is_ok();
            is_anc.then(|| base.to_ascii_lowercase())
        }
        None => None,
    };

    let head_matches_base = valid_base
        .as_deref()
        .is_some_and(|b| b.eq_ignore_ascii_case(&repo.head_sha));

    // Fast path: receiver already has HEAD, no WIP changes, and no checkpoints to ship.
    if head_matches_base && !has_wip && checkpoints.is_empty() {
        return Ok(PackedWorktreeBundle {
            pack_id: pack_id.to_owned(),
            head_sha: repo.head_sha.clone(),
            has_wip: false,
            checkpoint_count: 0,
            bytes: Vec::new(),
            sha256: sha256_hex(&[]),
            diff_summary: repo.diff_summary.clone(),
        });
    }

    run_hardened_git(
        &repo.repo_root,
        &["update-ref", "--", head_ref, &repo.head_sha],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .context("failed creating temporary teleport head ref")?;
    created_refs.push(head_ref.to_owned());

    if let Some(wsha) = &wip_sha {
        run_hardened_git(
            &repo.repo_root,
            &["update-ref", "--", wip_ref, wsha],
            &[],
            GIT_COMMAND_TIMEOUT,
        )
        .await
        .context("failed creating temporary teleport wip ref")?;
        created_refs.push(wip_ref.to_owned());
    }

    let bundle_path = std::env::temp_dir().join(format!(
        "redstart-bundle-{}-{pack_id}.bundle",
        std::process::id()
    ));
    write_private_temp_file(&bundle_path, &[])
        .context("failed creating private temp teleport bundle")?;
    let _bundle_guard = TempFileGuard(bundle_path.clone());
    let bundle_str = bundle_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("non-UTF-8 bundle temp path"))?;

    let checkpoints_only_above_base = head_matches_base && !has_wip && !checkpoints.is_empty();
    let mut args: Vec<String> = vec![
        "bundle".to_owned(),
        "create".to_owned(),
        bundle_str.to_owned(),
    ];
    let exclude_base = valid_base.as_deref().map(|b| format!("^{b}"));
    if !head_matches_base {
        args.push(head_ref.to_owned());
    }
    if has_wip {
        args.push(wip_ref.to_owned());
    }
    for ckpt in &checkpoints {
        args.push(ckpt.clone());
    }
    if let Some(neg) = &exclude_base {
        args.push(neg.clone());
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(err) =
        run_hardened_git(&repo.repo_root, &arg_refs, &[], TELEPORT_BUNDLE_TIMEOUT).await
    {
        if checkpoints_only_above_base {
            // All checkpoints are already ancestors of base and HEAD == base with clean tree.
            return Ok(PackedWorktreeBundle {
                pack_id: pack_id.to_owned(),
                head_sha: repo.head_sha.clone(),
                has_wip: false,
                checkpoint_count: 0,
                bytes: Vec::new(),
                sha256: sha256_hex(&[]),
                diff_summary: repo.diff_summary.clone(),
            });
        }
        if exclude_base.is_some() && !has_wip {
            let mut full_args = vec!["bundle", "create", bundle_str, head_ref];
            for ckpt in &checkpoints {
                full_args.push(ckpt.as_str());
            }
            run_hardened_git(&repo.repo_root, &full_args, &[], TELEPORT_BUNDLE_TIMEOUT)
                .await
                .with_context(|| format!("git bundle create failed (initial: {err})"))?;
        } else {
            return Err(err).context("git bundle create failed");
        }
    }

    let meta = tokio::fs::metadata(&bundle_path)
        .await
        .context("failed reading packed bundle metadata")?;
    let len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    if len > max_bytes {
        bail!(
            "teleport bundle ({len} bytes) exceeds limit ({max_bytes} bytes); commit or reduce large untracked files, or raise REDSTART_MAX_TELEPORT_BYTES"
        );
    }
    let bytes = tokio::fs::read(&bundle_path)
        .await
        .context("failed reading packed bundle bytes")?;
    let sha256 = sha256_hex(&bytes);

    Ok(PackedWorktreeBundle {
        pack_id: pack_id.to_owned(),
        head_sha: repo.head_sha.clone(),
        has_wip,
        checkpoint_count: checkpoints.len(),
        bytes,
        sha256,
        diff_summary: repo.diff_summary.clone(),
    })
}
