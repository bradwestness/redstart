//! Single-owner in-memory registry for resilient Private Shell PTY sessions.
//!
//! Coordinates session concurrency permits, single-use rotating resume tokens, caller principal
//! binding, seamless attachment handoff on reconnect, and bounded detach grace timers.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::HeaderMap;
use redstart_protocol::pty_status::PtyTabSummary;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, oneshot};
use tracing::info;
use zeroize::Zeroizing;

use crate::auth::{AuthPrincipal, CapabilitySet};
pub use crate::pty_buffer::{MAX_DETACHED_BUFFER_BYTES, ManagedPtySession, NextOutbound};
pub(crate) use crate::pty_buffer::{PtyTabEvent, WsPhoneEventStream};
use crate::pty_buffer::{
    broadcast_pty_tabs_changed, reap_if_detached_and_exited, run_session_output_pump,
    spawn_grace_timer,
};
pub use crate::pty_security::owner_key_from_auth;
use crate::pty_security::{generate_random_b64, hash_resume_token, is_secure_pty_principal};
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
    pub label: String,
    pub persistent: bool,
    pub session: Arc<ManagedPtySession>,
    pub cancel_rx: oneshot::Receiver<()>,
}

pub(crate) struct PtySessionRegistryInner {
    grace_period: Duration,
    session_semaphore: Arc<Semaphore>,
    handshake_semaphore: Arc<Semaphore>,
    pub(crate) sessions: Mutex<HashMap<String, Arc<ManagedPtySession>>>,
    pub(crate) tab_events_tx: broadcast::Sender<PtyTabEvent>,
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
        let (tab_events_tx, _) = broadcast::channel::<PtyTabEvent>(128);
        Self {
            inner: Arc::new(PtySessionRegistryInner {
                grace_period,
                session_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_PTY_SESSIONS)),
                handshake_semaphore: Arc::new(Semaphore::new(MAX_HANDSHAKE_CONCURRENCY)),
                sessions: Mutex::new(HashMap::new()),
                tab_events_tx,
            }),
        }
    }

    /// Subscribes an ACP WebSocket principal to owner-scoped `pty_tabs_changed` frames iff it
    /// holds `CapabilitySet::ALL`, arrived over a secure PTY transport, and has an owner key.
    pub(crate) fn subscribe_tab_events_for_ws(
        &self,
        auth: &AuthPrincipal,
        headers: &HeaderMap,
    ) -> Option<(String, broadcast::Receiver<PtyTabEvent>)> {
        if !auth.is_authenticated()
            || !auth.has(CapabilitySet::ALL)
            || !is_secure_pty_principal(auth, headers)
        {
            return None;
        }
        let owner_key = owner_key_from_auth(auth)?;
        Some((owner_key, self.inner.tab_events_tx.subscribe()))
    }

    fn broadcast_tabs_changed(&self, owner_key: &str, session_id: &str, reason: &str) {
        broadcast_pty_tabs_changed(&self.inner.tab_events_tx, owner_key, session_id, reason);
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
        self.create_session_with_options(
            requested_cwd,
            fallback_cwd,
            cols,
            rows,
            owner_key,
            None,
            false,
        )
    }

    /// Spawns a fresh labeled, optionally persistent PTY session.
    #[allow(clippy::too_many_arguments)]
    pub fn create_session_with_options(
        &self,
        requested_cwd: Option<&str>,
        fallback_cwd: &Path,
        cols: u16,
        rows: u16,
        owner_key: String,
        label: Option<&str>,
        persistent: bool,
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
            label,
            persistent,
        ));
        let shell = managed.shell_label.clone();
        let cwd = managed.cwd_display.clone();
        let resolved_label = managed
            .state
            .lock()
            .map_or_else(|_| shell.clone(), |s| s.label.clone());

        if let Ok(mut map) = self.inner.sessions.lock() {
            map.insert(session_id.clone(), Arc::clone(&managed));
        }

        tokio::spawn(run_session_output_pump(
            Arc::clone(&managed),
            raw_out_rx,
            self.inner.tab_events_tx.clone(),
            Arc::downgrade(&self.inner),
        ));
        self.broadcast_tabs_changed(&managed.owner_key, &session_id, "created");

        Ok(AttachedPtySession {
            session_id,
            resume_token,
            attach_gen: 1,
            resumed: false,
            shell,
            cwd,
            label: resolved_label,
            persistent,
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
        let (label, persistent) = managed.state.lock().map_or_else(
            |_| (managed.shell_label.clone(), false),
            |s| (s.label.clone(), s.persistent),
        );
        self.broadcast_tabs_changed(&managed.owner_key, &managed.session_id, "attached");

        Ok(AttachedPtySession {
            session_id: managed.session_id.clone(),
            resume_token: next_token,
            attach_gen,
            resumed: true,
            shell: managed.shell_label.clone(),
            cwd: managed.cwd_display.clone(),
            label,
            persistent,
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

        let (armed, exited) = {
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
            if state.exited_code.is_some() {
                (false, true)
            } else {
                if !state.persistent {
                    state.grace_abort = Some(spawn_grace_timer(
                        Arc::downgrade(&self.inner),
                        session_id,
                        attach_gen,
                        self.inner.grace_period,
                    ));
                }
                (true, false)
            }
        };

        if exited {
            if reap_if_detached_and_exited(&Arc::downgrade(&self.inner), session_id) {
                self.broadcast_tabs_changed(&managed.owner_key, session_id, "exited");
            }
            return;
        }
        if armed {
            managed.space_notify.notify_one();
            self.broadcast_tabs_changed(&managed.owner_key, session_id, "detached");
            info!(
                shell = %managed.shell_label,
                grace_secs = self.inner.grace_period.as_secs(),
                "Private Shell detached; holding PTY in RAM"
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
            self.broadcast_tabs_changed(&session.owner_key, session_id, "closed");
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
            self.broadcast_tabs_changed(&session.owner_key, session_id, "closed");
        }
    }

    /// Lists all active/detached PTY tabs owned by `owner_key` (sorted by creation time).
    #[must_use]
    pub fn list_tabs_for_owner(&self, owner_key: &str) -> Vec<PtyTabSummary> {
        let owned: Vec<Arc<ManagedPtySession>> = self.inner.sessions.lock().map_or_default(|map| {
            map.values()
                .filter(|s| s.owner_key == owner_key)
                .cloned()
                .collect()
        });
        let mut tabs: Vec<PtyTabSummary> = owned.iter().filter_map(|s| s.tab_summary()).collect();
        tabs.sort_by_key(|t| t.created_at_ms);
        tabs
    }

    /// Issues a fresh single-use 30s handoff token for `owner_key` to re-attach to `session_id`
    /// from any authenticated device over a new E2EE `/ws/pty` connection.
    pub fn issue_handoff_for_owner(
        &self,
        session_id: &str,
        owner_key: &str,
    ) -> Result<(Zeroizing<String>, PtyTabSummary), PtyRegistryError> {
        let managed = self
            .inner
            .sessions
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).cloned())
            .filter(|s| s.owner_key == owner_key)
            .ok_or(PtyRegistryError::SessionExpired)?;
        let token =
            Zeroizing::new(generate_random_b64(32).map_err(|()| PtyRegistryError::CryptoFailure)?);
        let hash = hash_resume_token(token.as_str());
        if !managed.install_handoff_token(&hash) {
            return Err(PtyRegistryError::SessionExpired);
        }
        let summary = managed
            .tab_summary()
            .ok_or(PtyRegistryError::SessionExpired)?;
        Ok((token, summary))
    }

    /// Updates a tab's user label and/or persistence flag if owned by `owner_key`.
    #[must_use]
    pub fn update_tab_for_owner(
        &self,
        session_id: &str,
        owner_key: &str,
        label: Option<&str>,
        persistent: Option<bool>,
    ) -> Option<PtyTabSummary> {
        let managed = self
            .inner
            .sessions
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).cloned())
            .filter(|s| s.owner_key == owner_key)?;
        let updated = managed.update_meta(label, persistent)?;
        if persistent == Some(false)
            && let Ok(mut state) = managed.state.lock()
            && !state.terminated
            && !state.attached
            && state.exited_code.is_none()
            && state.grace_abort.is_none()
        {
            state.grace_abort = Some(spawn_grace_timer(
                Arc::downgrade(&self.inner),
                session_id,
                state.attach_gen,
                self.inner.grace_period,
            ));
        }
        self.broadcast_tabs_changed(owner_key, session_id, "updated");
        Some(updated)
    }

    /// Explicitly terminates a tab if owned by `owner_key`.
    #[must_use]
    pub fn terminate_for_owner(&self, session_id: &str, owner_key: &str) -> bool {
        let removed = self.inner.sessions.lock().ok().and_then(|mut map| {
            let owned = map
                .get(session_id)
                .is_some_and(|s| s.owner_key == owner_key);
            if owned { map.remove(session_id) } else { None }
        });
        if let Some(session) = removed {
            session.terminate_now();
            self.broadcast_tabs_changed(owner_key, session_id, "closed");
            true
        } else {
            false
        }
    }
}
