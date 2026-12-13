//! End-to-end encrypted, agent-blind PTY WebSocket client exported across `UniFFI`.

#[path = "pty_input.rs"]
mod pty_input;
#[path = "pty_transport.rs"]
mod pty_transport;

pub use self::pty_input::*;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use futures_util::StreamExt;
use redstart_protocol::{
    MAX_PTY_WIRE_FRAME_BYTES, clamp_pty_dimensions, is_secure_pty_url, sanitize_terminal_command,
};
use reqwest::Url;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use zeroize::{Zeroize, Zeroizing};

use self::pty_transport::{
    PTY_CONNECT_TIMEOUT, PtyIoContext, build_pty_ws_request, perform_client_handshake,
    run_pty_io_task,
};
use crate::pty_screen::{PtyParserState, PtyScreenSnapshot};
use crate::{MAX_FFI_ERROR_CHARS, RedstartError, ensure_rustls_provider, truncate_chars};

const MAX_PTY_INPUT_CHUNK_BYTES: usize = 32 * 1024;
const MAX_PTY_WS_MESSAGE_BYTES: usize = MAX_PTY_WIRE_FRAME_BYTES + 1024;
const PTY_OUTBOUND_CHANNEL_CAPACITY: usize = 128;

/// Callback implemented by Kotlin/iOS clients to observe live encrypted PTY session events.
#[uniffi::export(callback_interface)]
pub trait PtyEventListener: Send + Sync {
    fn on_connected(&self, shell: String, cwd: String, fingerprint: String);
    fn on_screen_updated(&self, snapshot: PtyScreenSnapshot);
    fn on_foreground_process_changed(&self, process: Option<String>);
    fn on_exited(&self, exit_code: i32);
    fn on_error(&self, message: String);
    fn on_closed(&self);
}

/// Returns `true` when `url` satisfies the Private Shell secure-transport requirement
/// (`wss://`/`https://` or local loopback).
#[uniffi::export]
#[must_use]
pub fn core_is_secure_pty_url(url: &str) -> bool {
    is_secure_pty_url(url)
}

/// Sanitizes an agent-suggested terminal command for one-way human review.
#[uniffi::export]
#[must_use]
pub fn core_sanitize_terminal_command(raw: &str) -> Option<String> {
    sanitize_terminal_command(raw)
}

/// Derives the `/ws/pty` or `/acp/ws/pty` WebSocket endpoint from an ACP or host URL,
/// stripping any query string or fragment.
#[uniffi::export]
#[must_use]
pub fn core_resolve_pty_ws_url(acp_ws_url: &str) -> String {
    let trimmed = acp_ws_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return String::new();
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return String::new();
    };
    let ws_scheme = match parsed.scheme() {
        "wss" | "https" => "wss",
        "ws" | "http" => "ws",
        _ => return String::new(),
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return String::new();
    }
    let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
        return String::new();
    };
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };

    let cur_path = parsed.path().trim_end_matches('/');
    let pty_path = if cur_path.ends_with("/ws/pty") {
        cur_path.to_owned()
    } else if cur_path.ends_with("/acp") {
        format!("{cur_path}/ws/pty")
    } else if let Some(acp_prefix) = split_acp_agent_prefix(cur_path) {
        format!("{acp_prefix}/ws/pty")
    } else if let Some(stripped) = cur_path.strip_suffix("/ws") {
        format!("{stripped}/ws/pty")
    } else {
        format!("{cur_path}/ws/pty")
    };

    format!("{ws_scheme}://{authority}{pty_path}")
}

fn split_acp_agent_prefix(cur_path: &str) -> Option<&str> {
    let idx = cur_path.rfind("/acp/")?;
    let after = &cur_path[idx + 5..];
    if after.is_empty() || after.contains('/') {
        return None;
    }
    Some(&cur_path[..idx + 4])
}

enum PtyOutbound {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

impl Drop for PtyOutbound {
    fn drop(&mut self) {
        if let Self::Data(bytes) = self {
            bytes.zeroize();
        }
    }
}

struct ActivePtyConnection {
    epoch: u64,
    outbound_tx: mpsc::Sender<PtyOutbound>,
    closed_notified: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

/// Stateful end-to-end encrypted PTY WebSocket client with pure-Rust VT100 emulation.
#[derive(uniffi::Object)]
pub struct RedstartPtyClient {
    url: String,
    token: Option<String>,
    cwd: Option<String>,
    listener: Arc<dyn PtyEventListener>,
    parser: Arc<StdMutex<PtyParserState>>,
    epoch: Arc<AtomicU64>,
    conn: Arc<StdMutex<Option<ActivePtyConnection>>>,
    lifecycle_mu: Arc<StdMutex<()>>,
}

impl Drop for RedstartPtyClient {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.conn.lock()
            && let Some(active) = guard.take()
        {
            active.task.abort();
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
            epoch: Arc::new(AtomicU64::new(0)),
            conn: Arc::new(StdMutex::new(None)),
            lifecycle_mu: Arc::new(StdMutex::new(())),
        })
    }

    /// Connects to `/ws/pty`, completes the ephemeral ECDH handshake, and starts encrypted I/O.
    pub async fn connect(&self) -> Result<(), RedstartError> {
        let request = build_pty_ws_request(&self.url, self.token.as_deref())?;
        ensure_rustls_provider();

        let my_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.abort_prior_connection(my_epoch);

        let mut ws_stream = open_pty_websocket(request).await?;

        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        let (cols, rows) = self
            .parser
            .lock()
            .map_or((80, 24), |guard| guard.dimensions());
        let handshake =
            perform_client_handshake(&mut ws_stream, cols, rows, self.cwd.clone()).await?;

        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        self.clear_parser();

        let (ws_tx, ws_rx) = ws_stream.split();
        let (outbound_tx, outbound_rx) =
            mpsc::channel::<PtyOutbound>(PTY_OUTBOUND_CHANNEL_CAPACITY);
        let (start_tx, start_rx) = oneshot::channel::<()>();
        let closed_notified = Arc::new(AtomicBool::new(false));

        let loop_ctx = PtyIoContext {
            my_epoch,
            epoch: Arc::clone(&self.epoch),
            conn: Arc::clone(&self.conn),
            parser: Arc::clone(&self.parser),
            listener: Arc::clone(&self.listener),
            closed_notified: Arc::clone(&closed_notified),
            lifecycle_mu: Arc::clone(&self.lifecycle_mu),
        };
        let task = tokio::spawn(run_pty_io_task(
            start_rx,
            ws_tx,
            ws_rx,
            outbound_rx,
            handshake.cipher,
            loop_ctx,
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
                outbound_tx,
                closed_notified,
                task,
            });
        }

        let (cur_cols, cur_rows) = self
            .parser
            .lock()
            .map_or((cols, rows), |guard| guard.dimensions());
        if (cur_cols, cur_rows) != (cols, rows) {
            let _ = catchup_tx.try_send(PtyOutbound::Resize {
                cols: cur_cols,
                rows: cur_rows,
            });
        }

        if !self.notify_connected(
            my_epoch,
            &closed_flag,
            handshake.shell,
            handshake.cwd,
            handshake.fingerprint,
        ) {
            return Err(RedstartError::NotConnected);
        }
        let _ = start_tx.send(());
        Ok(())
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
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let prev = self.conn.lock().ok().and_then(|mut guard| guard.take());
        if let Some(active) = &prev {
            active.task.abort();
        }

        self.clear_parser();
        if let Some(active) = prev {
            let _lifecycle = self.lifecycle_mu.lock();
            if !active.closed_notified.swap(true, Ordering::SeqCst) {
                self.listener.on_closed();
            }
        }
    }
}

impl RedstartPtyClient {
    /// Rust-side alias for [`Self::disconnect`].
    pub fn close(&self) {
        self.disconnect();
    }

    fn active_outbound_tx(&self) -> Result<mpsc::Sender<PtyOutbound>, RedstartError> {
        let guard = self.conn.lock().map_err(|_| RedstartError::NotConnected)?;
        guard
            .as_ref()
            .map(|c| c.outbound_tx.clone())
            .ok_or(RedstartError::NotConnected)
    }

    fn abort_prior_connection(&self, my_epoch: u64) {
        let prev = self.conn.lock().ok().and_then(|mut guard| {
            if guard.as_ref().is_some_and(|c| c.epoch < my_epoch) {
                guard.take()
            } else {
                None
            }
        });
        if let Some(active) = prev {
            active.task.abort();
        }
    }

    fn notify_connected(
        &self,
        my_epoch: u64,
        closed_flag: &AtomicBool,
        shell: String,
        cwd: String,
        fingerprint: String,
    ) -> bool {
        let _lifecycle = self.lifecycle_mu.lock();
        if self.epoch.load(Ordering::SeqCst) == my_epoch && !closed_flag.load(Ordering::SeqCst) {
            self.listener.on_connected(shell, cwd, fingerprint);
            true
        } else {
            false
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

async fn open_pty_websocket(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    RedstartError,
> {
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(MAX_PTY_WS_MESSAGE_BYTES);
    ws_config.max_frame_size = Some(MAX_PTY_WS_MESSAGE_BYTES);

    match tokio::time::timeout(
        PTY_CONNECT_TIMEOUT,
        connect_async_with_config(request, Some(ws_config), false),
    )
    .await
    {
        Ok(Ok((ws_stream, _))) => Ok(ws_stream),
        Ok(Err(err)) => Err(RedstartError::ConnectionFailed {
            reason: truncate_chars(&err.to_string(), MAX_FFI_ERROR_CHARS),
        }),
        Err(_) => Err(RedstartError::ConnectionFailed {
            reason: format!(
                "PTY connection timed out after {} seconds",
                PTY_CONNECT_TIMEOUT.as_secs()
            ),
        }),
    }
}

fn empty_snapshot() -> PtyScreenSnapshot {
    PtyParserState::new(80, 24).snapshot()
}
