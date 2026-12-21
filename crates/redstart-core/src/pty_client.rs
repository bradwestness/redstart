//! End-to-end encrypted, agent-blind PTY WebSocket client exported across `UniFFI`.

#[path = "pty_input.rs"]
mod pty_input;
#[path = "pty_reconnect.rs"]
mod pty_reconnect;
#[path = "pty_transport.rs"]
mod pty_transport;

pub use self::pty_input::*;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::StreamExt;
use redstart_protocol::clamp_pty_dimensions;
use tokio::sync::{Notify, mpsc, oneshot};
use zeroize::{Zeroize, Zeroizing};

use self::pty_reconnect::{
    CompletedHandshake, HandshakeTarget, PtyHandshakeError, ReconnectSupervisorConfig, ResumeCreds,
    build_pty_ws_request, compute_grace_window, open_pty_websocket, run_supervised_pty_session,
};
use self::pty_transport::perform_client_handshake;
use crate::pty_screen::{PtyParserState, PtyScreenSnapshot};
use crate::{RedstartError, ensure_rustls_provider};

const MAX_PTY_INPUT_CHUNK_BYTES: usize = 32 * 1024;
pub(super) const PTY_OUTBOUND_CHANNEL_CAPACITY: usize = 128;
const PTY_CLOSE_REAPER_DELAY: Duration = Duration::from_millis(350);

/// Callback implemented by Kotlin/iOS clients to observe live encrypted PTY session events.
#[uniffi::export(callback_interface)]
pub trait PtyEventListener: Send + Sync {
    fn on_connected(&self, shell: String, cwd: String, fingerprint: String);
    fn on_tab_attached(&self, session_id: String, label: String, persistent: bool);
    fn on_reconnecting(&self, attempt: u32, reason: String);
    fn on_screen_updated(&self, snapshot: PtyScreenSnapshot);
    fn on_foreground_process_changed(&self, process: Option<String>);
    fn on_program_status_changed(&self, status: Option<String>, detail: Option<String>);
    fn on_exited(&self, exit_code: i32);
    fn on_error(&self, message: String);
    fn on_closed(&self);
}

pub(super) enum PtyOutbound {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

impl Drop for PtyOutbound {
    fn drop(&mut self) {
        if let Self::Data(bytes) = self {
            bytes.zeroize();
        }
    }
}

pub(super) struct ActivePtyConnection {
    pub(super) epoch: u64,
    pub(super) outbound_tx: Option<mpsc::Sender<PtyOutbound>>,
    resume_creds: Arc<StdMutex<Option<ResumeCreds>>>,
    pub(super) closed_notified: Arc<AtomicBool>,
    runtime_handle: tokio::runtime::Handle,
    pub(super) task: tokio::task::JoinHandle<()>,
}

/// Stateful end-to-end encrypted PTY WebSocket client with pure-Rust VT100 emulation.
#[derive(uniffi::Object)]
pub struct RedstartPtyClient {
    url: String,
    token: Option<String>,
    cwd: Option<String>,
    listener: Arc<dyn PtyEventListener>,
    parser: Arc<StdMutex<PtyParserState>>,
    reconnect_wake: Arc<Notify>,
    epoch: Arc<AtomicU64>,
    conn: Arc<StdMutex<Option<ActivePtyConnection>>>,
    lifecycle_mu: Arc<StdMutex<()>>,
}

impl Drop for RedstartPtyClient {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.reconnect_wake.notify_waiters();
        if let Ok(mut guard) = self.conn.lock()
            && let Some(active) = guard.take()
        {
            graceful_close_connection(active, true);
        }
        self.clear_parser();
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl RedstartPtyClient {
    /// Creates a new E2EE PTY client targeting `url` with initial terminal dimensions.
    #[uniffi::constructor]
    #[must_use]
    pub fn new(
        url: String,
        token: Option<String>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        listener: Box<dyn PtyEventListener>,
    ) -> Arc<Self> {
        Arc::new(Self {
            url,
            token,
            cwd,
            listener: Arc::from(listener),
            parser: Arc::new(StdMutex::new(PtyParserState::new(cols, rows))),
            reconnect_wake: Arc::new(Notify::new()),
            epoch: Arc::new(AtomicU64::new(0)),
            conn: Arc::new(StdMutex::new(None)),
            lifecycle_mu: Arc::new(StdMutex::new(())),
        })
    }

    /// Connects to `/ws/pty`, completes the ephemeral ECDH handshake, and starts encrypted I/O.
    pub async fn connect(&self) -> Result<(), RedstartError> {
        self.connect_tab(None, false, None, None).await
    }

    /// Connects or attaches to a labeled, optionally persistent Private Shell tab (or resumes an
    /// existing tab via `(resume_session_id, resume_token)` from cross-device handoff).
    pub async fn connect_tab(
        &self,
        label: Option<String>,
        persistent: bool,
        resume_session_id: Option<String>,
        resume_token: Option<String>,
    ) -> Result<(), RedstartError> {
        let request = build_pty_ws_request(&self.url, self.token.as_deref())?;
        ensure_rustls_provider();

        let my_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.reconnect_wake.notify_waiters();
        self.abort_prior_connection(my_epoch, false);

        let mut ws_stream = open_pty_websocket(request).await?;
        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        let (cols, rows) = self.parser.lock().map_or((80, 24), |g| g.dimensions());
        let resume = resume_session_id.zip(resume_token);
        let handshake = perform_client_handshake(
            &mut ws_stream,
            cols,
            rows,
            HandshakeTarget {
                cwd: self.cwd.clone(),
                label,
                persistent,
                resume,
            },
        )
        .await
        .map_err(PtyHandshakeError::into_redstart_error)?;

        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }
        self.finish_connect_setup(my_epoch, cols, rows, ws_stream, handshake)
    }

    /// Detaches from the current PTY connection WITHOUT sending `PtyFrame::Close`, allowing a
    /// persistent tab to remain running on the host while switching tabs or hiding the UI.
    pub fn detach(&self) {
        self.teardown_local(false);
    }

    /// Immediately wakes an in-progress reconnect backoff sleep (e.g., when network returns or
    /// the user taps "Retry now" after unlocking their phone).
    pub fn reconnect_now(&self) {
        self.reconnect_wake.notify_one();
    }

    /// Encrypts and sends raw terminal input bytes, chunking payloads larger than 32 KiB.
    pub async fn send_input(&self, data: Vec<u8>) -> Result<(), RedstartError> {
        let data = Zeroizing::new(data);
        let tx = self.active_outbound_tx()?;
        if data.is_empty() {
            return Ok(());
        }
        for chunk in data.chunks(MAX_PTY_INPUT_CHUNK_BYTES) {
            tx.send(PtyOutbound::Data(chunk.to_vec()))
                .await
                .map_err(|_| RedstartError::NotConnected)?;
        }
        Ok(())
    }

    /// Non-blocking enqueue of raw terminal input bytes (chunked to 32 KiB) that also resets any
    /// active scrollback viewport to live bottom. Returns `false` when disconnected or backpressured.
    #[must_use]
    pub fn send_bytes_now(&self, data: Vec<u8>) -> bool {
        let data = Zeroizing::new(data);
        if data.is_empty() {
            return false;
        }
        let Ok(tx) = self.active_outbound_tx() else {
            return false;
        };
        let chunks: Vec<&[u8]> = data.chunks(MAX_PTY_INPUT_CHUNK_BYTES).collect();
        if tx.capacity() < chunks.len() {
            return false;
        }
        for chunk in chunks {
            if tx.try_send(PtyOutbound::Data(chunk.to_vec())).is_err() {
                return false;
            }
        }
        self.reset_scrollback_if_needed();
        true
    }

    /// Encodes typed/pasted text (normalizing line endings and applying `ctrl_armed`) and enqueues
    /// it non-blockingly on the active encrypted PTY channel.
    #[must_use]
    pub fn send_text_now(&self, text: &str, ctrl_armed: bool) -> bool {
        if text.is_empty() {
            return false;
        }
        self.send_bytes_now(core_encode_pty_input(text, ctrl_armed))
    }

    /// Deduplicates and applies a viewport resize immediately (so pre-handshake resizes are caught
    /// up automatically by `connect()`), and enqueues `PtyFrame::Resize` when already connected.
    pub fn update_size_now(&self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        let changed = self.parser.lock().is_ok_and(|mut guard| {
            if guard.dimensions() == (cols, rows) {
                false
            } else {
                guard.set_size(cols, rows);
                true
            }
        });
        if changed && let Ok(tx) = self.active_outbound_tx() {
            let _ = tx.try_send(PtyOutbound::Resize { cols, rows });
        }
    }

    /// Updates local VT100 dimensions and sends an encrypted `PtyFrame::Resize`.
    pub async fn resize(&self, cols: u16, rows: u16) -> Result<(), RedstartError> {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        if let Ok(mut guard) = self.parser.lock() {
            guard.set_size(cols, rows);
        }
        let tx = self.active_outbound_tx()?;
        tx.send(PtyOutbound::Resize { cols, rows })
            .await
            .map_err(|_| RedstartError::NotConnected)
    }

    /// Updates the viewport scrollback offset and returns the resulting screen snapshot.
    #[must_use]
    pub fn set_scrollback(&self, offset: u32) -> PtyScreenSnapshot {
        self.parser.lock().map_or_else(
            |_| empty_snapshot(),
            |mut guard| guard.set_scrollback(offset),
        )
    }

    /// Returns a snapshot of the current terminal screen without modifying scrollback.
    #[must_use]
    pub fn snapshot(&self) -> PtyScreenSnapshot {
        self.parser
            .lock()
            .map_or_else(|_| empty_snapshot(), |guard| guard.snapshot())
    }

    /// Closes the PTY connection, aborts background I/O (zeroizing keys), and clears the screen.
    ///
    /// Named `disconnect` in the `UniFFI` surface because `close` collides with Kotlin's
    /// `AutoCloseable.close()` generated on every `UniFFI` object.
    pub fn disconnect(&self) {
        self.teardown_local(true);
    }
}

impl RedstartPtyClient {
    fn teardown_local(&self, send_explicit_close: bool) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.reconnect_wake.notify_waiters();
        let prev = self.conn.lock().ok().and_then(|mut guard| guard.take());
        let closed_flag = prev
            .as_ref()
            .map(|active| Arc::clone(&active.closed_notified));
        if let Some(active) = prev {
            graceful_close_connection(active, send_explicit_close);
        }
        self.clear_parser();
        if let Some(flag) = closed_flag {
            let _lifecycle = self.lifecycle_mu.lock();
            if !flag.swap(true, Ordering::SeqCst) {
                self.listener.on_closed();
            }
        }
    }

    fn finish_connect_setup(
        &self,
        my_epoch: u64,
        cols: u16,
        rows: u16,
        ws_stream: tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        handshake: CompletedHandshake,
    ) -> Result<(), RedstartError> {
        self.clear_parser();
        let (ws_tx, ws_rx) = ws_stream.split();
        let (outbound_tx, outbound_rx) =
            mpsc::channel::<PtyOutbound>(PTY_OUTBOUND_CHANNEL_CAPACITY);
        let (start_tx, start_rx) = oneshot::channel::<()>();
        let closed_notified = Arc::new(AtomicBool::new(false));
        let conn_resume_creds = Arc::new(StdMutex::new(None));
        let runtime_handle = tokio::runtime::Handle::current();

        let CompletedHandshake {
            cipher,
            shell,
            cwd,
            fingerprint,
            grace_secs,
            session_id,
            label,
            persistent,
            ..
        } = handshake;
        let supervisor_cfg = ReconnectSupervisorConfig {
            url: self.url.clone(),
            token: self.token.clone(),
            cwd: self.cwd.clone(),
            my_epoch,
            epoch: Arc::clone(&self.epoch),
            conn: Arc::clone(&self.conn),
            parser: Arc::clone(&self.parser),
            resume_creds: Arc::clone(&conn_resume_creds),
            reconnect_wake: Arc::clone(&self.reconnect_wake),
            listener: Arc::clone(&self.listener),
            closed_notified: Arc::clone(&closed_notified),
            lifecycle_mu: Arc::clone(&self.lifecycle_mu),
            grace_window: compute_grace_window(grace_secs),
        };
        let task = tokio::spawn(run_supervised_pty_session(
            start_rx,
            ws_tx,
            ws_rx,
            outbound_rx,
            cipher,
            supervisor_cfg,
        ));
        let catchup_tx = outbound_tx.clone();
        let closed_flag = Arc::clone(&closed_notified);
        {
            let Ok(mut guard) = self.conn.lock() else {
                task.abort();
                return Err(RedstartError::ConnectionFailed {
                    reason: "internal PTY connection lock poisoned".to_owned(),
                });
            };
            if self.epoch.load(Ordering::SeqCst) != my_epoch {
                task.abort();
                return Err(RedstartError::NotConnected);
            }
            *guard = Some(ActivePtyConnection {
                epoch: my_epoch,
                outbound_tx: Some(outbound_tx),
                resume_creds: conn_resume_creds,
                closed_notified,
                runtime_handle,
                task,
            });
        }
        let (cur_cols, cur_rows) = self.parser.lock().map_or((cols, rows), |g| g.dimensions());
        if (cur_cols, cur_rows) != (cols, rows) {
            let _ = catchup_tx.try_send(PtyOutbound::Resize {
                cols: cur_cols,
                rows: cur_rows,
            });
        }
        let connected_ok = {
            let _lifecycle = self.lifecycle_mu.lock();
            if self.epoch.load(Ordering::SeqCst) == my_epoch && !closed_flag.load(Ordering::SeqCst)
            {
                self.listener.on_connected(shell.clone(), cwd, fingerprint);
                if let Some(sid) = session_id {
                    self.listener
                        .on_tab_attached(sid, label.unwrap_or(shell), persistent);
                }
                true
            } else {
                false
            }
        };
        if !connected_ok {
            return Err(RedstartError::NotConnected);
        }
        let _ = start_tx.send(());
        Ok(())
    }
    /// Rust-side alias for [`Self::disconnect`].
    pub fn close(&self) {
        self.disconnect();
    }

    fn active_outbound_tx(&self) -> Result<mpsc::Sender<PtyOutbound>, RedstartError> {
        let guard = self.conn.lock().map_err(|_| RedstartError::NotConnected)?;
        guard
            .as_ref()
            .and_then(|c| c.outbound_tx.clone())
            .ok_or(RedstartError::NotConnected)
    }

    fn abort_prior_connection(&self, my_epoch: u64, send_explicit_close: bool) {
        let prev = self.conn.lock().ok().and_then(|mut guard| {
            if guard.as_ref().is_some_and(|c| c.epoch < my_epoch) {
                guard.take()
            } else {
                None
            }
        });
        if let Some(active) = prev {
            graceful_close_connection(active, send_explicit_close);
        }
    }

    fn clear_parser(&self) {
        if let Ok(mut guard) = self.parser.lock() {
            guard.clear();
        }
    }

    fn reset_scrollback_if_needed(&self) {
        let updated = self.parser.lock().ok().and_then(|mut guard| {
            if guard.scrollback_offset() > 0 {
                Some(guard.set_scrollback(0))
            } else {
                None
            }
        });
        if let Some(snap) = updated {
            self.listener.on_screen_updated(snap);
        }
    }
}

fn graceful_close_connection(active: ActivePtyConnection, send_explicit_close: bool) {
    let ActivePtyConnection {
        outbound_tx,
        resume_creds,
        runtime_handle,
        task,
        ..
    } = active;
    if let Ok(mut creds) = resume_creds.lock() {
        creds.take();
    }
    if send_explicit_close
        && let Some(tx) = outbound_tx
        && tx.try_send(PtyOutbound::Close).is_ok()
    {
        runtime_handle.spawn(async move {
            tokio::time::sleep(PTY_CLOSE_REAPER_DELAY).await;
            task.abort();
        });
    } else {
        task.abort();
    }
}

fn empty_snapshot() -> PtyScreenSnapshot {
    PtyParserState::new(80, 24).snapshot()
}
