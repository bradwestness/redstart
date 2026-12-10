//! Shared wire types, validation helpers, and hardened Git utilities for Worktree Teleport.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::fleet_sessions_types::normalize_repo_grouping_key;
use crate::workspace_cmd::{GIT_COMMAND_TIMEOUT, run_command_output_bounded};
use crate::workspace_paths::strip_windows_verbatim_prefix;
/// Default maximum Git bundle size accepted for peer-to-peer worktree teleport (64 MiB).
pub const DEFAULT_MAX_TELEPORT_BUNDLE_BYTES: usize = 64 * 1024 * 1024;
const MIN_TELEPORT_BUNDLE_BYTES: usize = 1024 * 1024;
const MAX_CONFIGURABLE_TELEPORT_BUNDLE_BYTES: usize = 256 * 1024 * 1024;

/// Maximum time allowed for packing, transferring, or unpacking a teleport bundle.
pub const TELEPORT_BUNDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum base commit candidates exchanged during `POST /api/fleet/worktree/negotiate`.
pub const MAX_NEGOTIATE_CANDIDATES: usize = 24;
/// Maximum hidden checkpoint refs carried alongside a teleported worktree.
pub const MAX_TELEPORT_CHECKPOINTS: usize = 16;
/// Temporary ref namespace used while packing/unpacking teleport bundles.
pub const TELEPORT_REF_PREFIX: &str = "refs/redstart/teleport/";
/// Maximum lifetime for ephemeral cross-host handoff drafts (15 minutes).
pub const HANDOFF_DRAFT_TTL_SECS: i64 = 15 * 60;
/// Maximum number of ephemeral handoff drafts retained in memory.
pub const MAX_HANDOFF_DRAFTS: usize = 64;
/// Maximum bytes accepted for a single handoff draft body.
pub const MAX_HANDOFF_DRAFT_BYTES: usize = 32 * 1024;

/// Resolves the active maximum teleport bundle size (overridable via `REDSTART_MAX_TELEPORT_BYTES`).
#[must_use]
pub fn max_teleport_bundle_bytes() -> usize {
    std::env::var("REDSTART_MAX_TELEPORT_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(DEFAULT_MAX_TELEPORT_BUNDLE_BYTES, |v| {
            v.clamp(
                MIN_TELEPORT_BUNDLE_BYTES,
                MAX_CONFIGURABLE_TELEPORT_BUNDLE_BYTES,
            )
        })
}

/// Validates a full Git object ID (40-char SHA-1 or 64-char SHA-256 hex).
#[must_use]
pub fn is_valid_git_sha(raw: &str) -> bool {
    let trimmed = raw.trim();
    (trimmed.len() == 40 || trimmed.len() == 64) && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Sanitizes an arbitrary repo or branch name into a filesystem- and ref-safe ASCII slug.
#[must_use]
pub fn sanitize_teleport_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(48));
    let mut prev_dash = false;
    for ch in raw.chars() {
        if out.len() >= 48 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "worktree".to_owned()
    } else {
        out
    }
}

/// Normalizes a repo identity key from optional remote URL and repo directory name.
#[must_use]
pub fn teleport_repo_key(git_remote_url: Option<&str>, repo_name: &str) -> String {
    normalize_repo_grouping_key(git_remote_url, repo_name)
}

/// RAII cleanup guard for temporary scratch files created during bundle pack/unpack.
pub struct TempFileGuard(pub PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Request sent to `POST /api/fleet/worktree/negotiate` on a sibling host before packing a bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeNegotiateRequest {
    pub repo_name: String,
    #[serde(default)]
    pub repo_key: Option<String>,
    #[serde(default)]
    pub git_remote_url: Option<String>,
    #[serde(default)]
    pub dest_repo_path: Option<String>,
    #[serde(default)]
    pub candidate_shas: Vec<String>,
}

/// Response returned by `POST /api/fleet/worktree/negotiate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeNegotiateResponse {
    pub dest_repo_path: String,
    pub repo_exists: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_base_sha: Option<String>,
    pub max_bundle_bytes: usize,
}

/// Parsed metadata carried in HTTP headers for `POST /api/fleet/worktree/receive`.
#[derive(Debug, Clone)]
pub struct WorktreeReceiveMeta {
    pub repo_name: String,
    pub repo_key: Option<String>,
    pub dest_repo_path: Option<String>,
    pub branch_hint: String,
    pub head_sha: String,
    pub pack_id: String,
    pub has_wip: bool,
    pub expected_sha256: Option<String>,
}

/// Response returned by `POST /api/fleet/worktree/receive` after creating the isolated worktree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeReceiveResponse {
    pub dest_repo_path: String,
    pub worktree_path: String,
    pub branch: String,
    pub head_sha: String,
    pub wip_applied: bool,
    pub imported_checkpoints: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_changed_summary: Option<String>,
}

/// Request sent to `POST /api/fleet/worktree/cleanup` to remove an ephemeral teleported worktree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeCleanupPeerRequest {
    pub worktree_path: String,
    #[serde(default = "default_true")]
    pub delete_branch: bool,
}

const fn default_true() -> bool {
    true
}

/// Request posted to `POST /api/fleet/teleport` to teleport a worktree and optionally hand off a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetTeleportRequest {
    pub target_host_id: String,
    pub cwd: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub source_agent_id: Option<String>,
    #[serde(default)]
    pub target_agent_id: Option<String>,
    #[serde(default)]
    pub dest_repo_path: Option<String>,
    #[serde(default = "default_true")]
    pub include_wip: bool,
    #[serde(default = "default_true")]
    pub include_checkpoints: bool,
    #[serde(default = "default_true")]
    pub handoff_session: bool,
    #[serde(default)]
    pub branch_hint: Option<String>,
}

/// Response returned by `POST /api/fleet/teleport`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetTeleportResponse {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_prompt: Option<String>,
    pub dest_repo_path: String,
    pub worktree_path: String,
    pub branch: String,
    pub head_sha: String,
    pub wip_applied: bool,
    pub imported_checkpoints: usize,
    pub bundle_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_changed_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_url: Option<String>,
}

/// Request to store a short-lived composer draft for cross-host session handoff.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateHandoffDraftRequest {
    pub session_id: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub text: String,
}

/// Stored ephemeral composer draft returned by `POST/GET /api/sessions/handoff-draft`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffDraftPayload {
    pub draft_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub text: String,
    pub created_at: i64,
}

const MAX_PACK_STDOUT_BYTES: usize = 256 * 1024;
const MAX_PACK_STDERR_BYTES: usize = 32 * 1024;

/// Strips Windows verbatim `\\?\` prefixes from canonicalized `PathBuf`s so `cmd /C` and Git work cleanly.
#[must_use]
pub(crate) fn normalize_canonical_path(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_windows_verbatim_prefix(&raw);
    if matches!(stripped, std::borrow::Cow::Borrowed(_)) {
        path
    } else {
        PathBuf::from(stripped.into_owned())
    }
}

/// Returns a shared per-canonical-repo async mutex to serialize mutating Git operations
/// (`git init`, `fetch`, `update-ref`, `worktree add/remove`) on the same repository.
pub(crate) fn repo_git_lock(repo_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = std::fs::canonicalize(repo_root)
        .map_or_else(|_| repo_root.to_path_buf(), normalize_canonical_path);
    let mut map = LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if map.len() > 256 {
        map.retain(|_, v| Arc::strong_count(v) > 1);
    }
    Arc::clone(
        map.entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

/// Writes `bytes` to a brand-new `0600` (`O_NOFOLLOW`) temporary file without following symlinks.
pub(crate) fn write_private_temp_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    Ok(())
}

/// Minimal RFC 3986 percent-decoder for header metadata segments.
#[must_use]
pub(crate) fn decode_uri_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Computes a hardened working-tree change summary (`diff --shortstat` + untracked count)
/// without executing repository hooks or `fsmonitor`.
pub(crate) async fn compute_hardened_diff_summary(repo_root: &Path) -> Option<String> {
    let stat = run_hardened_git(
        repo_root,
        &[
            "diff",
            "--shortstat",
            "HEAD",
            "--",
            ".",
            ":!.redstart-worktrees",
            ":!.redstart-artifacts",
        ],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .ok()
    .map(|s| s.trim().to_owned())
    .filter(|s| !s.is_empty());
    let untracked = run_hardened_git(
        repo_root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--",
            ".",
            ":!.redstart-worktrees",
            ":!.redstart-artifacts",
        ],
        &[],
        GIT_COMMAND_TIMEOUT,
    )
    .await
    .ok()
    .map_or(0, |s| s.lines().filter(|l| !l.trim().is_empty()).count());
    match (stat, untracked) {
        (Some(s), 0) => Some(s),
        (Some(s), n) => Some(format!("{s}, {n} untracked")),
        (None, n) if n > 0 => Some(format!("{n} untracked file(s)")),
        _ => None,
    }
}

/// Runs a `git` command with hooks, `ext::` transport, symlinks, submodules, and `fsmonitor` disabled.
pub(crate) async fn run_hardened_git(
    cwd: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd);
    cmd.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.symlinks=false",
        "-c",
        "submodule.recurse=false",
    ]);
    cmd.args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env_remove("REDSTART_TOKEN");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let (stdout, _stderr, _trunc) =
        run_command_output_bounded(cmd, MAX_PACK_STDOUT_BYTES, MAX_PACK_STDERR_BYTES, timeout)
            .await
            .map_err(|e| {
                anyhow::anyhow!("git {} failed: {e}", args.first().copied().unwrap_or(""))
            })?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_shas_and_sanitizes_slugs() {
        assert!(is_valid_git_sha("0123456789abcdef0123456789abcdef01234567"));
        assert!(is_valid_git_sha(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        ));
        assert!(!is_valid_git_sha("HEAD"));
        assert!(!is_valid_git_sha("0123456789abcdef"));
        assert!(!is_valid_git_sha(
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
        ));

        assert_eq!(sanitize_teleport_slug("feat/my-branch!!"), "feat-my-branch");
        assert_eq!(sanitize_teleport_slug("../../../etc"), "etc");
        assert_eq!(sanitize_teleport_slug("   ---   "), "worktree");
    }
}
