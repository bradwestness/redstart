//! Single-owner in-memory registry for resilient Private Shell PTY sessions.
//!
//! Coordinates session concurrency permits, single-use rotating resume tokens, caller principal
//! binding, seamless attachment handoff on reconnect, and bounded detach grace timers.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tracing::{info, warn};
use zeroize::{Zeroize, Zeroizing};

use crate::auth::{AuthKind, AuthPrincipal};
use crate::pty_buffer::run_session_output_pump;
pub use crate::pty_buffer::{MAX_DETACHED_BUFFER_BYTES, ManagedPtySession, NextOutbound};
use crate::pty_session::PtySession;

/// Maximum concurrent live or detached PTY sessions on a host.
pub const MAX_CONCURRENT_PTY_SESSIONS: usize = 8;
/// Default grace window to keep a PTY alive after an unexpected network drop (10 minutes).
pub const DEFAULT_PTY_DETACH_GRACE: Duration = Duration::from_secs(600);
const MAX_HANDSHAKE_CONCURRENCY: usize = MAX_CONCURRENT_PTY_SESSIONS * 2;

/// Errors returned by [`PtySessionRegistry`] during session creation or resumption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyRegistryError {
    MaxSessionsReached,
    SessionExpired,
    SpawnFailed(String),
    CryptoFailure,
}

/// Live attachment handle returned by `create_session` or `resume_session`.
pub struct AttachedPtySession {
    pub session_id: String,
    pub resume_token: Zeroizing<String>,
    pub attach_gen: u64,
    pub resumed: bool,
    pub shell: String,
    pub cwd: String,
    pub session: Arc<ManagedPtySession>,
    pub cancel_rx: oneshot::Receiver<()>,
}

/// Computes a stable principal binding key so a resume token cannot be used across different
/// authenticated identities. Returns `None` (fail closed) when no non-empty principal exists.
#[must_use]
pub fn owner_key_from_auth(auth: &AuthPrincipal) -> Option<String> {
    match auth.kind {
        AuthKind::TailscaleOwner | AuthKind::TailscalePeer => {
            if let Some(login) = auth
                .login
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(format!("ts-login:{}", login.to_ascii_lowercase()))
            } else if let Some(stable_id) = auth
                .stable_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(format!("ts-id:{stable_id}"))
            } else {
                auth.node_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|node| format!("ts-node:{}", node.to_ascii_lowercase()))
            }
        }
        AuthKind::BearerToken | AuthKind::SessionCookie | AuthKind::QueryToken => {
            Some("owner:token".to_owned())
        }
        AuthKind::NoAuthConfigured => Some("owner:local".to_owned()),
        AuthKind::Unauthenticated => None,
    }
}

struct PtySessionRegistryInner {
    grace_period: Duration,
    session_semaphore: Arc<Semaphore>,
    handshake_semaphore: Arc<Semaphore>,
    sessions: Mutex<HashMap<String, Arc<ManagedPtySession>>>,
}

impl Drop for PtySessionRegistryInner {
    fn drop(&mut self) {
        let sessions: Vec<Arc<ManagedPtySession>> = self
            .sessions
            .lock()
            .map_or_default(|mut map| map.drain().map(|(_, s)| s).collect());
        for session in sessions {
            session.terminate_now();
        }
    }
}

/// Process-local registry tracking active and detached Private Shell PTY sessions.
#[derive(Clone)]
pub struct PtySessionRegistry {
    inner: Arc<PtySessionRegistryInner>,
}

impl Default for PtySessionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PtySessionRegistry {
    /// Creates a registry with the default 10-minute detach grace period.
    #[must_use]
    pub fn new() -> Self {
        Self::with_grace(DEFAULT_PTY_DETACH_GRACE)
    }

    /// Creates a registry with a custom detach grace period (e.g., short deadlines in tests).
    #[must_use]
    pub fn with_grace(grace_period: Duration) -> Self {
        Self {
            inner: Arc::new(PtySessionRegistryInner {
                grace_period,
                session_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_PTY_SESSIONS)),
                handshake_semaphore: Arc::new(Semaphore::new(MAX_HANDSHAKE_CONCURRENCY)),
                sessions: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Returns the configured detach grace period in whole seconds.
    #[must_use]
    pub fn grace_secs(&self) -> u64 {
        self.inner.grace_period.as_secs()
    }

    /// Acquires a short-lived handshake concurrency permit to bound uncompleted upgrades.
    #[must_use]
    pub fn try_acquire_handshake_permit(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.inner.handshake_semaphore)
            .try_acquire_owned()
            .ok()
    }

    /// Returns the number of live + detached sessions currently registered.
    #[must_use]
    pub fn active_session_count(&self) -> usize {
        self.inner.sessions.lock().map_or(0, |m| m.len())
    }

    /// Spawns a fresh PTY session, registers it, and returns an initial attachment handle.
    pub fn create_session(
        &self,
        requested_cwd: Option<&str>,
        fallback_cwd: &Path,
        cols: u16,
        rows: u16,
        owner_key: String,
    ) -> Result<AttachedPtySession, PtyRegistryError> {
        let permit = Arc::clone(&self.inner.session_semaphore)
            .try_acquire_owned()
            .map_err(|_| PtyRegistryError::MaxSessionsReached)?;

        let session_id = generate_random_b64(16).map_err(|()| PtyRegistryError::CryptoFailure)?;
        let resume_token =
            Zeroizing::new(generate_random_b64(32).map_err(|()| PtyRegistryError::CryptoFailure)?);
        let token_hash = hash_resume_token(resume_token.as_str());

        let (pty, raw_out_rx) = PtySession::spawn(requested_cwd, fallback_cwd, cols, rows)
            .map_err(|e| PtyRegistryError::SpawnFailed(e.to_string()))?;

        let (cancel_tx, cancel_rx) = oneshot::channel();
        let managed = Arc::new(ManagedPtySession::new(
            session_id.clone(),
            owner_key,
            pty,
            &token_hash,
            cancel_tx,
            permit,
        ));
        let shell = managed.shell_label.clone();
        let cwd = managed.cwd_display.clone();

        if let Ok(mut map) = self.inner.sessions.lock() {
            map.insert(session_id.clone(), Arc::clone(&managed));
        }

        tokio::spawn(run_session_output_pump(Arc::clone(&managed), raw_out_rx));

        Ok(AttachedPtySession {
            session_id,
            resume_token,
            attach_gen: 1,
            resumed: false,
            shell,
            cwd,
            session: managed,
            cancel_rx,
        })
    }

    /// Re-attaches to an existing live or detached PTY session after verifying the single-use
    /// resume token and caller principal, rotating the token immediately.
    pub fn resume_session(
        &self,
        session_id: &str,
        resume_token: &str,
        owner_key: &str,
        cols: u16,
        rows: u16,
    ) -> Result<AttachedPtySession, PtyRegistryError> {
        let managed = {
            let Ok(map) = self.inner.sessions.lock() else {
                return Err(PtyRegistryError::SessionExpired);
            };
            map.get(session_id).cloned()
        }
        .ok_or(PtyRegistryError::SessionExpired)?;

        if managed.owner_key != owner_key {
            return Err(PtyRegistryError::SessionExpired);
        }

        let incoming_hash = hash_resume_token(resume_token);
        let next_token =
            Zeroizing::new(generate_random_b64(32).map_err(|()| PtyRegistryError::CryptoFailure)?);
        let next_hash = hash_resume_token(next_token.as_str());

        let Some((attach_gen, cancel_rx)) =
            managed.verify_and_rotate_token(&incoming_hash, &next_hash)
        else {
            return Err(PtyRegistryError::SessionExpired);
        };

        managed.resize(cols, rows);
        managed.output_notify.notify_one();
        managed.space_notify.notify_one();

        Ok(AttachedPtySession {
            session_id: managed.session_id.clone(),
            resume_token: next_token,
            attach_gen,
            resumed: true,
            shell: managed.shell_label.clone(),
            cwd: managed.cwd_display.clone(),
            session: managed,
            cancel_rx,
        })
    }

    /// Marks the session detached if `attach_gen` is still the active attachment, arming the
    /// bounded grace-expiry timer to reap the PTY if the client does not reconnect in time.
    pub fn detach_if_current(&self, session_id: &str, attach_gen: u64) {
        let managed = {
            let Ok(map) = self.inner.sessions.lock() else {
                return;
            };
            map.get(session_id).cloned()
        };
        let Some(managed) = managed else {
            return;
        };

        let armed = {
            let Ok(mut state) = managed.state.lock() else {
                return;
            };
            if state.terminated || state.attach_gen != attach_gen {
                return;
            }
            state.attached = false;
            state.cancel_tx.take();
            if let Some(prev) = state.grace_abort.take() {
                prev.abort();
            }
            let weak_inner = Arc::downgrade(&self.inner);
            let sid = session_id.to_owned();
            let grace = self.inner.grace_period;
            let timer = tokio::spawn(async move {
                tokio::time::sleep(grace).await;
                expire_detached_session(&weak_inner, &sid, attach_gen);
            });
            state.grace_abort = Some(timer.abort_handle());
            true
        };

        if armed {
            managed.space_notify.notify_one();
            info!(
                shell = %managed.shell_label,
                grace_secs = self.inner.grace_period.as_secs(),
                "Private Shell detached after transport drop; holding PTY during grace window"
            );
        }
    }

    /// Immediately terminates the session, zeroizes all buffered output, removes it from the
    /// registry, and frees its concurrency permit.
    pub fn terminate(&self, session_id: &str) {
        let removed = self
            .inner
            .sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(session_id));
        if let Some(session) = removed {
            session.terminate_now();
        }
    }

    /// Terminates the session only if `attach_gen` is still its active attachment generation,
    /// preventing a superseded half-open socket from killing a newly-resumed live shell.
    pub fn terminate_if_current(&self, session_id: &str, attach_gen: u64) {
        let removed = self.inner.sessions.lock().ok().and_then(|mut map| {
            let matches = map
                .get(session_id)
                .is_some_and(|session| session.is_current_gen(attach_gen));
            if matches {
                map.remove(session_id)
            } else {
                None
            }
        });
        if let Some(session) = removed {
            session.terminate_now();
        }
    }
}

fn expire_detached_session(
    weak_inner: &Weak<PtySessionRegistryInner>,
    session_id: &str,
    expected_gen: u64,
) {
    let Some(inner) = weak_inner.upgrade() else {
        return;
    };
    let candidate = {
        let Ok(mut map) = inner.sessions.lock() else {
            return;
        };
        let should_remove = map.get(session_id).is_some_and(|session| {
            session
                .state
                .lock()
                .is_ok_and(|s| !s.attached && s.attach_gen == expected_gen)
        });
        if should_remove {
            map.remove(session_id)
        } else {
            None
        }
    };
    if let Some(session) = candidate {
        warn!(
            shell = %session.shell_label,
            "Private Shell detach grace window expired; terminating PTY"
        );
        session.terminate_now();
    }
}

fn generate_random_b64(num_bytes: usize) -> Result<String, ()> {
    let mut raw = vec![0u8; num_bytes];
    getrandom::fill(&mut raw).map_err(|_| ())?;
    let encoded = URL_SAFE_NO_PAD.encode(&raw);
    raw.zeroize();
    Ok(encoded)
}

fn hash_resume_token(token: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha256::new();
    hasher.update(b"redstart-pty-resume-v1:");
    hasher.update(token.as_bytes());
    Zeroizing::new(hasher.finalize().into())
}
