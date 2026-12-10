use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use redstart_protocol::is_valid_host_id;
use serde::{Deserialize, Serialize};
use tracing::warn;

/// Authoritative identity of this `redstart-server` host across `/healthz`,
/// ACP `initialize._meta.redstart`, `/pair`, mDNS, and `/api/hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostIdentity {
    pub host_id: String,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_dns_name: Option<String>,
    pub public_url: String,
    pub web_url: String,
    pub host_os: String,
    pub host_arch: String,
}

impl HostIdentity {
    fn ephemeral_default() -> Self {
        Self {
            host_id: generate_host_id(),
            host_name: resolve_os_hostname(),
            tailnet_dns_name: None,
            public_url: "ws://127.0.0.1:9123/acp".to_owned(),
            web_url: "http://127.0.0.1:9123/".to_owned(),
            host_os: std::env::consts::OS.to_owned(),
            host_arch: std::env::consts::ARCH.to_owned(),
        }
    }
}

static HOST_IDENTITY: LazyLock<RwLock<HostIdentity>> =
    LazyLock::new(|| RwLock::new(HostIdentity::ephemeral_default()));

/// Returns the current process's authoritative `HostIdentity`.
#[must_use]
pub fn current_host_identity() -> HostIdentity {
    HOST_IDENTITY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Replaces the process's active `HostIdentity` (called once during server boot).
pub fn set_host_identity(identity: HostIdentity) {
    let mut guard = HOST_IDENTITY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = identity;
}

/// Resolves the owner-only `host.id` file path alongside `server.env`.
#[must_use]
pub fn default_host_id_path(env_file: Option<&Path>) -> Option<PathBuf> {
    let dir = env_file
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            crate::env_file::default_env_path()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })?;
    Some(dir.join("host.id"))
}

/// Loads the persistent `host.id` from `path`, or creates and persists a fresh `UUIDv4` if missing.
pub fn load_or_create_host_id(path: &Path) -> Result<String> {
    if let Ok(raw) = std::fs::read_to_string(path) {
        let trimmed = raw.trim();
        if is_valid_host_id(trimmed) {
            return Ok(trimmed.to_owned());
        }
    }
    let id = generate_host_id();
    crate::env_file::write_private_file(path, format!("{id}\n").as_bytes())?;
    Ok(id)
}

/// Loads or creates the persistent `host.id` for `env_file`, falling back to an ephemeral UUID
/// if the config directory cannot be determined or written.
#[must_use]
pub fn resolve_persistent_host_id(env_file: Option<&Path>) -> String {
    if let Some(path) = default_host_id_path(env_file) {
        match load_or_create_host_id(&path) {
            Ok(id) => return id,
            Err(err) => {
                warn!(
                    error = %err,
                    path = %path.display(),
                    "Failed initializing persistent host.id; using ephemeral host ID"
                );
            }
        }
    }
    generate_host_id()
}

/// Generates a random RFC 4122 `UUIDv4` string using OS CSPRNG (`getrandom`).
#[must_use]
pub fn generate_host_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = u128::from(std::process::id());
        let mixed = nanos ^ (pid << 64) ^ 0x5245_4453_5441_5254_u128;
        bytes = mixed.to_le_bytes();
    }
    // RFC 4122 version 4 & variant 1 bits.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format_uuid(&bytes)
}

fn format_uuid(b: &[u8; 16]) -> String {
    let mut out = String::with_capacity(36);
    for (idx, byte) in b.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Resolves a human-friendly fallback machine hostname from OS metadata.
#[must_use]
pub fn resolve_os_hostname() -> String {
    sysinfo::System::host_name()
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Redstart".to_owned())
}

/// Normalizes a user-supplied host display name, rejecting empty or control-char values.
#[must_use]
pub fn sanitize_host_name(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }
    if trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_stable_host_id_across_reloads() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-host-id-test-{}-{}",
            std::process::id(),
            generate_host_id()
        ));
        let path = dir.join("host.id");

        let first = load_or_create_host_id(&path).expect("create host.id");
        assert!(is_valid_host_id(&first));
        assert_eq!(first.len(), 36);
        assert_eq!(&first[14..15], "4");

        let second = load_or_create_host_id(&path).expect("reload host.id");
        assert_eq!(first, second);

        // Corrupted file is cleanly healed with a fresh valid UUID.
        std::fs::write(&path, "bad id with spaces!\n").expect("corrupt file");
        let healed = load_or_create_host_id(&path).expect("heal host.id");
        assert!(is_valid_host_id(&healed));
        assert_ne!(healed, "bad id with spaces!");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generates_distinct_uuid_v4_ids() {
        let a = generate_host_id();
        let b = generate_host_id();
        assert_ne!(a, b);
        assert!(is_valid_host_id(&a));
        assert!(is_valid_host_id(&b));
    }
}
