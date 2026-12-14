//! Per-session RAM-only zeroizing fixed-capacity ring buffer and output pump for Private Shell.
//!
//! Security & privacy invariants:
//! - Strictly RAM-only fixed-capacity circular buffer (`MAX_DETACHED_BUFFER_BYTES = 256 KiB`)
//!   that NEVER reallocates, preventing unzeroized heap remnants in allocator freelists.
//! - All buffered stdout bytes, outbound chunks, and resume token hashes are `zeroize()`d on
//!   eviction, consumption, termination, and drop.
//! - Pre-rotation fallback token (`prev_token_hash`) is strictly single-use and expires after
//!   `PREV_TOKEN_TTL` (15 s) or upon explicit client `Keepalive` confirmation.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq as _;
use tokio::sync::{Notify, OwnedSemaphorePermit, mpsc, oneshot};
use zeroize::{Zeroize, Zeroizing};

use crate::pty_session::{PtyOutputEvent, PtySession};

/// Maximum RAM-only buffered stdout bytes retained while a PTY is detached (256 KiB).
pub const MAX_DETACHED_BUFFER_BYTES: usize = 256 * 1024;
/// Backpressure threshold while an attached WebSocket is actively consuming output.
const ATTACHED_BACKPRESSURE_BYTES: usize = 128 * 1024;
/// Maximum plaintext bytes per outbound `PtyFrame::Data` chunk (well under 64 KiB frame cap).
const REPLAY_CHUNK_BYTES: usize = 32 * 1024;
/// Maximum window during which a pre-rotation resume token may be retried once if the rotated
/// `SessionToken` frame was lost in transit before the client acknowledged it.
const PREV_TOKEN_TTL: Duration = Duration::from_secs(15);

/// Next outbound item available for an attached WebSocket writer.
pub enum NextOutbound {
    Data { head_offset: u64, bytes: Vec<u8> },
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

/// Fixed-capacity circular byte buffer that never reallocates and zeroizes on every pop/evict/drop.
pub(crate) struct ZeroizingRingBuffer {
    buf: Box<[u8]>,
    head: usize,
    len: usize,
    head_offset: u64,
}

impl ZeroizingRingBuffer {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            buf: vec![0u8; cap].into_boxed_slice(),
            head: 0,
            len: 0,
            head_offset: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn head_offset(&self) -> u64 {
        self.head_offset
    }

    pub(crate) fn push(&mut self, data: &[u8]) {
        let cap = self.buf.len();
        if data.is_empty() || cap == 0 {
            return;
        }
        if data.len() >= cap {
            let skipped = (self.len as u64).saturating_add((data.len() - cap) as u64);
            self.buf.zeroize();
            self.head = 0;
            self.len = cap;
            self.head_offset = self.head_offset.saturating_add(skipped);
            self.buf.copy_from_slice(&data[data.len() - cap..]);
            return;
        }
        let overflow = self.len.saturating_add(data.len()).saturating_sub(cap);
        if overflow > 0 {
            self.consume_front(overflow);
        }
        let tail = (self.head + self.len) % cap;
        let first = (cap - tail).min(data.len());
        self.buf[tail..tail + first].copy_from_slice(&data[..first]);
        let rest = data.len() - first;
        if rest > 0 {
            self.buf[..rest].copy_from_slice(&data[first..]);
        }
        self.len += data.len();
    }

    pub(crate) fn peek_chunk(&self, max_len: usize) -> (u64, Vec<u8>) {
        let cap = self.buf.len();
        let count = self.len.min(max_len);
        let mut out = Vec::with_capacity(count);
        if count > 0 && cap > 0 {
            let first = (cap - self.head).min(count);
            out.extend_from_slice(&self.buf[self.head..self.head + first]);
            let rest = count - first;
            if rest > 0 {
                out.extend_from_slice(&self.buf[..rest]);
            }
        }
        (self.head_offset, out)
    }

    pub(crate) fn consume_front(&mut self, n: usize) {
        let cap = self.buf.len();
        let actual = n.min(self.len);
        if actual == 0 || cap == 0 {
            return;
        }
        let first = (cap - self.head).min(actual);
        self.buf[self.head..self.head + first].zeroize();
        let rest = actual - first;
        if rest > 0 {
            self.buf[..rest].zeroize();
        }
        self.head = (self.head + actual) % cap;
        self.len -= actual;
        self.head_offset = self.head_offset.saturating_add(actual as u64);
    }

    pub(crate) fn clear_and_zeroize(&mut self) {
        self.head_offset = self.head_offset.saturating_add(self.len as u64);
        self.buf.zeroize();
        self.head = 0;
        self.len = 0;
    }
}

impl Drop for ZeroizingRingBuffer {
    fn drop(&mut self) {
        self.clear_and_zeroize();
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
    pub(crate) terminated: bool,
}

impl SessionAttachmentState {
    fn clear_prev_token(&mut self) {
        if let Some(mut prev) = self.prev_token_hash.take() {
            prev.zeroize();
        }
        self.prev_token_expires_at = None;
    }
}

impl Drop for SessionAttachmentState {
    fn drop(&mut self) {
        self.resume_token_hash.zeroize();
        self.clear_prev_token();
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
    ) -> Self {
        let shell_label = pty.shell_label().to_owned();
        let cwd_display = pty.cwd_display();
        let stdin_tx = pty.stdin_sender();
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
                terminated: false,
            }),
            output_notify: Notify::new(),
            space_notify: Notify::new(),
            permit: Mutex::new(Some(permit)),
        }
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

    /// Waits until the next outbound stdout chunk, exit notification, or supersession/termination
    /// for attachment generation `my_gen`.
    pub async fn wait_for_outbound(&self, my_gen: u64) -> NextOutbound {
        loop {
            let notified = self.output_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.peek_next_outbound(my_gen) {
                Some(item) => return item,
                None => notified.await,
            }
        }
    }

    fn peek_next_outbound(&self, my_gen: u64) -> Option<NextOutbound> {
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
        let cur_matches = bool::from(incoming_hash.ct_eq(&state.resume_token_hash));
        let prev_matches = state
            .prev_token_hash
            .as_ref()
            .is_some_and(|prev| bool::from(incoming_hash.ct_eq(prev)));
        if state.terminated || (!cur_matches && !prev_matches) {
            return None;
        }
        state.clear_prev_token();
        if cur_matches {
            // Retain the just-rotated token once for a short bounded delivery window in case the
            // new `SessionToken` frame is lost in transit; consuming via `prev_matches` leaves it
            // cleared so fallback retries are strictly single-use.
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

pub(crate) async fn run_session_output_pump(
    managed: Arc<ManagedPtySession>,
    mut raw_out_rx: mpsc::Receiver<PtyOutputEvent>,
) {
    while let Some(mut event) = raw_out_rx.recv().await {
        match &mut event {
            PtyOutputEvent::Data(bytes) => {
                if !push_bytes_with_backpressure(&managed, bytes).await {
                    bytes.zeroize();
                    break;
                }
                bytes.zeroize();
            }
            PtyOutputEvent::Exited(code) => {
                let code = *code;
                if let Ok(mut state) = managed.state.lock() {
                    if state.terminated {
                        break;
                    }
                    state.exited_code = Some(code);
                }
                managed.output_notify.notify_one();
                return;
            }
        }
    }
    if let Ok(mut state) = managed.state.lock()
        && !state.terminated
        && state.exited_code.is_none()
    {
        state.exited_code = Some(-1);
        drop(state);
        managed.output_notify.notify_one();
    }
}

async fn push_bytes_with_backpressure(managed: &ManagedPtySession, bytes: &[u8]) -> bool {
    loop {
        let notified = managed.space_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let wait_needed = {
            let Ok(mut state) = managed.state.lock() else {
                return false;
            };
            if state.terminated {
                return false;
            }
            if state.attached && state.pending_buf.len() >= ATTACHED_BACKPRESSURE_BYTES {
                true
            } else {
                state.pending_buf.push(bytes);
                false
            }
        };
        if !wait_needed {
            managed.output_notify.notify_one();
            return true;
        }
        notified.await;
    }
}
