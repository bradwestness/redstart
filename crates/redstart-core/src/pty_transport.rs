//! Handshake and encrypted WebSocket I/O loop helpers for `RedstartPtyClient`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    PTY_PROTOCOL_VERSION, PtyCipherState, PtyFrame, PtyHandshakeKeypair, PtyRole, PtyServerHello,
    has_url_userinfo, is_secure_pty_url,
};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, Request};
use zeroize::Zeroize;

use super::{ActivePtyConnection, PtyEventListener, PtyOutbound};
use crate::pty_screen::PtyParserState;
use crate::{MAX_FFI_ERROR_CHARS, RedstartError, truncate_chars};

pub(super) const PTY_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const PTY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const PTY_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const PTY_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const PTY_SCREEN_COALESCE_INTERVAL: Duration = Duration::from_millis(16);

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

pub(super) struct CompletedHandshake {
    pub(super) cipher: PtyCipherState,
    pub(super) shell: String,
    pub(super) cwd: String,
    pub(super) fingerprint: String,
}

pub(super) async fn perform_client_handshake<S, E>(
    ws_stream: &mut S,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
) -> Result<CompletedHandshake, RedstartError>
where
    S: futures_util::Sink<Message, Error = E>
        + futures_util::Stream<Item = Result<Message, E>>
        + Unpin,
    E: std::fmt::Display,
{
    let kp = PtyHandshakeKeypair::generate().map_err(|e| RedstartError::ConnectionFailed {
        reason: format!("failed to generate PTY handshake keypair: {e}"),
    })?;
    let hello = kp.build_client_hello(cols, rows, cwd);
    let hello_json =
        serde_json::to_string(&hello).map_err(|e| RedstartError::ConnectionFailed {
            reason: format!("failed to serialize client_hello: {e}"),
        })?;

    send_ws_frame(
        ws_stream,
        Message::Text(hello_json.into()),
        PTY_HANDSHAKE_TIMEOUT,
    )
    .await
    .map_err(|reason| RedstartError::ConnectionFailed { reason })?;

    let server_text = read_server_hello_text(ws_stream).await?;

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&server_text)
        && val.get("type").and_then(serde_json::Value::as_str) == Some("error")
    {
        let msg = val
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("PTY server rejected handshake");
        return Err(RedstartError::ConnectionFailed {
            reason: truncate_chars(msg, MAX_FFI_ERROR_CHARS),
        });
    }

    let server_hello: PtyServerHello =
        serde_json::from_str(&server_text).map_err(|_| RedstartError::ConnectionFailed {
            reason: "malformed server_hello JSON".to_owned(),
        })?;
    if server_hello.msg_type != "server_hello" || server_hello.v != PTY_PROTOCOL_VERSION {
        return Err(RedstartError::ConnectionFailed {
            reason: "unsupported or invalid PTY server_hello".to_owned(),
        });
    }

    let (cipher, fingerprint) = kp
        .finish(PtyRole::Client, &server_hello.pub_key, &server_hello.salt)
        .map_err(|e| RedstartError::ConnectionFailed {
            reason: format!("PTY ECDH handshake failed: {e}"),
        })?;
    if fingerprint != server_hello.fingerprint {
        return Err(RedstartError::ConnectionFailed {
            reason: "PTY handshake fingerprint mismatch".to_owned(),
        });
    }

    Ok(CompletedHandshake {
        cipher,
        shell: server_hello.shell,
        cwd: server_hello.cwd,
        fingerprint,
    })
}

async fn read_server_hello_text<S, E>(ws_stream: &mut S) -> Result<String, RedstartError>
where
    S: futures_util::Sink<Message, Error = E>
        + futures_util::Stream<Item = Result<Message, E>>
        + Unpin,
    E: std::fmt::Display,
{
    let deadline = Instant::now() + PTY_HANDSHAKE_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(RedstartError::ConnectionFailed {
                reason: "PTY handshake timed out waiting for server_hello".to_owned(),
            });
        }
        let next = tokio::time::timeout(remaining, ws_stream.next())
            .await
            .map_err(|_| RedstartError::ConnectionFailed {
                reason: "PTY handshake timed out waiting for server_hello".to_owned(),
            })?
            .ok_or_else(|| RedstartError::ConnectionFailed {
                reason: "PTY connection closed before server_hello".to_owned(),
            })?
            .map_err(|err| RedstartError::ConnectionFailed {
                reason: truncate_chars(&err.to_string(), MAX_FFI_ERROR_CHARS),
            })?;

        match next {
            Message::Text(text) => return Ok(text.to_string()),
            Message::Ping(payload) => {
                send_ws_frame(ws_stream, Message::Pong(payload), PTY_WS_WRITE_TIMEOUT)
                    .await
                    .map_err(|reason| RedstartError::ConnectionFailed { reason })?;
            }
            Message::Pong(_) => {}
            Message::Close(_) | Message::Binary(_) | Message::Frame(_) => {
                return Err(RedstartError::ConnectionFailed {
                    reason: "unexpected WebSocket frame during PTY handshake".to_owned(),
                });
            }
        }
    }
}

pub(super) struct PtyIoContext {
    pub(super) my_epoch: u64,
    pub(super) epoch: Arc<AtomicU64>,
    pub(super) conn: Arc<StdMutex<Option<ActivePtyConnection>>>,
    pub(super) parser: Arc<StdMutex<PtyParserState>>,
    pub(super) listener: Arc<dyn PtyEventListener>,
    pub(super) closed_notified: Arc<AtomicBool>,
    pub(super) lifecycle_mu: Arc<StdMutex<()>>,
}

struct CoalesceState {
    last_emit: Option<Instant>,
    dirty: bool,
    flush_deadline: Option<Instant>,
}

impl CoalesceState {
    const fn new() -> Self {
        Self {
            last_emit: None,
            dirty: false,
            flush_deadline: None,
        }
    }

    fn flush_if_dirty(&mut self, ctx: &PtyIoContext) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.flush_deadline = None;
        self.last_emit = Some(Instant::now());
        let snapshot = ctx.parser.lock().ok().and_then(|guard| {
            (ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch).then(|| guard.snapshot())
        });
        if let Some(snap) = snapshot
            && ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch
        {
            ctx.listener.on_screen_updated(snap);
        }
    }

    fn process_pty_bytes(&mut self, bytes: &[u8], ctx: &PtyIoContext) {
        let now = Instant::now();
        let emit_now = self
            .last_emit
            .is_none_or(|prev| now.duration_since(prev) >= PTY_SCREEN_COALESCE_INTERVAL);
        let mut processed = false;
        let snapshot = ctx.parser.lock().ok().and_then(|mut guard| {
            if ctx.epoch.load(Ordering::SeqCst) != ctx.my_epoch {
                return None;
            }
            processed = true;
            guard.process(bytes);
            emit_now.then(|| guard.snapshot())
        });
        if !processed {
            self.dirty = false;
            self.flush_deadline = None;
            return;
        }
        if let Some(snap) = snapshot {
            self.last_emit = Some(now);
            self.dirty = false;
            self.flush_deadline = None;
            if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                ctx.listener.on_screen_updated(snap);
            }
        } else {
            self.dirty = true;
            if self.flush_deadline.is_none()
                && let Some(prev) = self.last_emit
            {
                self.flush_deadline = Some(prev + PTY_SCREEN_COALESCE_INTERVAL);
            }
        }
    }
}

enum LoopAction {
    Continue,
    Break,
    Error(String),
}

pub(super) async fn run_pty_io_task<Tx, Rx, E>(
    start_rx: oneshot::Receiver<()>,
    mut ws_tx: Tx,
    mut ws_rx: Rx,
    mut outbound_rx: mpsc::Receiver<PtyOutbound>,
    mut cipher: PtyCipherState,
    ctx: PtyIoContext,
) where
    Tx: futures_util::Sink<Message, Error = E> + Unpin,
    Rx: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    E: std::fmt::Display,
{
    if start_rx.await.is_err() {
        return;
    }

    let mut ping_interval = tokio::time::interval(PTY_WS_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_interval.tick().await;
    let mut awaiting_pong = false;
    let mut coalesce = CoalesceState::new();

    let terminal_error = loop {
        tokio::select! {
            maybe_out = outbound_rx.recv() => {
                match send_outbound_frame(maybe_out, &mut cipher, &mut ws_tx).await {
                    LoopAction::Continue => {}
                    LoopAction::Break => break None,
                    LoopAction::Error(err) => break Some(err),
                }
            }
            maybe_in = ws_rx.next() => {
                match handle_inbound_ws_msg(maybe_in, &mut cipher, &mut ws_tx, &mut awaiting_pong, &mut coalesce, &ctx).await {
                    LoopAction::Continue => {}
                    LoopAction::Break => break None,
                    LoopAction::Error(err) => break Some(err),
                }
            }
            () = wait_for_flush(coalesce.flush_deadline) => {
                coalesce.flush_if_dirty(&ctx);
            }
            _ = ping_interval.tick() => {
                if awaiting_pong {
                    break Some("PTY WebSocket keepalive timed out".to_owned());
                }
                if let Err(err) = send_ws_frame(&mut ws_tx, Message::Ping(Vec::new().into()), PTY_WS_WRITE_TIMEOUT).await {
                    break Some(err);
                }
                awaiting_pong = true;
            }
        }
    };

    drop(cipher);

    let _lifecycle = ctx.lifecycle_mu.lock();
    if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
        coalesce.flush_if_dirty(&ctx);
        if let Ok(mut guard) = ctx.conn.lock()
            && guard.as_ref().is_some_and(|c| c.epoch == ctx.my_epoch)
        {
            guard.take();
        }
        if let Some(msg) = terminal_error {
            ctx.listener
                .on_error(truncate_chars(&msg, MAX_FFI_ERROR_CHARS));
        }
        if !ctx.closed_notified.swap(true, Ordering::SeqCst) {
            ctx.listener.on_closed();
        }
    }
}

async fn send_outbound_frame<Tx, E>(
    maybe_out: Option<PtyOutbound>,
    cipher: &mut PtyCipherState,
    ws_tx: &mut Tx,
) -> LoopAction
where
    Tx: futures_util::Sink<Message, Error = E> + Unpin,
    E: std::fmt::Display,
{
    let Some(mut out) = maybe_out else {
        return LoopAction::Break;
    };
    let frame = match &mut out {
        PtyOutbound::Data(bytes) => PtyFrame::Data(std::mem::take(bytes)),
        PtyOutbound::Resize { cols, rows } => PtyFrame::Resize {
            cols: *cols,
            rows: *rows,
        },
    };
    drop(out);
    match cipher.seal_frame(&frame) {
        Ok(wire) => {
            match send_ws_frame(ws_tx, Message::Binary(wire.into()), PTY_WS_WRITE_TIMEOUT).await {
                Ok(()) => LoopAction::Continue,
                Err(err) => LoopAction::Error(err),
            }
        }
        Err(err) => LoopAction::Error(format!("PTY encryption failed: {err}")),
    }
}

async fn handle_inbound_ws_msg<Tx, E>(
    maybe_in: Option<Result<Message, E>>,
    cipher: &mut PtyCipherState,
    ws_tx: &mut Tx,
    awaiting_pong: &mut bool,
    coalesce: &mut CoalesceState,
    ctx: &PtyIoContext,
) -> LoopAction
where
    Tx: futures_util::Sink<Message, Error = E> + Unpin,
    E: std::fmt::Display,
{
    match maybe_in {
        Some(Ok(Message::Binary(raw))) => {
            *awaiting_pong = false;
            match cipher.open_frame(&raw) {
                Ok(mut frame) => match &mut frame {
                    PtyFrame::Data(bytes) => {
                        coalesce.process_pty_bytes(bytes, ctx);
                        bytes.zeroize();
                        LoopAction::Continue
                    }
                    PtyFrame::Exit { code } => {
                        let code = *code;
                        if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                            coalesce.flush_if_dirty(ctx);
                            ctx.listener.on_exited(code);
                        }
                        LoopAction::Break
                    }
                    PtyFrame::Activity { process } => {
                        let next = process.take();
                        if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                            ctx.listener.on_foreground_process_changed(next);
                        }
                        LoopAction::Continue
                    }
                    PtyFrame::Keepalive | PtyFrame::Resize { .. } => LoopAction::Continue,
                },
                Err(err) => LoopAction::Error(format!("PTY decryption failed: {err}")),
            }
        }
        Some(Ok(Message::Ping(payload))) => {
            *awaiting_pong = false;
            match send_ws_frame(ws_tx, Message::Pong(payload), PTY_WS_WRITE_TIMEOUT).await {
                Ok(()) => LoopAction::Continue,
                Err(err) => LoopAction::Error(err),
            }
        }
        Some(Ok(Message::Pong(_))) => {
            *awaiting_pong = false;
            LoopAction::Continue
        }
        Some(Ok(Message::Close(_))) | None => LoopAction::Break,
        Some(Ok(Message::Text(_) | Message::Frame(_))) => {
            LoopAction::Error("unexpected plaintext WebSocket frame after PTY handshake".to_owned())
        }
        Some(Err(err)) => LoopAction::Error(err.to_string()),
    }
}

async fn wait_for_flush(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn send_ws_frame<S, E>(ws_tx: &mut S, msg: Message, timeout: Duration) -> Result<(), String>
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
    E: std::fmt::Display,
{
    match tokio::time::timeout(timeout, ws_tx.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err(format!(
            "PTY WebSocket write timed out after {} seconds",
            timeout.as_secs()
        )),
    }
}
