//! Durable, owner-only environment overrides (`agent.env` and `agent.<id>.env`) for spawned ACP
//! agent child processes, plus the `POST /api/agents/{id}/restart` live-respawn endpoint.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::json;
use tracing::warn;

pub use crate::agent_env_setup::{
    ShellWrapperHint, capture_provider_env_from_iter, detect_shell_rc_wrappers,
    detect_shell_rc_wrappers_in, sync_agent_env_file, sync_agent_env_file_from_iter,
};
use crate::env_file::{default_env_path, parse_env_line, validate_env_value};
use crate::server::{RouterState, is_authorized};

pub(crate) const MAX_AGENT_ENV_FILE_BYTES: u64 = 128 * 1024;
pub(crate) const MAX_AGENT_ENV_ENTRIES: usize = 256;
const AGENT_RESTART_COOLDOWN: Duration = Duration::from_secs(2);

/// Server-internal environment prefixes that must never be forwarded from `agent*.env` into ACP
/// child processes.
const BLOCKED_CHILD_ENV_PREFIXES: &[&str] = &["REDSTART_"];

static CONFIG_DIR_OVERRIDE: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn config_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    CONFIG_DIR_OVERRIDE.get_or_init(|| Mutex::new(None))
}

/// Pins the config directory used to locate `agent.env` and `agent.<id>.env` to the parent
/// directory of `--env-file` (when configured).
pub fn set_config_dir_from_env_file(env_file: Option<&Path>) {
    let dir = env_file.and_then(Path::parent).map(Path::to_path_buf);
    *config_dir_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = dir;
}

/// Resolves the active Redstart configuration directory (`--env-file` parent or default config dir).
#[must_use]
pub fn resolve_config_dir() -> Option<PathBuf> {
    if let Some(overridden) = config_dir_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        return Some(overridden);
    }
    default_env_path()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Returns the global `agent.env` file path inside `config_dir`.
#[must_use]
pub fn global_agent_env_path(config_dir: &Path) -> PathBuf {
    config_dir.join("agent.env")
}

pub(crate) fn is_valid_agent_id(normalized: &str) -> bool {
    !normalized.is_empty()
        && normalized.len() <= 64
        && normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// Returns the per-agent `agent.<id>.env` file path inside `config_dir` when `agent_id` is a safe
/// identifier (`[a-z0-9_-]`, 1..=64 chars).
#[must_use]
pub fn per_agent_env_path(config_dir: &Path, agent_id: &str) -> Option<PathBuf> {
    let normalized = agent_id.trim().to_ascii_lowercase();
    if !is_valid_agent_id(&normalized) {
        return None;
    }
    Some(config_dir.join(format!("agent.{normalized}.env")))
}

pub(crate) fn is_valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) fn is_blocked_child_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    BLOCKED_CHILD_ENV_PREFIXES
        .iter()
        .any(|prefix| upper.starts_with(prefix))
}

fn open_safe_agent_env_file(path: &Path) -> Result<Option<fs::File>> {
    let link_meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("failed stating {}", path.display()));
        }
    };
    if link_meta.file_type().is_symlink() || !link_meta.is_file() {
        bail!(
            "refusing non-regular or symlink agent env file {}",
            path.display()
        );
    }

    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match opts.open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("failed opening {}", path.display()));
        }
    };
    let meta = file
        .metadata()
        .with_context(|| format!("failed inspecting open fd for {}", path.display()))?;
    if !meta.is_file() {
        bail!("refusing non-regular agent env file {}", path.display());
    }
    if meta.len() > MAX_AGENT_ENV_FILE_BYTES {
        bail!(
            "refusing oversized agent env file {} ({} bytes > {MAX_AGENT_ENV_FILE_BYTES})",
            path.display(),
            meta.len()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if meta.dev() != link_meta.dev() || meta.ino() != link_meta.ino() {
            bail!(
                "refusing agent env file changed during open {}",
                path.display()
            );
        }
        let euid = rustix::process::geteuid().as_raw();
        if meta.uid() != euid {
            bail!(
                "refusing agent env file {} owned by uid {} (expected uid {euid})",
                path.display(),
                meta.uid()
            );
        }
        let mode = meta.permissions().mode();
        if mode & 0o022 != 0 {
            bail!(
                "refusing group/world-writable agent env file {} (mode {:o}; run `chmod 600` to enable)",
                path.display(),
                mode & 0o777
            );
        }
    }
    Ok(Some(file))
}

/// Safely opens and parses an `agent*.env` file without symlink/FIFO/size TOCTOU races.
/// Returns `Ok(None)` strictly when `path` does not exist, and `Err(...)` if the file is a
/// symlink, non-regular, wrong owner, group/world-writable, oversized, or unreadable.
pub(crate) fn try_load_safe_agent_env_file(
    path: &Path,
) -> Result<Option<BTreeMap<String, String>>> {
    let Some(file) = open_safe_agent_env_file(path)? else {
        return Ok(None);
    };
    let mut buf = Vec::new();
    file.take(MAX_AGENT_ENV_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .with_context(|| format!("failed reading {}", path.display()))?;
    if buf.len() as u64 > MAX_AGENT_ENV_FILE_BYTES {
        bail!(
            "refusing oversized agent env file {} (exceeds {MAX_AGENT_ENV_FILE_BYTES} bytes)",
            path.display()
        );
    }
    let text = String::from_utf8(buf)
        .with_context(|| format!("agent env file {} is not valid UTF-8", path.display()))?;

    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some((key, val)) = parse_env_line(line) else {
            continue;
        };
        if !is_valid_env_key(&key) || is_blocked_child_env_key(&key) {
            continue;
        }
        if validate_env_value(&key, &val).is_err() {
            continue;
        }
        if out.len() >= MAX_AGENT_ENV_ENTRIES && !out.contains_key(&key) {
            break;
        }
        out.insert(key, val);
    }
    Ok(Some(out))
}

pub(crate) fn load_safe_agent_env_file(path: &Path) -> BTreeMap<String, String> {
    match try_load_safe_agent_env_file(path) {
        Ok(Some(map)) => map,
        Ok(None) => BTreeMap::new(),
        Err(err) => {
            warn!(path = %path.display(), error = %err, "Skipping agent env file");
            BTreeMap::new()
        }
    }
}

/// Loads merged `agent.env` + optional `agent.<id>.env` overrides from `config_dir`.
/// Per-agent entries override global `agent.env` entries.
#[must_use]
pub fn load_agent_env_overrides_from(
    config_dir: &Path,
    agent_id: Option<&str>,
) -> BTreeMap<String, String> {
    let mut merged = load_safe_agent_env_file(&global_agent_env_path(config_dir));
    if let Some(id) = agent_id
        && let Some(per_path) = per_agent_env_path(config_dir, id)
    {
        for (k, v) in load_safe_agent_env_file(&per_path) {
            if merged.len() < MAX_AGENT_ENV_ENTRIES || merged.contains_key(&k) {
                merged.insert(k, v);
            }
        }
    }
    merged
}

/// Loads merged `agent.env` + optional `agent.<id>.env` overrides from the active config dir.
#[must_use]
pub fn load_agent_env_overrides(agent_id: Option<&str>) -> BTreeMap<String, String> {
    let Some(dir) = resolve_config_dir() else {
        return BTreeMap::new();
    };
    load_agent_env_overrides_from(&dir, agent_id)
}

/// Applies `agent.env` + `agent.<id>.env` overrides to a Tokio ACP child process command while
/// always stripping `REDSTART_TOKEN`.
pub fn apply_tokio_agent_env(cmd: &mut tokio::process::Command, agent_id: Option<&str>) {
    for (k, v) in load_agent_env_overrides(agent_id) {
        cmd.env(k, v);
    }
    cmd.env_remove("REDSTART_TOKEN");
}

/// Applies `agent.env` + `agent.<id>.env` overrides to a synchronous child command (e.g. CLI
/// quota probes) while always stripping `REDSTART_TOKEN`.
pub fn apply_std_agent_env(cmd: &mut std::process::Command, agent_id: Option<&str>) {
    for (k, v) in load_agent_env_overrides(agent_id) {
        cmd.env(k, v);
    }
    cmd.env_remove("REDSTART_TOKEN");
}

/// Builds the Axum sub-router for agent subprocess lifecycle management (`POST /api/agents/{id}/restart`).
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/agents/{id}/restart", post(restart_agent_handler))
        .route("/acp/api/agents/{id}/restart", post(restart_agent_handler))
}

fn is_truthy_query_flag(query: &HashMap<String, String>, key: &str) -> bool {
    query
        .get(key)
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

async fn restart_agent_handler(
    State(state): State<RouterState>,
    AxumPath(raw_id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = raw_id.trim().to_ascii_lowercase();
    if !is_valid_agent_id(&id) {
        return (StatusCode::BAD_REQUEST, "invalid agent id").into_response();
    }
    let known = state.app.registry.list_specs().iter().any(|s| s.id == id);
    if !known {
        return (StatusCode::NOT_FOUND, "Unknown ACP agent").into_response();
    }
    let force = is_truthy_query_flag(&query, "force");
    if let Some(handle) = state.app.registry.get_running(&id) {
        if !force
            && (!handle.active_turns().is_empty() || !handle.interactive().all_pending().is_empty())
        {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "agent_id": id,
                    "error": "Agent has active turns or pending approvals; pass ?force=true to restart anyway"
                })),
            )
                .into_response();
        }
        if let Err(remaining) = handle.try_restart_with_cooldown(AGENT_RESTART_COOLDOWN) {
            let retry_after = remaining.as_secs().max(1);
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, retry_after.to_string())],
                Json(json!({
                    "ok": false,
                    "agent_id": id,
                    "error": "Agent restart cooldown active",
                    "retry_after_secs": retry_after
                })),
            )
                .into_response();
        }
        return Json(json!({ "ok": true, "agent_id": id, "restarted": true })).into_response();
    }
    Json(json!({ "ok": true, "agent_id": id, "restarted": false })).into_response()
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::env_file::write_private_file;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("redstart-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn merges_global_and_per_agent_env_and_blocks_redstart_keys() {
        let dir = TestDir::new("agent-env-merge");
        write_private_file(
            &global_agent_env_path(dir.path()),
            b"GOOGLE_CLOUD_PROJECT=global-proj\nGOOGLE_CLOUD_LOCATION=us-central1\nREDSTART_TOKEN=secret\n",
        )
        .expect("write global");
        write_private_file(
            &per_agent_env_path(dir.path(), "omp").expect("omp path"),
            b"GOOGLE_CLOUD_LOCATION=global\nOMP_PROFILE=work\nREDSTART_BIND=0.0.0.0:9999\n",
        )
        .expect("write omp");

        let merged = load_agent_env_overrides_from(dir.path(), Some("omp"));
        assert_eq!(
            merged.get("GOOGLE_CLOUD_PROJECT").map(String::as_str),
            Some("global-proj")
        );
        assert_eq!(
            merged.get("GOOGLE_CLOUD_LOCATION").map(String::as_str),
            Some("global")
        );
        assert_eq!(merged.get("OMP_PROFILE").map(String::as_str), Some("work"));
        assert!(!merged.contains_key("REDSTART_TOKEN"));
        assert!(!merged.contains_key("REDSTART_BIND"));

        assert!(per_agent_env_path(dir.path(), "../evil").is_none());
        assert!(per_agent_env_path(dir.path(), "omp/foo").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlink_and_world_writable_agent_env_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = TestDir::new("agent-env-perm");
        let real = dir.path().join("other.env");
        write_private_file(&real, b"GOOGLE_CLOUD_PROJECT=leaked\n").expect("write real");
        std::os::unix::fs::symlink(&real, global_agent_env_path(dir.path())).expect("symlink");
        assert!(load_agent_env_overrides_from(dir.path(), None).is_empty());

        fs::remove_file(global_agent_env_path(dir.path())).expect("rm symlink");
        let env_path = global_agent_env_path(dir.path());
        fs::write(&env_path, "GOOGLE_CLOUD_PROJECT=unsafe\n").expect("write");
        fs::set_permissions(&env_path, fs::Permissions::from_mode(0o666)).expect("chmod");
        assert!(try_load_safe_agent_env_file(&env_path).is_err());
        assert!(load_agent_env_overrides_from(dir.path(), None).is_empty());
    }

    #[test]
    fn rejects_oversized_and_truncates_entries_deterministically_in_file_order() {
        let dir = TestDir::new("agent-env-bounds");
        let missing = dir.path().join("missing.env");
        assert!(
            try_load_safe_agent_env_file(&missing)
                .expect("missing")
                .is_none()
        );

        let big_path = dir.path().join("big.env");
        let big_val = "x".repeat(usize::try_from(MAX_AGENT_ENV_FILE_BYTES).unwrap() + 16);
        write_private_file(&big_path, format!("BIG_KEY={big_val}\n").as_bytes()).expect("write");
        assert!(try_load_safe_agent_env_file(&big_path).is_err());

        let many_path = dir.path().join("many.env");
        let mut lines = String::new();
        for i in 0..(MAX_AGENT_ENV_ENTRIES + 10) {
            let _ = writeln!(lines, "KEY_{i:04}=val-{i}");
        }
        write_private_file(&many_path, lines.as_bytes()).expect("write many");
        let loaded = try_load_safe_agent_env_file(&many_path)
            .expect("ok")
            .expect("some");
        assert_eq!(loaded.len(), MAX_AGENT_ENV_ENTRIES);
        assert!(loaded.contains_key("KEY_0000"));
        assert!(loaded.contains_key(&format!("KEY_{:04}", MAX_AGENT_ENV_ENTRIES - 1)));
        assert!(!loaded.contains_key(&format!("KEY_{MAX_AGENT_ENV_ENTRIES:04}")));
    }
}
