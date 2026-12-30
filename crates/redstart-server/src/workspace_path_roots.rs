//! Safe workspace read-root expansion, linked Git worktree discovery, and sensitive-path blocking
//! for Redstart file preview, raw media, download, and phone-handoff endpoints.

use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use crate::workspace_paths::path_strip_prefix_compat;

/// Top-level subdirectories under `$HOME` that are never safe sibling containers at any depth.
const ALWAYS_BLOCKED_HOME_TOP_DIRS: &[&str] = &[
    "library",
    "appdata",
    "application data",
    "ntuser",
    "local settings",
];

/// Top-level personal folders under `$HOME` that must not be expanded as a depth-1 sibling root
/// (a nested project directory like `~/Documents/Projects/my-repo` at depth >= 2 is still allowed).
const SHALLOW_PERSONAL_HOME_DIRS: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "pictures",
    "movies",
    "music",
    "videos",
    "public",
    "saved games",
    "onedrive",
    "dropbox",
    "icloud drive",
];

/// Hidden sibling directory names under a safe sibling container that are allowed because they are
/// standard Git worktree containers.
const ALLOWED_HIDDEN_SIBLING_DIRS: &[&str] =
    &[".worktrees", ".redstart-worktrees", ".git-worktrees"];

/// Individual path components (case-insensitive) that are always blocked outside the session `cwd`.
const BLOCKED_SENSITIVE_COMPONENTS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".gpg",
    ".kube",
    ".docker",
    ".azure",
    ".gcloud",
    ".git-credentials",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".vault-token",
    ".system_generated",
];

/// Multi-segment `$HOME`-relative paths (case-insensitive) always blocked outside `cwd`.
const BLOCKED_HOME_REL_PREFIXES: &[&[&str]] = &[
    &[".config", "gh"],
    &[".config", "gcloud"],
    &[".config", "redstart"],
    &[".config", "op"],
    &[".config", "1password"],
    &[".local", "share", "redstart"],
    &[".local", "share", "keyrings"],
    &[".local", "share", "kwalletd"],
    &[".cargo", "credentials"],
    &[".cargo", "credentials.toml"],
    &["library", "keychains"],
    &["library", "application support", "redstart"],
    &["appdata", "roaming", "redstart"],
    &["appdata", "local", "redstart"],
];

const MAX_CONFIGURED_READ_ROOTS: usize = 64;

fn configured_roots_store() -> &'static RwLock<Vec<PathBuf>> {
    static STORE: OnceLock<RwLock<Vec<PathBuf>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(Vec::new()))
}

/// Replaces the process-wide extra read roots configured via `--allow-read-root` /
/// `REDSTART_ALLOW_READ_ROOTS`.
pub fn set_configured_read_roots(roots: Vec<PathBuf>) {
    let mut cleaned = Vec::new();
    for root in roots {
        if cleaned.len() >= MAX_CONFIGURED_READ_ROOTS {
            break;
        }
        if !root.as_os_str().is_empty() && !cleaned.contains(&root) {
            cleaned.push(root);
        }
    }
    if let Ok(mut guard) = configured_roots_store().write() {
        *guard = cleaned;
    }
}

/// Returns a snapshot of configured extra read roots.
#[must_use]
pub(crate) fn configured_read_roots() -> Vec<PathBuf> {
    configured_roots_store()
        .read()
        .map_or_default(|g| g.clone())
}

/// Parses an OS-path-list (`:` on Unix, `;` on Windows) of read roots, expanding leading `~/`.
#[must_use]
pub(crate) fn parse_read_roots_env(raw: &str, home: Option<&Path>) -> Vec<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entry in std::env::split_paths(trimmed) {
        let Some(s) = entry.to_str().map(str::trim) else {
            continue;
        };
        if s.is_empty() {
            continue;
        }
        let expanded = expand_tilde(s, home).unwrap_or_else(|| PathBuf::from(s));
        if !out.contains(&expanded) {
            out.push(expanded);
        }
        if out.len() >= MAX_CONFIGURED_READ_ROOTS {
            break;
        }
    }
    out
}

/// Expands a leading `~` or `~/` (or `~\` on Windows) against `home`.
/// Does not expand `~otheruser/` syntax.
#[must_use]
pub(crate) fn expand_tilde(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    let home = home?;
    if raw == "~" {
        return Some(home.to_path_buf());
    }
    let rest = raw
        .strip_prefix("~/")
        .or_else(|| cfg!(windows).then(|| raw.strip_prefix(r"~\")).flatten())?;
    Some(home.join(rest))
}

/// Lexically normalizes `base.join(rel)` by resolving `.` and `..` without touching disk.
/// Returns `None` if `rel` contains a root/prefix component or escapes above the filesystem root.
#[must_use]
pub(crate) fn normalize_lexical_join(base: &Path, rel: &Path) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    let mut base_normal_depth = base
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                out.push(seg);
                base_normal_depth += 1;
            }
            Component::ParentDir => {
                if base_normal_depth == 0 || !out.pop() {
                    return None;
                }
                base_normal_depth -= 1;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// Returns `cwd`'s parent directory as an implicit sibling workspace container ONLY when it is a
/// non-hidden project container strictly nested under `$HOME` (never `/`, `/tmp`, `$HOME` itself,
/// `~/.config`, `~/Library`, `~/AppData`, or depth-1 personal folders like `~/Documents`).
#[must_use]
pub(crate) fn safe_sibling_container_root(
    canonical_cwd: &Path,
    canonical_home: Option<&Path>,
) -> Option<PathBuf> {
    let home = canonical_home?;
    let parent = canonical_cwd.parent()?;
    let rel = path_strip_prefix_compat(parent, home)?;
    let mut segs: Vec<&str> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str()?;
                if s.is_empty() || s.starts_with('.') {
                    return None;
                }
                segs.push(s);
            }
            _ => return None,
        }
    }
    if segs.is_empty() {
        return None;
    }
    let first_lower = segs[0].to_ascii_lowercase();
    if ALWAYS_BLOCKED_HOME_TOP_DIRS.contains(&first_lower.as_str()) {
        return None;
    }
    if segs.len() == 1 && SHALLOW_PERSONAL_HOME_DIRS.contains(&first_lower.as_str()) {
        return None;
    }
    Some(parent.to_path_buf())
}

/// Validates that a relative path under a sibling container does not enter a hidden directory
/// unless it is a recognized Git worktree container (`.worktrees`, `.redstart-worktrees`, etc.).
#[must_use]
pub(crate) fn is_allowed_sibling_subpath(rel_under_sibling: &Path) -> bool {
    let Some(Component::Normal(first)) = rel_under_sibling.components().next() else {
        return false;
    };
    let Some(first_str) = first.to_str() else {
        return false;
    };
    if first_str.starts_with('.') {
        let lower = first_str.to_ascii_lowercase();
        return ALLOWED_HIDDEN_SIBLING_DIRS.contains(&lower.as_str());
    }
    true
}

/// Returns `true` if `canonical_target` points inside a known credential store, Redstart's own
/// private state/config directory, or agent `.system_generated` internal logs.
#[must_use]
pub(crate) fn is_blocked_sensitive_path(
    canonical_target: &Path,
    canonical_home: Option<&Path>,
) -> bool {
    for comp in canonical_target.components() {
        if let Component::Normal(os) = comp
            && let Some(name) = os.to_str()
            && BLOCKED_SENSITIVE_COMPONENTS
                .iter()
                .any(|blocked| name.eq_ignore_ascii_case(blocked))
        {
            return true;
        }
    }
    if let Some(home) = canonical_home
        && let Some(rel) = path_strip_prefix_compat(canonical_target, home)
    {
        let rel_segs: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => s.to_str().map(str::to_ascii_lowercase),
                _ => None,
            })
            .collect();
        for prefix in BLOCKED_HOME_REL_PREFIXES {
            if rel_segs.len() >= prefix.len()
                && prefix
                    .iter()
                    .enumerate()
                    .all(|(idx, seg)| rel_segs[idx] == *seg)
            {
                return true;
            }
        }
    }
    false
}

/// Returns `true` if a known session CWD is safe to include as an automatic cross-session read
/// root (rejects filesystem roots, `$HOME` itself, and blocked sensitive paths).
#[must_use]
pub(crate) fn is_safe_known_session_root(path: &Path, home: Option<&Path>) -> bool {
    if path.as_os_str().is_empty() || path.parent().is_none() {
        return false;
    }
    if let Some(h) = home {
        let same_as_home = path == h
            || std::fs::canonicalize(path)
                .ok()
                .zip(std::fs::canonicalize(h).ok())
                .is_some_and(|(a, b)| a == b);
        if same_as_home {
            return false;
        }
    }
    !is_blocked_sensitive_path(path, home)
}

/// Collects known workspace CWDs from running agents and configured agent specs.
#[must_use]
pub(crate) fn collect_known_workspace_roots(
    registry: &crate::registry::AgentRegistry,
) -> Vec<PathBuf> {
    let home = crate::workspace_paths::user_home_dir();
    let mut roots = Vec::new();
    let mut push_root = |p: PathBuf| {
        if roots.len() < MAX_CONFIGURED_READ_ROOTS
            && is_safe_known_session_root(&p, home.as_deref())
            && !roots.contains(&p)
        {
            roots.push(p);
        }
    };
    for (_, _, handle) in registry.running_handles_with_labels() {
        for c in handle.all_session_cwds(32) {
            push_root(PathBuf::from(c));
        }
    }
    for spec in registry.list_specs() {
        if let Some(c) = spec.cwd {
            push_root(c);
        }
    }
    roots
}

/// Discovers linked Git worktrees (and main checkout) sharing `canonical_cwd`'s Git common dir.
pub(crate) async fn resolve_git_worktree_roots(canonical_cwd: &Path) -> Vec<PathBuf> {
    let Ok(entries) = crate::git_worktree::git_worktree_porcelain_list(canonical_cwd).await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        if entry.prunable {
            continue;
        }
        let path = PathBuf::from(&entry.path);
        if path != canonical_cwd && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

#[cfg(test)]
#[path = "workspace_path_roots_tests.rs"]
mod tests;
