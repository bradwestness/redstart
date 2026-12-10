//! Receiver-side base commit negotiation, hardened bundle unpack, isolated worktree creation,
//! WIP working-tree restoration, and checkpoint ref import.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

use crate::git_review::validate_git_ref_name;
use crate::git_worktree_parse::{
    WORKTREE_CONTAINER_DIR, WorktreeError, derive_worktree_dir_slug, managed_worktree_root_for,
};
use crate::host_identity::generate_host_id;
use crate::host_manifest::ManifestRepoSummary;
use crate::run_checkpoints::{CHECKPOINT_REF_PREFIX, resolve_git_repo_root};
use crate::workspace_cmd::GIT_COMMAND_TIMEOUT;
use crate::worktree_teleport_types::{
    MAX_NEGOTIATE_CANDIDATES, TELEPORT_BUNDLE_TIMEOUT, TELEPORT_REF_PREFIX, TempFileGuard,
    WorktreeNegotiateRequest, WorktreeNegotiateResponse, WorktreeReceiveMeta,
    WorktreeReceiveResponse, compute_hardened_diff_summary, is_valid_git_sha,
    max_teleport_bundle_bytes, normalize_canonical_path, repo_git_lock, run_hardened_git,
    sanitize_teleport_slug, teleport_repo_key, write_private_temp_file,
};

/// Returns the isolated fallback cache directory (`~/.cache/redstart/teleports/<slug>`)
/// used when a teleported repository is not yet cloned on the receiving host.
#[must_use]
pub fn default_teleport_repo_dir(repo_name: &str) -> PathBuf {
    let base = std::env::var_os("REDSTART_TELEPORT_CACHE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| {
                    PathBuf::from(h)
                        .join(".cache")
                        .join("redstart")
                        .join("teleports")
                })
        })
        .unwrap_or_else(|| std::env::temp_dir().join("redstart-teleports"));
    base.join(sanitize_teleport_slug(repo_name))
}

/// Resolves the target local repository path for a teleported repo without creating directories.
pub async fn resolve_dest_repo_path(
    known_repos: &[ManifestRepoSummary],
    repo_name: &str,
    repo_key: Option<&str>,
    git_remote_url: Option<&str>,
    explicit_path: Option<&str>,
) -> Result<(PathBuf, bool)> {
    if let Some(raw) = explicit_path.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.len() > 4096 || raw.chars().any(char::is_control) {
            bail!("invalid dest_repo_path");
        }
        let path = PathBuf::from(raw);
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            bail!("dest_repo_path must be an absolute normalized path");
        }
        if let Some(root) = resolve_git_repo_root(&path).await {
            return Ok((root, true));
        }
        if path == default_teleport_repo_dir(repo_name) {
            return Ok((path, false));
        }
        // Only allow explicit paths that already point to a Git repo or the host's own teleport cache dir.
        bail!("dest_repo_path is not an existing Git repository on this host");
    }

    let wanted_key = repo_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || teleport_repo_key(git_remote_url, repo_name),
            str::to_ascii_lowercase,
        );

    for repo in known_repos {
        let candidate_key = teleport_repo_key(repo.git_remote_url.as_deref(), &repo.name);
        if candidate_key == wanted_key
            && let Some(root) = resolve_git_repo_root(Path::new(&repo.path)).await
        {
            return Ok((root, true));
        }
    }

    let wanted_name = repo_name.trim().to_ascii_lowercase();
    for repo in known_repos {
        if repo.name.trim().eq_ignore_ascii_case(&wanted_name)
            && let Some(root) = resolve_git_repo_root(Path::new(&repo.path)).await
        {
            return Ok((root, true));
        }
    }

    let fallback = default_teleport_repo_dir(repo_name);
    let exists = resolve_git_repo_root(&fallback).await.is_some();
    Ok((fallback, exists))
}

/// Checks which candidate commit SHA from the sender already exists locally (single `cat-file` call).
async fn find_first_local_commit(repo_root: &Path, candidates: &[String]) -> Option<String> {
    let valid: Vec<String> = candidates
        .iter()
        .take(MAX_NEGOTIATE_CANDIDATES)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| is_valid_git_sha(s))
        .collect();
    if valid.is_empty() {
        return None;
    }

    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root);
    cmd.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "protocol.ext.allow=never",
        "cat-file",
        "--batch-check=%(objectname) %(objecttype)",
    ]);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env_remove("REDSTART_TOKEN");
    cmd.stdin(std::process::Stdio::piped());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::null());
    cmd.kill_on_drop(true);

    let mut child = cmd.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = format!("{}\n", valid.join("\n"));
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    let out = tokio::time::timeout(GIT_COMMAND_TIMEOUT, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split_whitespace();
        let Some(sha) = parts.next() else { continue };
        let Some(kind) = parts.next() else { continue };
        if kind == "commit" && is_valid_git_sha(sha) {
            return Some(sha.to_owned());
        }
    }
    None
}

/// Negotiates destination repository path and common base commit before a sender packs a bundle.
pub async fn negotiate_worktree_receive(
    known_repos: &[ManifestRepoSummary],
    req: &WorktreeNegotiateRequest,
) -> Result<WorktreeNegotiateResponse> {
    let (dest_path, exists) = resolve_dest_repo_path(
        known_repos,
        &req.repo_name,
        req.repo_key.as_deref(),
        req.git_remote_url.as_deref(),
        req.dest_repo_path.as_deref(),
    )
    .await?;

    let common_base_sha = if exists {
        find_first_local_commit(&dest_path, &req.candidate_shas).await
    } else {
        None
    };

    Ok(WorktreeNegotiateResponse {
        dest_repo_path: dest_path.to_string_lossy().into_owned(),
        repo_exists: exists,
        common_base_sha,
        max_bundle_bytes: max_teleport_bundle_bytes(),
    })
}

async fn verify_no_symlink_components(base_parent: &Path, subdirs: &[&str]) -> Result<()> {
    let mut cur = base_parent.to_path_buf();
    for seg in subdirs {
        cur.push(seg);
        if let Ok(meta) = tokio::fs::symlink_metadata(&cur).await
            && meta.file_type().is_symlink()
        {
            bail!(
                "refusing symlink component inside managed worktree path: {}",
                cur.display()
            );
        }
    }
    Ok(())
}

async fn ensure_dest_repo_initialized(dest_repo: &Path, exists: bool) -> Result<PathBuf> {
    if exists || resolve_git_repo_root(dest_repo).await.is_some() {
        let canon = tokio::fs::canonicalize(dest_repo)
            .await
            .context("failed canonicalizing destination repo")?;
        return Ok(normalize_canonical_path(canon));
    }
    tokio::fs::create_dir_all(dest_repo)
        .await
        .context("failed creating teleport cache repo directory")?;
    run_hardened_git(dest_repo, &["init", "-b", "main"], &[], GIT_COMMAND_TIMEOUT)
        .await
        .context("failed initializing teleport cache git repository")?;
    let canon = tokio::fs::canonicalize(dest_repo)
        .await
        .context("failed canonicalizing initialized teleport repo")?;
    Ok(normalize_canonical_path(canon))
}

async fn cleanup_recv_temp_refs(dest_repo: &Path, recv_prefix: &str) {
    for suffix in ["head", "wip"] {
        let r = format!("{recv_prefix}{suffix}");
        let _ = run_hardened_git(
            dest_repo,
            &["update-ref", "-d", &r],
            &[],
            GIT_COMMAND_TIMEOUT,
        )
        .await;
    }
}

/// Unpacks a verified Git bundle (or reuses an already-present commit), creates an isolated
/// linked worktree under the sibling `.redstart-worktrees/<repo>/` container, restores exact
/// WIP changes unstaged, and imports any non-colliding hidden checkpoint refs.
pub async fn receive_worktree_bundle(
    known_repos: &[ManifestRepoSummary],
    meta: &WorktreeReceiveMeta,
    bundle_bytes: &[u8],
) -> Result<WorktreeReceiveResponse> {
    if !is_valid_git_sha(&meta.head_sha) {
        bail!("invalid X-Redstart-Head-Sha header");
    }
    let (dest_raw, exists) = resolve_dest_repo_path(
        known_repos,
        &meta.repo_name,
        meta.repo_key.as_deref(),
        None,
        meta.dest_repo_path.as_deref(),
    )
    .await?;
    let lock = repo_git_lock(&dest_raw);
    let _repo_guard = lock.lock().await;
    let dest_repo = ensure_dest_repo_initialized(&dest_raw, exists).await?;
    let recv_id = sanitize_teleport_slug(&generate_host_id()[..10]);
    let recv_prefix = format!("{TELEPORT_REF_PREFIX}recv-{recv_id}/");
    let res =
        receive_worktree_bundle_locked(&dest_repo, meta, bundle_bytes, &recv_id, &recv_prefix)
            .await;
    cleanup_recv_temp_refs(&dest_repo, &recv_prefix).await;
    res
}

#[allow(clippy::too_many_lines)]
async fn receive_worktree_bundle_locked(
    dest_repo: &Path,
    meta: &WorktreeReceiveMeta,
    bundle_bytes: &[u8],
    recv_id: &str,
    recv_prefix: &str,
) -> Result<WorktreeReceiveResponse> {
    let clean_pack_id = sanitize_teleport_slug(&meta.pack_id);
    let mut wip_sha: Option<String> = None;
    let mut imported_checkpoints = 0usize;

    if !bundle_bytes.is_empty() {
        let bundle_path = std::env::temp_dir().join(format!(
            "redstart-recv-{}-{recv_id}.bundle",
            std::process::id()
        ));
        let _bundle_guard = TempFileGuard(bundle_path.clone());
        let bp_clone = bundle_path.clone();
        let bytes_owned = bundle_bytes.to_vec();
        tokio::task::spawn_blocking(move || write_private_temp_file(&bp_clone, &bytes_owned))
            .await
            .context("bundle write task panicked")??;
        let bundle_str = bundle_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF-8 temp bundle path"))?;

        // Verify bundle integrity before importing any objects.
        run_hardened_git(
            dest_repo,
            &["bundle", "verify", bundle_str],
            &[],
            TELEPORT_BUNDLE_TIMEOUT,
        )
        .await
        .context("git bundle verify failed")?;

        // Inspect bundle heads and strictly allow only expected teleport & checkpoint refs.
        let heads_out = run_hardened_git(
            dest_repo,
            &["bundle", "list-heads", bundle_str],
            &[],
            GIT_COMMAND_TIMEOUT,
        )
        .await
        .context("git bundle list-heads failed")?;

        let pack_head_ref = format!("{TELEPORT_REF_PREFIX}pack-{clean_pack_id}/head");
        let pack_wip_ref = format!("{TELEPORT_REF_PREFIX}pack-{clean_pack_id}/wip");
        let mut refspecs: Vec<String> = Vec::new();
        let mut saw_permitted_ref = false;
        for line in heads_out.lines() {
            let mut parts = line.split_whitespace();
            let Some(sha) = parts.next() else { continue };
            let Some(refname) = parts.next() else {
                continue;
            };
            if !is_valid_git_sha(sha) {
                continue;
            }
            if refname == pack_head_ref {
                saw_permitted_ref = true;
                refspecs.push(format!("+{refname}:{recv_prefix}head"));
            } else if refname == pack_wip_ref && meta.has_wip {
                saw_permitted_ref = true;
                refspecs.push(format!("+{refname}:{recv_prefix}wip"));
            } else if refname.starts_with(CHECKPOINT_REF_PREFIX)
                && validate_git_ref_name(refname).is_ok()
                && imported_checkpoints < 16
            {
                saw_permitted_ref = true;
                // Never overwrite an existing local checkpoint ref with a peer-supplied snapshot.
                let already_exists = run_hardened_git(
                    dest_repo,
                    &["rev-parse", "--verify", "--quiet", refname],
                    &[],
                    GIT_COMMAND_TIMEOUT,
                )
                .await
                .is_ok();
                if !already_exists {
                    refspecs.push(format!("{refname}:{refname}"));
                    imported_checkpoints += 1;
                }
            }
        }
        if !saw_permitted_ref {
            bail!("teleport bundle contained no permitted refs");
        }
        if !refspecs.is_empty() {
            let mut fetch_args = vec![
                "fetch".to_owned(),
                "--no-tags".to_owned(),
                "--no-recurse-submodules".to_owned(),
                bundle_str.to_owned(),
            ];
            fetch_args.extend(refspecs);
            let fetch_refs: Vec<&str> = fetch_args.iter().map(String::as_str).collect();
            run_hardened_git(dest_repo, &fetch_refs, &[], TELEPORT_BUNDLE_TIMEOUT)
                .await
                .context("git fetch from teleport bundle failed")?;
        }
        if meta.has_wip {
            let w = run_hardened_git(
                dest_repo,
                &["rev-parse", "--verify", &format!("{recv_prefix}wip")],
                &[],
                GIT_COMMAND_TIMEOUT,
            )
            .await
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| is_valid_git_sha(s));
            wip_sha = w;
        }
    }
    // Confirm the target HEAD commit exists locally (either pre-existing or fetched).
    let verified_head = run_hardened_git(
        dest_repo,
        &[
            "rev-parse",
            "--verify",
            &format!("{}^{{commit}}", meta.head_sha),
        ],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .context("target HEAD commit missing after bundle import")?
    .trim()
    .to_owned();

    // Allocate unique teleport branch & worktree under `<parent>/.redstart-worktrees/<repo>/`.
    let slug = sanitize_teleport_slug(&meta.branch_hint);
    let branch = format!("teleport/{slug}-{recv_id}");
    let dir_name = format!("teleport-{slug}-{recv_id}");
    let wt_root = managed_worktree_root_for(dest_repo)
        .ok_or_else(|| anyhow::anyhow!("cannot derive managed worktree container for dest repo"))?;
    let repo_slug = dest_repo
        .file_name()
        .and_then(|n| n.to_str())
        .map_or_else(|| "repo".to_owned(), derive_worktree_dir_slug);
    let parent_dir = dest_repo
        .parent()
        .ok_or_else(|| anyhow::anyhow!("destination repo has no parent directory"))?;
    verify_no_symlink_components(parent_dir, &[WORKTREE_CONTAINER_DIR, &repo_slug, &dir_name])
        .await?;
    tokio::fs::create_dir_all(&wt_root)
        .await
        .context("failed creating managed .redstart-worktrees directory")?;
    let wt_path = wt_root.join(&dir_name);
    let wt_str = wt_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("non-UTF-8 worktree path"))?;

    run_hardened_git(
        dest_repo,
        &["worktree", "add", "-b", &branch, wt_str, &verified_head],
        &[],
        TELEPORT_BUNDLE_TIMEOUT,
    )
    .await
    .context("git worktree add failed for teleported commit")?;

    let mut wip_applied = false;
    if let Some(wsha) = &wip_sha {
        let restore_res: Result<()> = async {
            run_hardened_git(
                &wt_path,
                &["read-tree", "--reset", "-u", wsha],
                &[],
                TELEPORT_BUNDLE_TIMEOUT,
            )
            .await
            .context("failed restoring WIP working tree snapshot")?;
            run_hardened_git(&wt_path, &["read-tree", "HEAD"], &[], GIT_COMMAND_TIMEOUT)
                .await
                .context("failed resetting index to HEAD after WIP restore")?;
            Ok(())
        }
        .await;
        if let Err(err) = restore_res {
            let _ = cleanup_teleported_worktree(&wt_path, true).await;
            return Err(err);
        }
        wip_applied = true;
    }

    let files_changed_summary = if wip_applied {
        compute_hardened_diff_summary(&wt_path).await
    } else {
        None
    };

    let canon_wt = tokio::fs::canonicalize(&wt_path)
        .await
        .map(normalize_canonical_path)
        .unwrap_or(wt_path);
    Ok(WorktreeReceiveResponse {
        dest_repo_path: dest_repo.to_string_lossy().into_owned(),
        worktree_path: canon_wt.to_string_lossy().into_owned(),
        branch,
        head_sha: verified_head,
        wip_applied,
        imported_checkpoints,
        files_changed_summary,
    })
}

/// Removes an isolated linked worktree created by teleport or matrix verification.
pub async fn cleanup_teleported_worktree(
    worktree_path: &Path,
    delete_branch: bool,
) -> Result<(), WorktreeError> {
    crate::git_worktree_cleanup::cleanup_worktree(worktree_path, delete_branch, true)
        .await
        .map(|_| ())
}
