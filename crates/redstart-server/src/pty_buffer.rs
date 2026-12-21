//! Per-session RAM-only zeroizing fixed-capacity ring buffer and output pump for Private Shell.
//!
//! Security & privacy invariants:
//! - Strictly RAM-only fixed-capacity circular buffer (`MAX_DETACHED_BUFFER_BYTES = 256 KiB`)
//!   that NEVER reallocates, preventing unzeroized heap remnants in allocator freelists.
//! - All buffered stdout bytes, outbound chunks, and resume token hashes are `zeroize()`d on
//!   eviction, consumption, termination, and drop.
//! - Pre-rotation fallback token (`prev_token_hash`) is strictly single-use and expires after
//!   `PREV_TOKEN_TTL` (15 s) or upon explicit client `Keepalive` confirmation.

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use redstart_protocol::pty_status::{PtyStatusUpdate, PtyTabSummary, sanitize_pty_label};
use subtle::ConstantTimeEq as _;
use tokio::sync::{Notify, OwnedSemaphorePermit, mpsc, oneshot};
use zeroize::{Zeroize, Zeroizing};

use crate::pty_session::PtySession;

#[path = "pty_pump.rs"]
mod pty_pump;
#[path = "pty_ring.rs"]
mod pty_ring;

pub(crate) use pty_pump::{
    PtyTabEvent, WsPhoneEventStream, broadcast_pty_tabs_changed, reap_if_detached_and_exited,
    run_session_output_pump, spawn_grace_timer,
};
pub(crate) use pty_ring::ZeroizingRingBuffer;

/// Maximum RAM-only buffered stdout bytes retained while a PTY is detached (256 KiB).
pub const MAX_DETACHED_BUFFER_BYTES: usize = 256 * 1024;
/// Backpressure threshold while an attached WebSocket is actively consuming output.
pub(crate) const ATTACHED_BACKPRESSURE_BYTES: usize = 128 * 1024;
/// Maximum plaintext bytes per outbound `PtyFrame::Data` chunk (well under 64 KiB frame cap).
const REPLAY_CHUNK_BYTES: usize = 32 * 1024;
/// Maximum window during which a pre-rotation resume token may be retried once if the rotated
/// `SessionToken` frame was lost in transit before the client acknowledged it.
const PREV_TOKEN_TTL: Duration = Duration::from_secs(15);
/// Maximum validity of a single-use authenticated cross-device handoff token (30 s).
const HANDOFF_TOKEN_TTL: Duration = Duration::from_secs(30);

/// Next outbound item available for an attached WebSocket writer.
pub enum NextOutbound {
    Data {
        head_offset: u64,
        bytes: Vec<u8>,
    },
    Status {
        seq: u64,
        update: Option<PtyStatusUpdate>,
    },
    Exited(i32),
    SupersededOrTerminated,
}

impl Drop for NextOutbound {
    fn drop(&mut self) {
        if let Self::Data { bytes, .. } = self {
            bytes.zeroize();
        }
    }
}

pub(crate) struct SessionAttachmentState {
    pub(crate) attach_gen: u64,
    pub(crate) attached: bool,
    pub(crate) cancel_tx: Option<oneshot::Sender<()>>,
    pub(crate) grace_abort: Option<tokio::task::AbortHandle>,
    pub(crate) pending_buf: ZeroizingRingBuffer,
    pub(crate) exited_code: Option<i32>,
    pub(crate) resume_token_hash: [u8; 32],
    pub(crate) prev_token_hash: Option<[u8; 32]>,
    pub(crate) prev_token_expires_at: Option<Instant>,
    pub(crate) handoff_token_hash: Option<[u8; 32]>,
    pub(crate) handoff_expires_at: Option<Instant>,
    pub(crate) label: String,
    pub(crate) persistent: bool,
    pub(crate) created_at_ms: u64,
    pub(crate) last_activity_ms: u64,
    pub(crate) program_status: Option<PtyStatusUpdate>,
    pub(crate) status_seq: u64,
    pub(crate) terminated: bool,
}

impl SessionAttachmentState {
    fn clear_prev_token(&mut self) {
        if let Some(mut prev) = self.prev_token_hash.take() {
            prev.zeroize();
        }
        self.prev_token_expires_at = None;
    }

    fn clear_handoff_token(&mut self) {
        if let Some(mut tok) = self.handoff_token_hash.take() {
            tok.zeroize();
        }
        self.handoff_expires_at = None;
    }
}

impl Drop for SessionAttachmentState {
    fn drop(&mut self) {
        self.resume_token_hash.zeroize();
        self.clear_prev_token();
        self.clear_handoff_token();
        if let Some(handle) = self.grace_abort.take() {
            handle.abort();
        }
    }
}

/// Live or detached PTY session managed by [`crate::pty_registry::PtySessionRegistry`].
pub struct ManagedPtySession {
    pub(crate) session_id: String,
    pub(crate) owner_key: String,
    pub(crate) shell_label: String,
    pub(crate) cwd_display: String,
    stdin_tx: Mutex<Option<mpsc::Sender<Zeroizing<Vec<u8>>>>>,
    pty: Mutex<Option<PtySession>>,
    pub(crate) state: Mutex<SessionAttachmentState>,
    pub(crate) output_notify: Notify,
    pub(crate) space_notify: Notify,
    permit: Mutex<Option<OwnedSemaphorePermit>>,
}

impl ManagedPtySession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        session_id: String,
        owner_key: String,
        pty: PtySession,
        token_hash: &[u8; 32],
        cancel_tx: oneshot::Sender<()>,
        permit: OwnedSemaphorePermit,
        label: Option<&str>,
        persistent: bool,
    ) -> Self {
        let shell_label = pty.shell_label().to_owned();
        let cwd_display = pty.cwd_display();
        let stdin_tx = pty.stdin_sender();
        let resolved_label = label
            .and_then(sanitize_pty_label)
            .unwrap_or_else(|| shell_label.clone());
        let now_ms = now_epoch_ms();
        Self {
            session_id,
            owner_key,
            shell_label,
            cwd_display,
            stdin_tx: Mutex::new(stdin_tx),
            pty: Mutex::new(Some(pty)),
            state: Mutex::new(SessionAttachmentState {
                attach_gen: 1,
                attached: true,
                cancel_tx: Some(cancel_tx),
                grace_abort: None,
                pending_buf: ZeroizingRingBuffer::new(MAX_DETACHED_BUFFER_BYTES),
                exited_code: None,
                resume_token_hash: *token_hash,
                prev_token_hash: None,
                prev_token_expires_at: None,
                handoff_token_hash: None,
                handoff_expires_at: None,
                label: resolved_label,
                persistent,
                created_at_ms: now_ms,
                last_activity_ms: now_ms,
                program_status: None,
                status_seq: 0,
                terminated: false,
            }),
            output_notify: Notify::new(),
            space_notify: Notify::new(),
            permit: Mutex::new(Some(permit)),
        }
    }

    /// Returns a read-only metadata summary of this PTY tab (never contains secrets or output).
    #[must_use]
    pub fn tab_summary(&self) -> Option<PtyTabSummary> {
        let fg = self.foreground_process();
        let state = self.state.lock().ok()?;
        if state.terminated || state.exited_code.is_some() {
            return None;
        }
        Some(PtyTabSummary {
            session_id: self.session_id.clone(),
            label: state.label.clone(),
            shell: self.shell_label.clone(),
            cwd: self.cwd_display.clone(),
            attached: state.attached,
            persistent: state.persistent,
            foreground_process: fg,
            program_status: state.program_status.as_ref().map(|s| s.status),
            status_detail: state.program_status.as_ref().and_then(|s| s.detail.clone()),
            created_at_ms: state.created_at_ms,
            last_activity_ms: state.last_activity_ms,
        })
    }

    /// Returns `(status_seq, current_program_status)` snapshot.
    #[must_use]
    pub fn program_status_snapshot(&self) -> (u64, Option<PtyStatusUpdate>) {
        self.state
            .lock()
            .map_or((0, None), |s| (s.status_seq, s.program_status.clone()))
    }

    /// Updates this tab's user label and/or persistence flag.
    pub fn update_meta(
        &self,
        label: Option<&str>,
        persistent: Option<bool>,
    ) -> Option<PtyTabSummary> {
        {
            let mut state = self.state.lock().ok()?;
            if state.terminated {
                return None;
            }
            if let Some(raw_label) = label
                && let Some(clean) = sanitize_pty_label(raw_label)
            {
                state.label = clean;
            }
            if let Some(p) = persistent {
                state.persistent = p;
                if p && let Some(handle) = state.grace_abort.take() {
                    handle.abort();
                }
            }
        }
        self.tab_summary()
    }

    /// Installs a short-lived single-use authenticated handoff token hash for cross-device attach.
    pub(crate) fn install_handoff_token(&self, token_hash: &[u8; 32]) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.terminated || state.exited_code.is_some() {
            return false;
        }
        state.clear_handoff_token();
        state.handoff_token_hash = Some(*token_hash);
        state.handoff_expires_at = Some(Instant::now() + HANDOFF_TOKEN_TTL);
        true
    }

    /// Returns the bounded stdin sender for forwarding decrypted client keystrokes.
    #[must_use]
    pub fn stdin_sender(&self) -> Option<mpsc::Sender<Zeroizing<Vec<u8>>>> {
        self.stdin_tx.lock().ok().and_then(|g| g.clone())
    }

    /// Returns `true` iff `my_gen` is still the active, non-terminated attachment generation.
    #[must_use]
    pub fn is_current_gen(&self, my_gen: u64) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| !s.terminated && s.attached && s.attach_gen == my_gen)
    }

    /// Updates the underlying PTY dimensions (triggers `SIGWINCH` on Unix).
    pub fn resize(&self, cols: u16, rows: u16) {
        if let Ok(guard) = self.pty.lock()
            && let Some(pty) = guard.as_ref()
        {
            pty.resize(cols, rows);
        }
    }

    /// Returns the short executable name of the foreground job, or `None` when idle.
    #[must_use]
    pub fn foreground_process(&self) -> Option<String> {
        self.pty
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(PtySession::foreground_process))
    }

    /// Waits until the next outbound stdout chunk, OSC 7501 status update, exit notification,
    /// or supersession/termination for attachment generation `my_gen`.
    pub async fn wait_for_outbound(&self, my_gen: u64, last_status_seq: u64) -> NextOutbound {
        loop {
            let notified = self.output_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.peek_next_outbound(my_gen, last_status_seq) {
                Some(item) => return item,
                None => notified.await,
            }
        }
    }

    fn peek_next_outbound(&self, my_gen: u64, last_status_seq: u64) -> Option<NextOutbound> {
        let Ok(state) = self.state.lock() else {
            return Some(NextOutbound::SupersededOrTerminated);
        };
        if state.terminated || !state.attached || state.attach_gen != my_gen {
            return Some(NextOutbound::SupersededOrTerminated);
        }
        if !state.pending_buf.is_empty() {
            let (head_offset, bytes) = state.pending_buf.peek_chunk(REPLAY_CHUNK_BYTES);
            return Some(NextOutbound::Data { head_offset, bytes });
        }
        if state.status_seq > last_status_seq {
            return Some(NextOutbound::Status {
                seq: state.status_seq,
                update: state.program_status.clone(),
            });
        }
        state.exited_code.map(NextOutbound::Exited)
    }

    /// Marks `count` leading bytes peeked at `peeked_head` as delivered on the WebSocket,
    /// zeroizing them from RAM without deleting newer bytes if any prefix was evicted.
    pub fn ack_outbound_bytes(&self, my_gen: u64, peeked_head: u64, count: usize) -> bool {
        let ok = if let Ok(mut state) = self.state.lock() {
            if state.terminated || !state.attached || state.attach_gen != my_gen {
                false
            } else {
                let already_evicted = state.pending_buf.head_offset().saturating_sub(peeked_head);
                let remaining = usize::try_from(already_evicted)
                    .map_or(0, |evicted| count.saturating_sub(evicted));
                state.pending_buf.consume_front(remaining);
                true
            }
        } else {
            false
        };
        if ok {
            self.space_notify.notify_one();
        }
        ok
    }

    /// Permanently invalidates any pre-rotation resume token once the attached client proves
    /// `SessionToken` receipt via encrypted `PtyFrame::Keepalive` on `my_gen`.
    pub fn confirm_token_delivery(&self, my_gen: u64) {
        if let Ok(mut state) = self.state.lock()
            && state.attach_gen == my_gen
        {
            state.clear_prev_token();
        }
    }

    pub(crate) fn verify_and_rotate_token(
        &self,
        incoming_hash: &[u8; 32],
        next_hash: &[u8; 32],
    ) -> Option<(u64, oneshot::Receiver<()>)> {
        let Ok(mut state) = self.state.lock() else {
            return None;
        };
        let now = Instant::now();
        if state.prev_token_expires_at.is_some_and(|exp| now >= exp) {
            state.clear_prev_token();
        }
        if state.handoff_expires_at.is_some_and(|exp| now >= exp) {
            state.clear_handoff_token();
        }
        let cur_matches = bool::from(incoming_hash.ct_eq(&state.resume_token_hash));
        let prev_matches = state
            .prev_token_hash
            .as_ref()
            .is_some_and(|prev| bool::from(incoming_hash.ct_eq(prev)));
        let handoff_matches = state
            .handoff_token_hash
            .as_ref()
            .is_some_and(|h| bool::from(incoming_hash.ct_eq(h)));
        if state.terminated
            || state.exited_code.is_some()
            || (!cur_matches && !prev_matches && !handoff_matches)
        {
            return None;
        }
        state.clear_prev_token();
        state.clear_handoff_token();
        if cur_matches {
            state.prev_token_hash = Some(*incoming_hash);
            state.prev_token_expires_at = Some(now + PREV_TOKEN_TTL);
        }
        state.resume_token_hash = *next_hash;
        if let Some(handle) = state.grace_abort.take() {
            handle.abort();
        }
        if let Some(prev_cancel) = state.cancel_tx.take() {
            let _ = prev_cancel.send(());
        }
        let (cancel_tx, cancel_rx) = oneshot::channel();
        state.attach_gen = state.attach_gen.saturating_add(1);
        state.attached = true;
        state.cancel_tx = Some(cancel_tx);
        Some((state.attach_gen, cancel_rx))
    }

    pub(crate) fn terminate_now(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.terminated = true;
            state.attached = false;
            if let Some(tx) = state.cancel_tx.take() {
                let _ = tx.send(());
            }
            if let Some(handle) = state.grace_abort.take() {
                handle.abort();
            }
            state.pending_buf.clear_and_zeroize();
            state.resume_token_hash.zeroize();
            state.clear_prev_token();
            state.clear_handoff_token();
        }
        if let Ok(mut tx) = self.stdin_tx.lock() {
            tx.take();
        }
        self.output_notify.notify_waiters();
        self.space_notify.notify_waiters();
        let taken_pty = self.pty.lock().ok().and_then(|mut g| g.take());
        if let Some(mut pty) = taken_pty {
            pty.terminate();
        }
        if let Ok(mut g) = self.permit.lock() {
            g.take();
        }
    }
}

pub(crate) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
