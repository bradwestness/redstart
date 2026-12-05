use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::warn;

struct SessionEpochStore {
    epoch: u64,
    persist_path: Option<PathBuf>,
}

impl SessionEpochStore {
    fn new_ephemeral() -> Self {
        Self {
            epoch: generate_random_epoch(),
            persist_path: None,
        }
    }

    fn load_or_init(path: &Path) -> anyhow::Result<Self> {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(parsed) = raw.trim().parse::<u64>()
            && parsed >= 2
        {
            return Ok(Self {
                epoch: parsed,
                persist_path: Some(path.to_path_buf()),
            });
        }
        let epoch = generate_random_epoch();
        crate::env_file::write_private_file(path, format!("{epoch}\n").as_bytes())?;
        Ok(Self {
            epoch,
            persist_path: Some(path.to_path_buf()),
        })
    }

    fn revoke(&mut self) -> u64 {
        let prev = self.epoch;
        let mut next = prev
            .checked_add(1)
            .filter(|&v| v >= 2)
            .unwrap_or_else(generate_random_epoch);
        if next == prev {
            next = prev.wrapping_add(1).max(2);
        }
        self.epoch = next;
        if let Some(path) = self.persist_path.as_deref()
            && let Err(err) =
                crate::env_file::write_private_file(path, format!("{next}\n").as_bytes())
        {
            warn!(
                error = %err,
                path = %path.display(),
                "Failed persisting revoked session epoch"
            );
        }
        next
    }
}

fn generate_random_epoch() -> u64 {
    let mut bytes = [0u8; 8];
    let raw = if getrandom::fill(&mut bytes).is_ok() {
        u64::from_le_bytes(bytes)
    } else {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        secs ^ (u64::from(std::process::id()) << 32)
    };
    // Keep epoch >= 2 (never legacy 1) and < 2^62 so monotonic increments never wrap.
    (raw & ((1u64 << 62) - 1)).max(2)
}

static SESSION_EPOCH: LazyLock<Mutex<SessionEpochStore>> =
    LazyLock::new(|| Mutex::new(SessionEpochStore::new_ephemeral()));

pub(crate) fn current_session_epoch() -> u64 {
    SESSION_EPOCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .epoch
}

/// Immediately invalidates all previously issued browser session cookies server-side and
/// persists the incremented revocation epoch when configured.
pub fn revoke_all_sessions() {
    SESSION_EPOCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .revoke();
}

/// Resolves the default owner-only `session.epoch` state file path alongside `server.env`.
#[must_use]
pub fn default_session_epoch_path(env_file: Option<&Path>) -> Option<PathBuf> {
    let dir = env_file
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            crate::env_file::default_env_path()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })?;
    Some(dir.join("session.epoch"))
}

/// Initializes the persistent session revocation epoch from `path`, creating a CSPRNG-seeded
/// owner-only state file if missing so revoked cookies can never resurrect across restarts.
pub fn init_session_epoch_store(path: &Path) -> anyhow::Result<u64> {
    let loaded = SessionEpochStore::load_or_init(path)?;
    let epoch = loaded.epoch;
    let mut guard = SESSION_EPOCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = loaded;
    Ok(epoch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_session::{
        mint_session_cookie_value_with_epoch, verify_session_cookie_value_with_epoch,
    };

    #[test]
    fn persists_revocation_epoch_across_simulated_restarts() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-epoch-test-{}-{}",
            std::process::id(),
            generate_random_epoch()
        ));
        let path = dir.join("session.epoch");

        let mut boot1 = SessionEpochStore::load_or_init(&path).expect("init store");
        assert!(boot1.epoch >= 2, "epoch must never be legacy 1");
        let c1 = mint_session_cookie_value_with_epoch("master-tok", boot1.epoch);
        assert!(verify_session_cookie_value_with_epoch(
            &c1,
            "master-tok",
            boot1.epoch
        ));

        let prev_epoch = boot1.epoch;
        let next_epoch = boot1.revoke();
        assert_eq!(next_epoch, prev_epoch + 1);
        assert!(!verify_session_cookie_value_with_epoch(
            &c1,
            "master-tok",
            boot1.epoch
        ));
        let c2 = mint_session_cookie_value_with_epoch("master-tok", boot1.epoch);
        assert!(verify_session_cookie_value_with_epoch(
            &c2,
            "master-tok",
            boot1.epoch
        ));

        // Simulate full server restart loading the same persisted epoch file.
        let boot2 = SessionEpochStore::load_or_init(&path).expect("reload store");
        assert_eq!(boot2.epoch, boot1.epoch);
        assert!(
            !verify_session_cookie_value_with_epoch(&c1, "master-tok", boot2.epoch),
            "revoked cookie must stay invalid after restart"
        );
        assert!(
            verify_session_cookie_value_with_epoch(&c2, "master-tok", boot2.epoch),
            "post-logout active cookie must stay valid after restart"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ephemeral_boots_do_not_reuse_hardcoded_epoch_one() {
        let a = SessionEpochStore::new_ephemeral();
        let b = SessionEpochStore::new_ephemeral();
        assert!(a.epoch >= 2);
        assert!(b.epoch >= 2);
        assert_ne!(a.epoch, b.epoch);
    }
}
