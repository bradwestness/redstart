//! Bounded automatic reconnection supervisor for `RedstartPtyClient`.
//!
//! When an established Private Shell WebSocket drops unexpectedly (Wi-Fi/5G switch, screen lock,
//! proxy hiccup) and the server issued an encrypted `SessionToken`, this supervisor preserves the
//! local VT100 screen buffer and reconnects with a fresh ephemeral P-256 ECDH keypair and
//! single-use rotating resume token until re-attached, expired, or explicitly closed.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::StreamExt;
use redstart_protocol::{
    MAX_PTY_WIRE_FRAME_BYTES, PtyCipherState, has_url_userinfo, is_secure_pty_url,
};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, Request};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use zeroize::Zeroize;

use super::pty_transport::{
    IoExit, PTY_CONNECT_TIMEOUT, PtyIoContext, perform_client_handshake, run_pty_io_task,
};
use super::{ActivePtyConnection, PTY_OUTBOUND_CHANNEL_CAPACITY, PtyEventListener, PtyOutbound};
use crate::pty_screen::PtyParserState;
use crate::{MAX_FFI_ERROR_CHARS, RedstartError, truncate_chars};

const MAX_PTY_WS_MESSAGE_BYTES: usize = MAX_PTY_WIRE_FRAME_BYTES + 1024;

pub(super) async fn open_pty_websocket(
    request: Request<()>,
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

pub(super) fn build_pty_ws_request(
    url: &str,
    token: Option<&str>,
) -> Result<Request<()>, RedstartError> {
    let trimmed = url.trim();
    if !is_secure_pty_url(trimmed) {
        return Err(RedstartError::InvalidUrl {
            reason: "Private Shell requires encrypted wss:// or loopback ws://".to_owned(),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("wss://") && !lower.starts_with("ws://") {
        return Err(RedstartError::InvalidUrl {
            reason: "PTY URL must use ws:// (loopback) or wss://".to_owned(),
        });
    }
    if has_url_userinfo(trimmed) {
        return Err(RedstartError::InvalidUrl {
            reason: "URL must not contain embedded userinfo (@)".to_owned(),
        });
    }
    let mut request = trimmed
        .into_client_request()
        .map_err(|err| RedstartError::InvalidUrl {
            reason: err.to_string(),
        })?;
    if let Some(tok) = token.filter(|t| !t.is_empty()) {
        let header_val = HeaderValue::from_str(&format!("Bearer {tok}")).map_err(|err| {
            RedstartError::InvalidUrl {
                reason: format!("invalid token header: {err}"),
            }
        })?;
        request.headers_mut().insert("Authorization", header_val);
    }
    Ok(request)
}

const DEFAULT_RECONNECT_GRACE: Duration = Duration::from_secs(600);
const MIN_RECONNECT_GRACE: Duration = Duration::from_secs(10);
const MAX_RECONNECT_GRACE: Duration = Duration::from_mins(15);
const RECONNECT_GRACE_SLACK: Duration = Duration::from_secs(15);
const RECONNECT_BACKOFF_MS: &[u64] = &[300, 1_000, 2_000, 4_000, 8_000, 10_000];

pub(super) enum PtyHandshakeError {
    SessionExpired(String),
    Transient(String),
}

impl PtyHandshakeError {
    pub(super) fn into_redstart_error(self) -> RedstartError {
        let reason = match self {
            Self::SessionExpired(msg) | Self::Transient(msg) => msg,
        };
        RedstartError::ConnectionFailed { reason }
    }
}

pub(super) struct HandshakeTarget {
    pub(super) cwd: Option<String>,
    pub(super) label: Option<String>,
    pub(super) persistent: bool,
    pub(super) resume: Option<(String, String)>,
}

pub(super) struct CompletedHandshake {
    pub(super) cipher: PtyCipherState,
    pub(super) shell: String,
    pub(super) cwd: String,
    pub(super) fingerprint: String,
    pub(super) resumed: bool,
    pub(super) grace_secs: Option<u64>,
    pub(super) session_id: Option<String>,
    pub(super) label: Option<String>,
    pub(super) persistent: bool,
}

pub(super) struct ResumeCreds {
    pub(super) session_id: String,
    pub(super) resume_token: String,
}

impl Drop for ResumeCreds {
    fn drop(&mut self) {
        self.session_id.zeroize();
        self.resume_token.zeroize();
    }
}

pub(super) struct ReconnectSupervisorConfig {
    pub(super) url: String,
    pub(super) token: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) my_epoch: u64,
    pub(super) epoch: Arc<AtomicU64>,
    pub(super) conn: Arc<StdMutex<Option<ActivePtyConnection>>>,
    pub(super) parser: Arc<StdMutex<PtyParserState>>,
    pub(super) resume_creds: Arc<StdMutex<Option<ResumeCreds>>>,
    pub(super) reconnect_wake: Arc<Notify>,
    pub(super) listener: Arc<dyn PtyEventListener>,
    pub(super) closed_notified: Arc<AtomicBool>,
    pub(super) lifecycle_mu: Arc<StdMutex<()>>,
    pub(super) grace_window: Duration,
}

pub(super) fn compute_grace_window(grace_secs: Option<u64>) -> Duration {
    match grace_secs {
        Some(secs) => Duration::from_secs(secs)
            .saturating_add(RECONNECT_GRACE_SLACK)
            .clamp(MIN_RECONNECT_GRACE, MAX_RECONNECT_GRACE),
        None => DEFAULT_RECONNECT_GRACE,
    }
}

pub(super) fn backoff_for_attempt(attempt: u32) -> Duration {
    let idx = usize::try_from(attempt.saturating_sub(1))
        .unwrap_or(RECONNECT_BACKOFF_MS.len() - 1)
        .min(RECONNECT_BACKOFF_MS.len() - 1);
    Duration::from_millis(RECONNECT_BACKOFF_MS[idx])
}

pub(super) async fn run_supervised_pty_session<Tx, Rx, E>(
    start_rx: oneshot::Receiver<()>,
    ws_tx: Tx,
    ws_rx: Rx,
    outbound_rx: mpsc::Receiver<PtyOutbound>,
    cipher: PtyCipherState,
    cfg: ReconnectSupervisorConfig,
) where
    Tx: futures_util::Sink<Message, Error = E> + Unpin,
    Rx: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    E: std::fmt::Display,
{
    if start_rx.await.is_err() {
        return;
    }

    let io_ctx = cfg.make_io_context();
    let initial_exit = run_pty_io_task(ws_tx, ws_rx, outbound_rx, cipher, &io_ctx).await;

    let mut drop_reason = match initial_exit {
        IoExit::CleanExit => {
            cfg.finish_closed(None);
            return;
        }
        IoExit::FatalProtocolError(msg) => {
            cfg.finish_closed(Some(msg));
            return;
        }
        IoExit::TransportDrop(reason) => reason,
    };

    loop {
        if !cfg.is_current_epoch() {
            return;
        }
        cfg.clear_active_outbound();

        if !cfg.has_resume_creds() {
            cfg.finish_closed(drop_reason);
            return;
        }

        let Some((new_ws_tx, new_ws_rx, new_outbound_rx, new_cipher)) = attempt_reconnect_loop(
            &cfg,
            drop_reason.unwrap_or_else(|| "Connection interrupted".to_owned()),
        )
        .await
        else {
            return;
        };

        let next_exit =
            run_pty_io_task(new_ws_tx, new_ws_rx, new_outbound_rx, new_cipher, &io_ctx).await;
        match next_exit {
            IoExit::CleanExit => {
                cfg.finish_closed(None);
                return;
            }
            IoExit::FatalProtocolError(msg) => {
                cfg.finish_closed(Some(msg));
                return;
            }
            IoExit::TransportDrop(reason) => {
                drop_reason = reason;
            }
        }
    }
}

type ReconnectedStream = (
    futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Message,
    >,
    futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
    mpsc::Receiver<PtyOutbound>,
    PtyCipherState,
);

async fn attempt_reconnect_loop(
    cfg: &ReconnectSupervisorConfig,
    initial_reason: String,
) -> Option<ReconnectedStream> {
    let deadline = Instant::now() + cfg.grace_window;
    let mut attempt: u32 = 0;
    let mut last_reason = initial_reason;

    loop {
        if !cfg.is_current_epoch() {
            return None;
        }
        attempt = attempt.saturating_add(1);
        cfg.notify_reconnecting(attempt, &last_reason);

        let delay = backoff_for_attempt(attempt);
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = cfg.reconnect_wake.notified() => {}
        }

        if !cfg.is_current_epoch() {
            return None;
        }

        let Some((sid, tok)) = cfg.clone_resume_creds() else {
            cfg.finish_closed(Some(last_reason));
            return None;
        };

        match try_resume_once(cfg, sid, tok).await {
            ResumeStep::Connected(stream) => return Some(*stream),
            ResumeStep::Aborted => return None,
            ResumeStep::Fatal(msg) => {
                cfg.finish_closed(Some(msg));
                return None;
            }
            ResumeStep::Retry(msg) => {
                last_reason = msg;
                if Instant::now() >= deadline {
                    cfg.finish_closed(Some(format!(
                        "Private Shell reconnect timed out: {last_reason}"
                    )));
                    return None;
                }
            }
        }
    }
}

enum ResumeStep {
    Connected(Box<ReconnectedStream>),
    Retry(String),
    Fatal(String),
    Aborted,
}

async fn try_resume_once(cfg: &ReconnectSupervisorConfig, sid: String, tok: String) -> ResumeStep {
    let (cols, rows) = cfg
        .parser
        .lock()
        .map_or((80, 24), |guard| guard.dimensions());
    let request = match build_pty_ws_request(&cfg.url, cfg.token.as_deref()) {
        Ok(req) => req,
        Err(err) => return ResumeStep::Fatal(err.to_string()),
    };
    let mut ws_stream = match open_pty_websocket(request).await {
        Ok(stream) => stream,
        Err(err) => return ResumeStep::Retry(err.to_string()),
    };
    if !cfg.is_current_epoch() {
        return ResumeStep::Aborted;
    }
    let handshake = match perform_client_handshake(
        &mut ws_stream,
        cols,
        rows,
        HandshakeTarget {
            cwd: cfg.cwd.clone(),
            label: None,
            persistent: false,
            resume: Some((sid, tok)),
        },
    )
    .await
    {
        Ok(h) => h,
        Err(PtyHandshakeError::SessionExpired(msg)) => return ResumeStep::Fatal(msg),
        Err(PtyHandshakeError::Transient(msg)) => return ResumeStep::Retry(msg),
    };
    if !cfg.is_current_epoch() {
        return ResumeStep::Aborted;
    }
    if !handshake.resumed
        && let Ok(mut guard) = cfg.parser.lock()
        && cfg.is_current_epoch()
    {
        guard.clear();
    }

    let (ws_tx, ws_rx) = ws_stream.split();
    let (outbound_tx, outbound_rx) = mpsc::channel::<PtyOutbound>(PTY_OUTBOUND_CHANNEL_CAPACITY);
    let catchup_tx = outbound_tx.clone();
    if !cfg.install_active_outbound(outbound_tx) {
        return ResumeStep::Aborted;
    }
    let (cur_cols, cur_rows) = cfg
        .parser
        .lock()
        .map_or((cols, rows), |guard| guard.dimensions());
    if (cur_cols, cur_rows) != (cols, rows) {
        let _ = catchup_tx.try_send(PtyOutbound::Resize {
            cols: cur_cols,
            rows: cur_rows,
        });
    }
    if !cfg.notify_connected(&handshake) {
        return ResumeStep::Aborted;
    }
    ResumeStep::Connected(Box::new((ws_tx, ws_rx, outbound_rx, handshake.cipher)))
}

impl ReconnectSupervisorConfig {
    fn is_current_epoch(&self) -> bool {
        self.epoch.load(Ordering::SeqCst) == self.my_epoch
    }

    fn make_io_context(&self) -> PtyIoContext {
        PtyIoContext {
            my_epoch: self.my_epoch,
            epoch: Arc::clone(&self.epoch),
            parser: Arc::clone(&self.parser),
            resume_creds: Arc::clone(&self.resume_creds),
            listener: Arc::clone(&self.listener),
        }
    }

    fn has_resume_creds(&self) -> bool {
        self.resume_creds.lock().is_ok_and(|g| g.is_some())
    }

    fn clone_resume_creds(&self) -> Option<(String, String)> {
        self.resume_creds.lock().ok().and_then(|g| {
            g.as_ref()
                .map(|c| (c.session_id.clone(), c.resume_token.clone()))
        })
    }

    fn clear_active_outbound(&self) {
        if let Ok(mut guard) = self.conn.lock()
            && let Some(active) = guard.as_mut()
            && active.epoch == self.my_epoch
        {
            active.outbound_tx = None;
        }
    }

    fn install_active_outbound(&self, tx: mpsc::Sender<PtyOutbound>) -> bool {
        if let Ok(mut guard) = self.conn.lock()
            && self.is_current_epoch()
            && let Some(active) = guard.as_mut()
            && active.epoch == self.my_epoch
        {
            active.outbound_tx = Some(tx);
            return true;
        }
        false
    }

    fn notify_reconnecting(&self, attempt: u32, reason: &str) {
        let _lifecycle = self.lifecycle_mu.lock();
        if self.is_current_epoch() && !self.closed_notified.load(Ordering::SeqCst) {
            self.listener
                .on_reconnecting(attempt, truncate_chars(reason, MAX_FFI_ERROR_CHARS));
        }
    }

    fn notify_connected(&self, hs: &CompletedHandshake) -> bool {
        let _lifecycle = self.lifecycle_mu.lock();
        if self.is_current_epoch() && !self.closed_notified.load(Ordering::SeqCst) {
            self.listener
                .on_connected(hs.shell.clone(), hs.cwd.clone(), hs.fingerprint.clone());
            if let Some(ref sid) = hs.session_id {
                self.listener.on_tab_attached(
                    sid.clone(),
                    hs.label.clone().unwrap_or_else(|| hs.shell.clone()),
                    hs.persistent,
                );
            }
            true
        } else {
            false
        }
    }

    fn finish_closed(&self, terminal_error: Option<String>) {
        if let Ok(mut creds) = self.resume_creds.lock() {
            creds.take();
        }
        let _lifecycle = self.lifecycle_mu.lock();
        if self.is_current_epoch() {
            if let Ok(mut guard) = self.conn.lock()
                && guard.as_ref().is_some_and(|c| c.epoch == self.my_epoch)
            {
                guard.take();
            }
            if let Some(msg) = terminal_error {
                self.listener
                    .on_error(truncate_chars(&msg, MAX_FFI_ERROR_CHARS));
            }
            if !self.closed_notified.swap(true, Ordering::SeqCst) {
                self.listener.on_closed();
            }
        }
    }
}
