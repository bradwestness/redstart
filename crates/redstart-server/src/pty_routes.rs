//! Dedicated `/ws/pty` (and `/acp/ws/pty`) Axum WebSocket route for Redstart's
//! end-to-end encrypted, agent-blind interactive Private Shell.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    MAX_PTY_WIRE_FRAME_BYTES, PTY_PROTOCOL_VERSION, PtyCipherState, PtyClientHello, PtyFrame,
    PtyHandshakeKeypair, PtyOpenHalf, PtyRole, PtySealHalf, PtyServerHello,
    is_strict_loopback_authority,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tracing::{info, warn};
use zeroize::Zeroize;

use crate::auth::RequestAuth;
use crate::pty_session::{PtyOutputEvent, PtySession};
use crate::server::{RouterState, is_allowed_ws_origin};

const MAX_CONCURRENT_PTY_SESSIONS: usize = 8;
const PTY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PTY_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const PTY_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const PTY_STDIN_SEND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PTY_WS_MESSAGE_BYTES: usize = MAX_PTY_WIRE_FRAME_BYTES + 1024;
const MAX_PTY_HANDSHAKE_BYTES: usize = 16 * 1024;

static PTY_SEMAPHORE: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PTY_SESSIONS)));

/// Registers `/ws/pty` and `/acp/ws/pty` WebSocket routes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/ws/pty", get(pty_ws_handler))
        .route("/acp/ws/pty", get(pty_ws_handler))
}

/// Checks whether an inbound `/ws/pty` upgrade arrives over an encrypted transport (`https`/`wss`
/// behind a trusted loopback TLS reverse proxy such as `tailscale serve`) or direct unproxied
/// local loopback with a strict loopback `Host` header (blocking DNS rebinding and plaintext LAN).
#[must_use]
pub fn is_secure_pty_request(peer_addr: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    let proxy_present = has_any_proxy_header(headers);
    let host_is_loopback = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(is_strict_loopback_authority);
    let proxy_is_https = rightmost_forwarded_proto_is_secure(headers);

    match peer_addr {
        Some(addr) if addr.ip().to_canonical().is_loopback() => {
            if proxy_present || !host_is_loopback {
                proxy_is_https
            } else {
                true
            }
        }
        Some(_) => false,
        None => {
            if proxy_present || !host_is_loopback {
                proxy_is_https
            } else {
                true
            }
        }
    }
}

fn has_any_proxy_header(headers: &HeaderMap) -> bool {
    [
        "x-forwarded-for",
        "x-forwarded-proto",
        "x-forwarded-host",
        "forwarded",
        "tailscale-user-login",
    ]
    .iter()
    .any(|name| headers.contains_key(*name))
}

/// Inspects the rightmost `X-Forwarded-Proto` (or RFC 7239 `Forwarded` `proto=`) value so
/// client-injected leading `https` headers cannot spoof TLS when a local proxy appends `http`.
fn rightmost_forwarded_proto_is_secure(headers: &HeaderMap) -> bool {
    if let Some(last_hdr) = headers.get_all("x-forwarded-proto").iter().next_back()
        && let Ok(val) = last_hdr.to_str()
    {
        let rightmost = val.rsplit(',').next().unwrap_or("").trim();
        return rightmost.eq_ignore_ascii_case("https") || rightmost.eq_ignore_ascii_case("wss");
    }
    if let Some(last_fwd) = headers.get_all("forwarded").iter().next_back()
        && let Ok(val) = last_fwd.to_str()
    {
        let rightmost_hop = val.rsplit(',').next().unwrap_or("");
        for param in rightmost_hop.split(';') {
            let trimmed = param.trim();
            if let Some(proto) = trimmed
                .strip_prefix("proto=")
                .or_else(|| trimmed.strip_prefix("PROTO="))
            {
                let clean = proto.trim().trim_matches('"');
                return clean.eq_ignore_ascii_case("https") || clean.eq_ignore_ascii_case("wss");
            }
        }
    }
    false
}

async fn pty_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    if !is_allowed_ws_origin(&headers) {
        warn!("Rejected cross-origin /ws/pty upgrade");
        return StatusCode::FORBIDDEN.into_response();
    }
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let peer_addr = connect_info.map(|Extension(ConnectInfo(addr))| addr);
    if !is_secure_pty_request(peer_addr, &headers) {
        warn!("Rejected plaintext or non-loopback /ws/pty request");
        return (
            StatusCode::UPGRADE_REQUIRED,
            "Private Shell requires encrypted wss:// (e.g. tailscale serve) or localhost.",
        )
            .into_response();
    }
    let Ok(permit) = Arc::clone(&*PTY_SEMAPHORE).try_acquire_owned() else {
        warn!("Rejected /ws/pty request: max concurrent PTY sessions reached");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many active Private Shell sessions on this host.",
        )
            .into_response();
    };

    let fallback_cwd = state.app.registry.default_cwd.clone().unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    });
    ws.max_message_size(MAX_PTY_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_PTY_WS_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_pty_socket(socket, fallback_cwd, permit))
}

enum OutboundControl {
    Pong(Vec<u8>),
    KeepaliveAck,
}

async fn handle_pty_socket(
    mut socket: WebSocket,
    fallback_cwd: std::path::PathBuf,
    _permit: OwnedSemaphorePermit,
) {
    let handshake = match perform_pty_handshake(&mut socket, &fallback_cwd).await {
        Ok(h) => h,
        Err(msg) => {
            warn!(reason = %msg, "Private Shell handshake failed");
            let err_json = serde_json::json!({ "type": "error", "message": msg }).to_string();
            let _ = tokio::time::timeout(
                PTY_WS_WRITE_TIMEOUT,
                socket.send(Message::Text(err_json.into())),
            )
            .await;
            let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, socket.close()).await;
            return;
        }
    };

    let (cipher, session, pty_out_rx) = handshake;
    let (seal_half, open_half) = cipher.into_split();
    let shell_name = session.shell_label().to_owned();
    let stdin_tx = session.stdin_sender();
    let session = Arc::new(std::sync::Mutex::new(Some(session)));
    info!(shell = %shell_name, "Private Shell E2EE PTY session started");

    let (ws_tx, ws_rx) = socket.split();
    let (ctrl_tx, ctrl_rx) = mpsc::channel::<OutboundControl>(16);
    let awaiting_pong = Arc::new(AtomicBool::new(false));

    let mut out_handle = tokio::spawn(run_outbound_loop(
        ws_tx,
        seal_half,
        Arc::clone(&session),
        pty_out_rx,
        ctrl_rx,
        Arc::clone(&awaiting_pong),
    ));
    let mut in_handle = tokio::spawn(run_inbound_loop(
        ws_rx,
        open_half,
        Arc::clone(&session),
        stdin_tx,
        ctrl_tx,
        awaiting_pong,
    ));

    let exit_code_opt = tokio::select! {
        out_res = &mut out_handle => {
            in_handle.abort();
            out_res.ok().flatten()
        }
        _ = &mut in_handle => {
            out_handle.abort();
            None
        }
    };

    if let Ok(mut guard) = session.lock()
        && let Some(mut s) = guard.take()
    {
        s.terminate();
    }
    info!(
        shell = %shell_name,
        exit_code = ?exit_code_opt,
        "Private Shell E2EE PTY session closed"
    );
}

async fn run_outbound_loop(
    mut ws_tx: futures_util::stream::SplitSink<WebSocket, Message>,
    mut seal: PtySealHalf,
    session: Arc<std::sync::Mutex<Option<PtySession>>>,
    mut pty_out_rx: mpsc::Receiver<PtyOutputEvent>,
    mut ctrl_rx: mpsc::Receiver<OutboundControl>,
    awaiting_pong: Arc<AtomicBool>,
) -> Option<i32> {
    let mut ping_interval = tokio::time::interval(PTY_WS_PING_INTERVAL);
    ping_interval.tick().await;
    let mut activity_interval = tokio::time::interval(Duration::from_millis(750));
    activity_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    activity_interval.tick().await;
    let mut last_fg_process: Option<String> = None;
    let mut exit_code_opt = None;

    loop {
        tokio::select! {
            mut maybe_out = pty_out_rx.recv() => {
                match &mut maybe_out {
                    Some(PtyOutputEvent::Data(bytes)) => {
                        let frame = PtyFrame::Data(std::mem::take(bytes));
                        let Ok(wire) = seal.seal_frame(&frame) else { break };
                        drop(frame);
                        if !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await {
                            break;
                        }
                    }
                    Some(PtyOutputEvent::Exited(code)) => {
                        let code = *code;
                        exit_code_opt = Some(code);
                        if let Ok(wire) = seal.seal_frame(&PtyFrame::Exit { code }) {
                            let _ = send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await;
                        }
                        let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.close()).await;
                        break;
                    }
                    None => {
                        let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.close()).await;
                        break;
                    }
                }
            }
            maybe_ctrl = ctrl_rx.recv() => {
                match maybe_ctrl {
                    Some(OutboundControl::Pong(payload)) => {
                        if !send_ws_timed(&mut ws_tx, Message::Pong(payload.into())).await {
                            break;
                        }
                    }
                    Some(OutboundControl::KeepaliveAck) => {
                        let Ok(wire) = seal.seal_frame(&PtyFrame::Keepalive) else { break };
                        if !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await {
                            break;
                        }
                    }
                    None => break,
                }
            }
            _ = activity_interval.tick() => {
                let current_fg = session
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(PtySession::foreground_process));
                if current_fg != last_fg_process {
                    last_fg_process.clone_from(&current_fg);
                    let frame = PtyFrame::Activity { process: current_fg };
                    if let Ok(wire) = seal.seal_frame(&frame)
                        && !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await
                    {
                        break;
                    }
                }
            }
            _ = ping_interval.tick() => {
                if awaiting_pong.swap(true, Ordering::AcqRel) {
                    warn!("Private Shell client missed WebSocket Pong liveness deadline; closing");
                    let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.close()).await;
                    break;
                }
                if !send_ws_timed(&mut ws_tx, Message::Ping(Vec::new().into())).await {
                    break;
                }
            }
        }
    }
    exit_code_opt
}

async fn run_inbound_loop(
    mut ws_rx: futures_util::stream::SplitStream<WebSocket>,
    mut open: PtyOpenHalf,
    session: Arc<std::sync::Mutex<Option<PtySession>>>,
    stdin_tx: Option<mpsc::Sender<Vec<u8>>>,
    ctrl_tx: mpsc::Sender<OutboundControl>,
    awaiting_pong: Arc<AtomicBool>,
) {
    while let Some(msg_res) = ws_rx.next().await {
        match msg_res {
            Ok(Message::Binary(raw)) => {
                awaiting_pong.store(false, Ordering::Release);
                match &mut open.open_frame(&raw) {
                    Ok(PtyFrame::Data(bytes)) => {
                        let Some(tx) = &stdin_tx else {
                            break;
                        };
                        let payload = std::mem::take(bytes);
                        let sent =
                            tokio::time::timeout(PTY_STDIN_SEND_TIMEOUT, tx.send(payload)).await;
                        match sent {
                            Ok(Ok(())) => {}
                            Ok(Err(mut send_err)) => {
                                send_err.0.zeroize();
                                break;
                            }
                            Err(_) => {
                                warn!("Private Shell stdin backpressure timeout; closing session");
                                break;
                            }
                        }
                    }
                    Ok(PtyFrame::Resize { cols, rows }) => {
                        if let Ok(guard) = session.lock()
                            && let Some(s) = guard.as_ref()
                        {
                            s.resize(*cols, *rows);
                        }
                    }
                    Ok(PtyFrame::Keepalive) => {
                        if ctrl_tx.try_send(OutboundControl::KeepaliveAck).is_err() {
                            break;
                        }
                    }
                    Ok(PtyFrame::Exit { .. }) => break,
                    Ok(PtyFrame::Activity { .. }) => {}
                    Err(err) => {
                        warn!(error = %err, "Private Shell AEAD verification failed; terminating session");
                        break;
                    }
                }
            }
            Ok(Message::Ping(payload)) => {
                awaiting_pong.store(false, Ordering::Release);
                if ctrl_tx
                    .try_send(OutboundControl::Pong(payload.to_vec()))
                    .is_err()
                {
                    break;
                }
            }
            Ok(Message::Pong(_)) => {
                awaiting_pong.store(false, Ordering::Release);
            }
            Ok(Message::Close(_) | Message::Text(_)) | Err(_) => break,
        }
    }
}

async fn send_ws_timed(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: Message,
) -> bool {
    matches!(
        tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.send(msg)).await,
        Ok(Ok(()))
    )
}

async fn perform_pty_handshake(
    socket: &mut WebSocket,
    fallback_cwd: &std::path::Path,
) -> Result<
    (
        PtyCipherState,
        PtySession,
        tokio::sync::mpsc::Receiver<PtyOutputEvent>,
    ),
    String,
> {
    let first_msg = tokio::time::timeout(PTY_HANDSHAKE_TIMEOUT, socket.next())
        .await
        .map_err(|_| "PTY handshake timed out".to_owned())?
        .ok_or_else(|| "connection closed before handshake".to_owned())?
        .map_err(|_| "WebSocket error during handshake".to_owned())?;

    let Message::Text(hello_text) = first_msg else {
        return Err("expected JSON client_hello text frame".to_owned());
    };
    if hello_text.len() > MAX_PTY_HANDSHAKE_BYTES {
        return Err("client_hello exceeds maximum size".to_owned());
    }

    let hello: PtyClientHello =
        serde_json::from_str(&hello_text).map_err(|_| "malformed client_hello JSON".to_owned())?;
    if hello.msg_type != "client_hello" {
        return Err("unexpected handshake message type".to_owned());
    }
    if hello.v != PTY_PROTOCOL_VERSION {
        return Err(format!("unsupported PTY protocol version {}", hello.v));
    }

    let server_kp = PtyHandshakeKeypair::generate()
        .map_err(|_| "failed to generate ephemeral server keypair".to_owned())?;
    let server_pub = server_kp.pub_key_b64();
    let server_salt = server_kp.salt_b64();
    let (cipher, fingerprint) = server_kp
        .finish(PtyRole::Server, &hello.pub_key, &hello.salt)
        .map_err(|e| format!("ECDH handshake failed: {e}"))?;

    let (session, pty_out_rx) =
        PtySession::spawn(hello.cwd.as_deref(), fallback_cwd, hello.cols, hello.rows)
            .map_err(|e| format!("failed to spawn shell: {e}"))?;

    let server_hello = PtyServerHello {
        msg_type: "server_hello".to_owned(),
        v: PTY_PROTOCOL_VERSION,
        pub_key: server_pub,
        salt: server_salt,
        shell: session.shell_label().to_owned(),
        cwd: session.cwd_display(),
        fingerprint,
    };
    let hello_json = serde_json::to_string(&server_hello)
        .map_err(|_| "failed to serialize server_hello".to_owned())?;
    tokio::time::timeout(
        PTY_WS_WRITE_TIMEOUT,
        socket.send(Message::Text(hello_json.into())),
    )
    .await
    .map_err(|_| "timed out sending server_hello".to_owned())?
    .map_err(|_| "failed to send server_hello".to_owned())?;

    Ok((cipher, session, pty_out_rx))
}
