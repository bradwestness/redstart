use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

/// Relative subdirectories under `$HOME` where coding agents store user-facing artifacts/plans.
const AGENT_ARTIFACT_REL_ROOTS: &[&str] = &[
    ".gemini/antigravity-cli/brain",
    ".gemini/antigravity/brain",
    ".claude/plans",
    ".gemini/tmp",
    ".codex/plans",
];

#[derive(Debug, PartialEq, Eq)]
enum WindowsRoot {
    Drive(u8),
    Unc(String, String),
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn default_agent_artifact_roots() -> Vec<PathBuf> {
    let Some(home) = user_home_dir() else {
        return Vec::new();
    };
    AGENT_ARTIFACT_REL_ROOTS
        .iter()
        .map(|rel| home.join(rel))
        .collect()
}

/// Strips Windows extended-length verbatim prefixes (`\\?\C:\...` -> `C:\...`,
/// `\\?\UNC\server\share\...` -> `\\server\share\...`) while leaving device-namespace
/// paths (`\\.\...`) and non-verbatim paths untouched.
#[must_use]
pub(crate) fn strip_windows_verbatim_prefix(raw: &str) -> Cow<'_, str> {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 4 && bytes[..4].eq_ignore_ascii_case(br"unc\") {
            return Cow::Owned(format!(r"\\{}", &rest[4..]));
        }
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
        {
            return Cow::Borrowed(rest);
        }
    }
    Cow::Borrowed(raw)
}

/// Normalizes a leading slash on Windows `file:///C:/...` URI paths (`/C:/...` -> `C:/...`).
#[must_use]
pub(crate) fn normalize_windows_file_uri_path(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && matches!(bytes[3], b'/' | b'\\')
    {
        &raw[1..]
    } else {
        raw
    }
}

fn tokenize_windows_abs_path(raw: &str) -> Option<(WindowsRoot, Vec<&str>)> {
    let (is_unc, s) = if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 4 && bytes[..4].eq_ignore_ascii_case(br"unc\") {
            (true, &rest[4..])
        } else {
            (false, rest)
        }
    } else if let Some(unc) = raw.strip_prefix(r"\\").or_else(|| raw.strip_prefix("//")) {
        (true, unc)
    } else {
        (false, raw)
    };

    let (root, rest) = if is_unc {
        let mut parts = s.split(['\\', '/']);
        let server = parts.next().filter(|p| !p.is_empty())?;
        let share = parts.next().filter(|p| !p.is_empty())?;
        if server == "." || server == "?" {
            return None;
        }
        let remainder = s.get(server.len() + 1 + share.len()..).unwrap_or("");
        (
            WindowsRoot::Unc(server.to_lowercase(), share.to_lowercase()),
            remainder,
        )
    } else {
        let bytes = s.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'\\' | b'/')
        {
            return None;
        }
        (WindowsRoot::Drive(bytes[0].to_ascii_lowercase()), &s[3..])
    };

    let mut segs = Vec::new();
    for seg in rest.split(['\\', '/']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return None;
        }
        segs.push(seg);
    }
    Some((root, segs))
}

#[must_use]
pub(crate) fn windows_strip_prefix_str(path: &str, base: &str) -> Option<PathBuf> {
    let (path_root, path_segs) = tokenize_windows_abs_path(path)?;
    let (base_root, base_segs) = tokenize_windows_abs_path(base)?;
    if path_root != base_root || path_segs.len() < base_segs.len() {
        return None;
    }
    if path_segs
        .iter()
        .zip(base_segs.iter())
        .any(|(p, b)| p.to_lowercase() != b.to_lowercase())
    {
        return None;
    }
    Some(path_segs[base_segs.len()..].iter().collect())
}

/// Strips `base` from `path`, normalizing Windows verbatim prefixes (`\\?\`) and comparing
/// Windows path segments case-insensitively on Windows hosts.
#[must_use]
pub(crate) fn path_strip_prefix_compat(path: &Path, base: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        return match (path.to_str(), base.to_str()) {
            (Some(p), Some(b)) => windows_strip_prefix_str(p, b),
            _ => path.strip_prefix(base).ok().map(Path::to_path_buf),
        };
    }
    path.strip_prefix(base).ok().map(Path::to_path_buf)
}

fn path_starts_with_compat(path: &Path, base: &Path) -> bool {
    path_strip_prefix_compat(path, base).is_some()
}

fn strip_var_home_alias(p: &Path) -> Option<&Path> {
    p.strip_prefix("/var/home")
        .or_else(|_| p.strip_prefix("/home"))
        .ok()
}

fn lexically_may_be_under_root(req: &Path, raw_root: &Path, canonical_root: &Path) -> bool {
    if req.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    if path_starts_with_compat(req, canonical_root) || path_starts_with_compat(req, raw_root) {
        return true;
    }
    if let Some(req_tail) = strip_var_home_alias(req) {
        if strip_var_home_alias(canonical_root).is_some_and(|c| req_tail.starts_with(c)) {
            return true;
        }
        if strip_var_home_alias(raw_root).is_some_and(|c| req_tail.starts_with(c)) {
            return true;
        }
    }
    false
}

pub(crate) fn is_blocked_artifact_subpath(rel_under_artifact_root: &Path) -> bool {
    rel_under_artifact_root.components().any(|c| {
        matches!(
            c,
            Component::Normal(name)
                if name
                    .to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(".system_generated"))
        )
    })
}

async fn canonicalize_artifact_roots(roots: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::with_capacity(roots.len());
    for raw in roots {
        if let Ok(canonical) = tokio::fs::canonicalize(raw).await {
            out.push((raw.clone(), canonical));
        }
    }
    out
}

/// Resolves a requested path (relative to `cwd`, an absolute path contained inside `cwd`, or an
/// absolute path contained inside an allowlisted agent artifact directory) after canonicalization,
/// rejecting NUL bytes, `..` traversal, internal `.system_generated` logs, and symlink escapes
/// without leaking host file existence outside permitted roots.
///
/// # Errors
/// Returns a sanitized error message if `cwd` or `raw_path` is invalid, missing, or escapes permitted roots.
pub async fn resolve_contained_download_path(
    cwd: &Path,
    raw_path: &str,
) -> Result<PathBuf, String> {
    let artifact_roots = default_agent_artifact_roots();
    resolve_contained_download_path_with_roots(cwd, raw_path, &artifact_roots).await
}

pub(crate) async fn resolve_contained_download_path_with_roots(
    cwd: &Path,
    raw_path: &str,
    artifact_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("invalid file path".to_owned());
    }
    let canonical_cwd = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|_| "invalid workspace directory".to_owned())?;

    let normalized = if cfg!(windows) {
        normalize_windows_file_uri_path(trimmed)
    } else {
        trimmed
    };
    let req = Path::new(normalized);
    let (candidate, resolved_artifact_roots) = if req.is_absolute() {
        let in_workspace = lexically_may_be_under_root(req, cwd, &canonical_cwd);
        let resolved_roots = if in_workspace {
            Vec::new()
        } else {
            canonicalize_artifact_roots(artifact_roots).await
        };
        let in_artifact_root = resolved_roots
            .iter()
            .any(|(raw_r, canon_r)| lexically_may_be_under_root(req, raw_r, canon_r));
        if !in_workspace && !in_artifact_root {
            return Err("file not available in workspace".to_owned());
        }
        (req.to_path_buf(), resolved_roots)
    } else {
        for comp in req.components() {
            if matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ) {
                return Err("file not available in workspace".to_owned());
            }
        }
        (canonical_cwd.join(req), Vec::new())
    };

    let canonical_target = tokio::fs::canonicalize(&candidate)
        .await
        .map_err(|_| "file not available in workspace".to_owned())?;
    if path_starts_with_compat(&canonical_target, &canonical_cwd) {
        return Ok(canonical_target);
    }
    for (_, canon_root) in &resolved_artifact_roots {
        if let Some(rel) = path_strip_prefix_compat(&canonical_target, canon_root)
            && !is_blocked_artifact_subpath(&rel)
        {
            return Ok(canonical_target);
        }
    }
    Err("file not available in workspace".to_owned())
}
