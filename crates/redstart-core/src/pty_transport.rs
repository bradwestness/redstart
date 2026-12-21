//! Handshake and encrypted WebSocket I/O loop helpers for `RedstartPtyClient`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    PTY_PROTOCOL_VERSION, PtyCipherState, PtyFrame, PtyHandshakeKeypair, PtyRole, PtyServerHello,
};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroize;

use super::pty_reconnect::{CompletedHandshake, HandshakeTarget, PtyHandshakeError, ResumeCreds};
use super::{PtyEventListener, PtyOutbound};
use crate::pty_screen::PtyParserState;
use crate::{MAX_FFI_ERROR_CHARS, truncate_chars};

pub(super) const PTY_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const PTY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const PTY_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const PTY_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const PTY_CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_millis(250);
const PTY_SCREEN_COALESCE_INTERVAL: Duration = Duration::from_millis(16);

pub(super) enum IoExit {
    CleanExit,
    FatalProtocolError(String),
    TransportDrop(Option<String>),
}

pub(super) async fn perform_client_handshake<S, E>(
    ws_stream: &mut S,
    cols: u16,
    rows: u16,
    target: HandshakeTarget,
) -> Result<CompletedHandshake, PtyHandshakeError>
where
    S: futures_util::Sink<Message, Error = E>
        + futures_util::Stream<Item = Result<Message, E>>
        + Unpin,
    E: std::fmt::Display,
{
    let kp = PtyHandshakeKeypair::generate().map_err(|e| {
        PtyHandshakeError::Transient(format!("failed to generate PTY handshake keypair: {e}"))
    })?;
    let mut hello = match target.resume {
        Some((sid, tok)) => kp.build_resume_client_hello(cols, rows, target.cwd, sid, tok),
        None => kp.build_tab_client_hello(cols, rows, target.cwd, target.label, target.persistent),
    };
    let mut hello_json = serde_json::to_string(&hello).map_err(|e| {
        PtyHandshakeError::Transient(format!("failed to serialize client_hello: {e}"))
    })?;
    if let Some(ref mut tok) = hello.resume_token {
        tok.zeroize();
    }
    let send_res = send_ws_frame(
        ws_stream,
        Message::Text(hello_json.as_str().into()),
        PTY_HANDSHAKE_TIMEOUT,
    )
    .await;
    hello_json.zeroize();
    send_res.map_err(PtyHandshakeError::Transient)?;

    let server_text = read_server_hello_text(ws_stream).await?;

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&server_text)
        && val.get("type").and_then(serde_json::Value::as_str) == Some("error")
    {
        let code = val.get("code").and_then(serde_json::Value::as_str);
        let msg = truncate_chars(
            val.get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("PTY server rejected handshake"),
            MAX_FFI_ERROR_CHARS,
        );
        return Err(if code == Some("session_expired") {
            PtyHandshakeError::SessionExpired(msg)
        } else {
            PtyHandshakeError::Transient(msg)
        });
    }

    let server_hello: PtyServerHello = serde_json::from_str(&server_text)
        .map_err(|_| PtyHandshakeError::Transient("malformed server_hello JSON".to_owned()))?;
    if server_hello.msg_type != "server_hello" || server_hello.v != PTY_PROTOCOL_VERSION {
        return Err(PtyHandshakeError::Transient(
            "unsupported or invalid PTY server_hello".to_owned(),
        ));
    }

    let (cipher, fingerprint) = kp
        .finish(PtyRole::Client, &server_hello.pub_key, &server_hello.salt)
        .map_err(|e| PtyHandshakeError::Transient(format!("PTY ECDH handshake failed: {e}")))?;
    if fingerprint != server_hello.fingerprint {
        return Err(PtyHandshakeError::Transient(
            "PTY handshake fingerprint mismatch".to_owned(),
        ));
    }

    Ok(CompletedHandshake {
        cipher,
        shell: server_hello.shell,
        cwd: server_hello.cwd,
        fingerprint,
        resumed: server_hello.resumed,
        grace_secs: server_hello.grace_secs,
        session_id: server_hello.session_id,
        label: server_hello.label,
        persistent: server_hello.persistent,
    })
}

async fn read_server_hello_text<S, E>(ws_stream: &mut S) -> Result<String, PtyHandshakeError>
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
            return Err(PtyHandshakeError::Transient(
                "PTY handshake timed out waiting for server_hello".to_owned(),
            ));
        }
        let next = tokio::time::timeout(remaining, ws_stream.next())
            .await
            .map_err(|_| {
                PtyHandshakeError::Transient(
                    "PTY handshake timed out waiting for server_hello".to_owned(),
                )
            })?
            .ok_or_else(|| {
                PtyHandshakeError::Transient("PTY connection closed before server_hello".to_owned())
            })?
            .map_err(|err| {
                PtyHandshakeError::Transient(truncate_chars(&err.to_string(), MAX_FFI_ERROR_CHARS))
            })?;

        match next {
            Message::Text(text) => return Ok(text.to_string()),
            Message::Ping(payload) => {
                send_ws_frame(ws_stream, Message::Pong(payload), PTY_WS_WRITE_TIMEOUT)
                    .await
                    .map_err(PtyHandshakeError::Transient)?;
            }
            Message::Pong(_) => {}
            Message::Close(_) | Message::Binary(_) | Message::Frame(_) => {
                return Err(PtyHandshakeError::Transient(
                    "unexpected WebSocket frame during PTY handshake".to_owned(),
                ));
            }
        }
    }
}

pub(super) struct PtyIoContext {
    pub(super) my_epoch: u64,
    pub(super) epoch: Arc<AtomicU64>,
    pub(super) parser: Arc<StdMutex<PtyParserState>>,
    pub(super) resume_creds: Arc<StdMutex<Option<ResumeCreds>>>,
    pub(super) listener: Arc<dyn PtyEventListener>,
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
    ExplicitClose,
    CleanExit,
    FatalProtocol(String),
    TransportDrop(Option<String>),
}

pub(super) async fn run_pty_io_task<Tx, Rx, E>(
    mut ws_tx: Tx,
    mut ws_rx: Rx,
    mut outbound_rx: mpsc::Receiver<PtyOutbound>,
    mut cipher: PtyCipherState,
    ctx: &PtyIoContext,
) -> IoExit
where
    Tx: futures_util::Sink<Message, Error = E> + Unpin,
    Rx: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut ping_interval = tokio::time::interval(PTY_WS_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_interval.tick().await;
    let mut awaiting_pong = false;
    let mut coalesce = CoalesceState::new();

    let exit = loop {
        tokio::select! {
            maybe_out = outbound_rx.recv() => {
                match send_outbound_frame(maybe_out, &mut cipher, &mut ws_tx).await {
                    LoopAction::Continue => {}
                    LoopAction::ExplicitClose => {
                        let _ = tokio::time::timeout(PTY_CLOSE_FLUSH_TIMEOUT, async {
                            while let Some(Ok(msg)) = ws_rx.next().await {
                                if matches!(msg, Message::Close(_)) {
                                    break;
                                }
                            }
                        })
                        .await;
                        break IoExit::CleanExit;
                    }
                    LoopAction::CleanExit => break IoExit::CleanExit,
                    LoopAction::FatalProtocol(err) => break IoExit::FatalProtocolError(err),
                    LoopAction::TransportDrop(reason) => break IoExit::TransportDrop(reason),
                }
            }
            maybe_in = ws_rx.next() => {
                match handle_inbound_ws_msg(maybe_in, &mut cipher, &mut ws_tx, &mut awaiting_pong, &mut coalesce, ctx).await {
                    LoopAction::Continue => {}
                    LoopAction::ExplicitClose | LoopAction::CleanExit => break IoExit::CleanExit,
                    LoopAction::FatalProtocol(err) => break IoExit::FatalProtocolError(err),
                    LoopAction::TransportDrop(reason) => break IoExit::TransportDrop(reason),
                }
            }
            () = wait_for_flush(coalesce.flush_deadline) => {
                coalesce.flush_if_dirty(ctx);
            }
            _ = ping_interval.tick() => {
                if awaiting_pong {
                    break IoExit::TransportDrop(Some("PTY WebSocket keepalive timed out".to_owned()));
                }
                if let Err(err) = send_ws_frame(&mut ws_tx, Message::Ping(Vec::new().into()), PTY_WS_WRITE_TIMEOUT).await {
                    break IoExit::TransportDrop(Some(err));
                }
                awaiting_pong = true;
            }
        }
    };

    coalesce.flush_if_dirty(ctx);
    drop(cipher);
    exit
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
        return LoopAction::CleanExit;
    };
    let is_close = matches!(out, PtyOutbound::Close);
    let frame = match &mut out {
        PtyOutbound::Data(bytes) => PtyFrame::Data(std::mem::take(bytes)),
        PtyOutbound::Resize { cols, rows } => PtyFrame::Resize {
            cols: *cols,
            rows: *rows,
        },
        PtyOutbound::Close => PtyFrame::Close,
    };
    drop(out);
    let timeout = if is_close {
        PTY_CLOSE_FLUSH_TIMEOUT
    } else {
        PTY_WS_WRITE_TIMEOUT
    };
    match cipher.seal_frame(&frame) {
        Ok(wire) => {
            let res = send_ws_frame(ws_tx, Message::Binary(wire.into()), timeout).await;
            if is_close {
                let _ = tokio::time::timeout(PTY_CLOSE_FLUSH_TIMEOUT, ws_tx.close()).await;
                return LoopAction::ExplicitClose;
            }
            match res {
                Ok(()) => LoopAction::Continue,
                Err(err) => LoopAction::TransportDrop(Some(err)),
            }
        }
        Err(err) => {
            if is_close {
                LoopAction::CleanExit
            } else {
                LoopAction::FatalProtocol(format!("PTY encryption failed: {err}"))
            }
        }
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
                    PtyFrame::SessionToken {
                        session_id,
                        resume_token,
                    } => {
                        if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                            let creds = ResumeCreds {
                                session_id: std::mem::take(session_id),
                                resume_token: std::mem::take(resume_token),
                            };
                            if let Ok(mut guard) = ctx.resume_creds.lock() {
                                *guard = Some(creds);
                            }
                        }
                        if let Ok(wire) = cipher.seal_frame(&PtyFrame::Keepalive)
                            && let Err(err) = send_ws_frame(
                                ws_tx,
                                Message::Binary(wire.into()),
                                PTY_WS_WRITE_TIMEOUT,
                            )
                            .await
                        {
                            return LoopAction::TransportDrop(Some(err));
                        }
                        LoopAction::Continue
                    }
                    PtyFrame::Exit { code } => {
                        let code = *code;
                        if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                            if let Ok(mut guard) = ctx.resume_creds.lock() {
                                guard.take();
                            }
                            coalesce.flush_if_dirty(ctx);
                            ctx.listener.on_exited(code);
                        }
                        LoopAction::CleanExit
                    }
                    PtyFrame::Activity { process } => {
                        let next = process.take();
                        if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                            ctx.listener.on_foreground_process_changed(next);
                        }
                        LoopAction::Continue
                    }
                    PtyFrame::ProgramStatus { status, detail } => {
                        let st = status.map(|s| s.as_str().to_owned());
                        let det = detail.take();
                        if ctx.epoch.load(Ordering::SeqCst) == ctx.my_epoch {
                            ctx.listener.on_program_status_changed(st, det);
                        }
                        LoopAction::Continue
                    }
                    PtyFrame::Keepalive | PtyFrame::Resize { .. } | PtyFrame::Close => {
                        LoopAction::Continue
                    }
                },
                Err(err) => LoopAction::FatalProtocol(format!("PTY decryption failed: {err}")),
            }
        }
        Some(Ok(Message::Ping(payload))) => {
            *awaiting_pong = false;
            match send_ws_frame(ws_tx, Message::Pong(payload), PTY_WS_WRITE_TIMEOUT).await {
                Ok(()) => LoopAction::Continue,
                Err(err) => LoopAction::TransportDrop(Some(err)),
            }
        }
        Some(Ok(Message::Pong(_))) => {
            *awaiting_pong = false;
            LoopAction::Continue
        }
        Some(Ok(Message::Close(_))) | None => LoopAction::TransportDrop(None),
        Some(Ok(Message::Text(_) | Message::Frame(_))) => LoopAction::FatalProtocol(
            "unexpected plaintext WebSocket frame after PTY handshake".to_owned(),
        ),
        Some(Err(err)) => LoopAction::TransportDrop(Some(err.to_string())),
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
