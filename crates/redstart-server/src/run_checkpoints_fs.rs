//! Symlink-safe, repository-contained filesystem cleanup helpers used during hidden Git
//! checkpoint rewinds.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};

enum ContainedPath {
    Safe {
        full: PathBuf,
        parents: Vec<PathBuf>,
    },
    MissingOrNonDirAncestor,
    SymlinkAncestor(PathBuf),
    Invalid,
}

/// Validates `rel` as a strictly relative path of normal components and walks every intermediate
/// directory component from `repo_root` via `symlink_metadata`, ensuring no ancestor is a symlink.
fn resolve_contained_path(repo_root: &Path, rel: &str) -> ContainedPath {
    if rel.is_empty() || rel.contains('\0') {
        return ContainedPath::Invalid;
    }
    let mut segments: Vec<&OsStr> = Vec::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => segments.push(seg),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => return ContainedPath::Invalid,
        }
    }
    let Some((leaf, ancestors)) = segments.split_last() else {
        return ContainedPath::Invalid;
    };

    let mut cur = repo_root.to_path_buf();
    let mut parents = Vec::with_capacity(ancestors.len());
    for seg in ancestors {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return ContainedPath::SymlinkAncestor(cur);
            }
            Ok(meta) if meta.is_dir() => {
                parents.push(cur.clone());
            }
            Ok(_) | Err(_) => return ContainedPath::MissingOrNonDirAncestor,
        }
    }
    cur.push(leaf);
    ContainedPath::Safe { full: cur, parents }
}

/// Removes a regular file or leaf symlink strictly inside `repo_root`, refusing to traverse any
/// intermediate symlink component, then prunes any newly emptied real ancestor directories.
pub(super) fn remove_contained_file(repo_root: &Path, rel: &str) {
    let ContainedPath::Safe { full, parents } = resolve_contained_path(repo_root, rel) else {
        return;
    };
    if let Ok(meta) = std::fs::symlink_metadata(&full)
        && (meta.is_file() || meta.file_type().is_symlink())
        && std::fs::remove_file(&full).is_ok()
    {
        prune_verified_empty_parents(&parents);
    }
}

fn prune_verified_empty_parents(parents: &[PathBuf]) {
    for dir in parents.iter().rev() {
        let is_real_dir =
            std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        if !is_real_dir || std::fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

/// Verifies that no intermediate ancestor of a checkpoint tree path is a symlink and removes any
/// real empty directory tree blocking restoration of that file path.
pub(super) fn prepare_tree_restore_path(repo_root: &Path, rel: &str) -> Result<()> {
    match resolve_contained_path(repo_root, rel) {
        ContainedPath::SymlinkAncestor(path) => {
            bail!(
                "refusing to rewind through symlink ancestor `{}`",
                path.display()
            );
        }
        ContainedPath::Invalid => {
            bail!("refusing to rewind unsafe checkpoint path `{rel}`");
        }
        ContainedPath::MissingOrNonDirAncestor => Ok(()),
        ContainedPath::Safe { full, .. } => {
            if let Ok(meta) = std::fs::symlink_metadata(&full)
                && meta.is_dir()
                && !meta.file_type().is_symlink()
            {
                remove_empty_dir_tree(&full, 16);
            }
            Ok(())
        }
    }
}

fn remove_empty_dir_tree(dir: &Path, max_depth: usize) {
    if max_depth == 0 {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = std::fs::symlink_metadata(&path)
                && meta.is_dir()
                && !meta.file_type().is_symlink()
            {
                remove_empty_dir_tree(&path, max_depth - 1);
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}
