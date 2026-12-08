//! Data models, porcelain parsing, and branch/directory sanitization for Git worktree sessions.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use chrono::Utc;
use serde::{Deserialize, Serialize};

const MAX_BRANCH_LEN: usize = 96;
const MAX_DIR_SLUG_LEN: usize = 64;
pub(crate) const WORKTREE_CONTAINER_DIR: &str = ".redstart-worktrees";

static AUTO_BRANCH_SEQ: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct WorktreeInfo {
    pub path: String,
    pub main_repo_path: String,
    pub branch: Option<String>,
    pub head_sha: String,
    pub is_main: bool,
    pub is_managed: bool,
    pub is_dirty: bool,
    pub is_merged: bool,
    pub base_ref: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub locked: bool,
    pub prunable: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WorktreeListResponse {
    pub is_repo: bool,
    pub main_repo_path: Option<String>,
    pub default_base_ref: Option<String>,
    pub worktrees: Vec<WorktreeInfo>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CreateWorktreeResponse {
    pub worktree: WorktreeInfo,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CleanupWorktreeResponse {
    pub removed_path: String,
    pub main_repo_path: String,
    pub deleted_branch: Option<String>,
    pub pruned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_delete_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeError {
    BadRequest(String),
    NotRepo(String),
    NotFound(String),
    Conflict(String),
    Internal(String),
}

impl std::fmt::Display for WorktreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(msg)
            | Self::NotRepo(msg)
            | Self::NotFound(msg)
            | Self::Conflict(msg)
            | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PorcelainWorktree {
    pub path: String,
    pub head: String,
    pub branch: Option<String>,
    pub locked: bool,
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain` stdout into structured records.
#[must_use]
pub(crate) fn parse_worktree_porcelain(raw: &str) -> Vec<PorcelainWorktree> {
    let mut out = Vec::new();
    let mut cur: Option<PorcelainWorktree> = None;

    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(entry) = cur.take() {
                out.push(entry);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(entry) = cur.take() {
                out.push(entry);
            }
            cur = Some(PorcelainWorktree {
                path: path.to_owned(),
                ..PorcelainWorktree::default()
            });
            continue;
        }
        let Some(entry) = cur.as_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            head.trim().clone_into(&mut entry.head);
        } else if let Some(branch) = line.strip_prefix("branch ") {
            let trimmed = branch.trim();
            entry.branch = Some(
                trimmed
                    .strip_prefix("refs/heads/")
                    .unwrap_or(trimmed)
                    .to_owned(),
            );
        } else if line == "locked" || line.starts_with("locked ") {
            entry.locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            entry.prunable = true;
        }
    }
    if let Some(entry) = cur {
        out.push(entry);
    }
    out
}

/// Sanitizes an optional branch name into a safe Git branch ref or generates a unique default.
///
/// # Errors
/// Returns [`WorktreeError::BadRequest`] when a caller-supplied branch name is invalid or unsafe.
pub fn sanitize_worktree_branch(raw: Option<&str>) -> Result<(String, bool), WorktreeError> {
    let trimmed = raw.unwrap_or_default().trim();
    if trimmed.is_empty() {
        let seq = AUTO_BRANCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let suffix = (std::process::id() ^ seq) & 0xFFFF;
        return Ok((format!("worktree/wt-{stamp}-{suffix:04x}"), true));
    }
    if trimmed.len() > MAX_BRANCH_LEN
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains("@{")
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
    {
        return Err(WorktreeError::BadRequest(
            "Invalid branch name: contains forbidden characters or sequence.".to_owned(),
        ));
    }

    let mut segments = Vec::new();
    for raw_seg in trimmed.split('/') {
        let mut clean = String::new();
        let mut prev_dash = false;
        for ch in raw_seg.trim().chars() {
            let lowered = ch.to_ascii_lowercase();
            if lowered.is_ascii_alphanumeric() || lowered == '.' || lowered == '_' {
                clean.push(lowered);
                prev_dash = false;
            } else if !prev_dash && !clean.is_empty() {
                clean.push('-');
                prev_dash = true;
            }
        }
        let seg = clean.trim_matches(['-', '.']).to_owned();
        let is_lock = Path::new(&seg)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"));
        if seg.is_empty() || seg == "." || seg == ".." || is_lock {
            return Err(WorktreeError::BadRequest(
                "Invalid branch name segment.".to_owned(),
            ));
        }
        segments.push(seg);
    }
    if segments.is_empty() || segments.len() > 4 {
        return Err(WorktreeError::BadRequest(
            "Branch name must have between 1 and 4 path segments.".to_owned(),
        ));
    }
    let branch = segments.join("/");
    if branch.len() > MAX_BRANCH_LEN || branch == "HEAD" || branch == "@" {
        return Err(WorktreeError::BadRequest("Invalid branch name.".to_owned()));
    }
    Ok((branch, false))
}

/// Converts a branch name like `feat/oauth-refresh` into a safe directory slug.
#[must_use]
pub fn derive_worktree_dir_slug(branch: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in branch.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            slug.push(c);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= MAX_DIR_SLUG_LEN {
            break;
        }
    }
    let trimmed = slug.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "worktree".to_owned()
    } else {
        trimmed
    }
}

pub(crate) fn managed_worktree_root_for(main_repo: &Path) -> Option<PathBuf> {
    let parent = main_repo.parent()?;
    let repo_name = main_repo.file_name()?.to_str()?;
    let safe_repo = derive_worktree_dir_slug(repo_name);
    Some(parent.join(WORKTREE_CONTAINER_DIR).join(safe_repo))
}

pub(crate) fn is_path_managed(worktree_path: &Path, main_repo: &Path) -> bool {
    let Some(root) = managed_worktree_root_for(main_repo) else {
        return false;
    };
    let canon_root = resolve_path_best_effort(&root);
    let canon_wt = resolve_path_best_effort(worktree_path);
    canon_wt.starts_with(&canon_root) && canon_wt != canon_root
}

/// Resolves a path by canonicalizing its deepest existing ancestor and re-attaching remaining
/// non-existent path components. Handles prunable worktrees whose directory was deleted externally
/// while still normalizing symlinked parent prefixes (e.g. `/var` -> `/private/var`).
#[must_use]
pub(crate) fn resolve_path_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while !cur.exists() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    let mut base = std::fs::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    base
}

/// Infers candidate main-repository directories for a missing/prunable worktree path, such as
/// `<parent>/.redstart-worktrees/<repo-slug>/<wt-slug>` -> `<parent>/<repo-slug>` (or sibling
/// directories under `<parent>` whose slug matches `<repo-slug>`).
#[must_use]
pub(crate) fn infer_candidate_repos_for_missing_worktree(worktree_path: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut cur = worktree_path.parent();
    while let Some(dir) = cur {
        if let Some(parent) = dir.parent()
            && parent.file_name().and_then(|s| s.to_str()) == Some(WORKTREE_CONTAINER_DIR)
            && let Some(grandparent) = parent.parent()
            && let Some(repo_slug) = dir.file_name().and_then(|s| s.to_str())
        {
            let direct = grandparent.join(repo_slug);
            if direct.is_dir() {
                candidates.push(direct);
            }
            if let Ok(read_dir) = std::fs::read_dir(grandparent) {
                for entry in read_dir.flatten() {
                    let p = entry.path();
                    if p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| derive_worktree_dir_slug(n) == repo_slug)
                        && !candidates.contains(&p)
                    {
                        candidates.push(p);
                    }
                }
            }
            break;
        }
        cur = dir.parent();
    }
    for anc in worktree_path.ancestors().skip(1) {
        if anc.join(".git").exists() && !candidates.contains(&anc.to_path_buf()) {
            candidates.push(anc.to_path_buf());
            break;
        }
    }
    candidates
}
