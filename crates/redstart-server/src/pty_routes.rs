//! Dedicated `/ws/pty` (and `/acp/ws/pty`) Axum WebSocket route for Redstart's
//! end-to-end encrypted, agent-blind interactive Private Shell with seamless detach/resume.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{MAX_PTY_WIRE_FRAME_BYTES, PtyFrame, PtyOpenHalf, PtySealHalf};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};
use tracing::{info, warn};
use zeroize::Zeroizing;

use crate::auth::RequestAuth;
use crate::pty_registry::{
    AttachedPtySession, ManagedPtySession, NextOutbound, PtySessionRegistry, owner_key_from_auth,
};
pub use crate::pty_security::is_secure_pty_request;
use crate::pty_security::{
    perform_pty_handshake, send_handshake_failure, send_initial_activity,
    send_initial_session_token, send_ws_timed,
};
use crate::server::{RouterState, is_allowed_ws_origin};

const PTY_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const PTY_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const PTY_WS_SUPERSEDED_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
const PTY_STDIN_SEND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PTY_WS_MESSAGE_BYTES: usize = MAX_PTY_WIRE_FRAME_BYTES + 1024;

/// Builds an Axum router with an explicit `ServerDb` and custom `PtySessionRegistry` (for tests).
pub fn build_router_with_db_and_pty_registry(
    state: crate::server::AppState,
    db: crate::db::ServerDb,
    pty_registry: PtySessionRegistry,
) -> Router {
    let mut router_state = crate::server_state::init_router_state(state, Some(db), None);
    router_state.pty_registry = pty_registry;
    crate::server::build_router_inner(router_state)
}

/// Builds an Axum router with custom `ServerDb`, `TailscaleAuthConfig`, and `PtySessionRegistry`.
pub fn build_router_with_db_auth_and_pty_registry(
    state: crate::server::AppState,
    db: crate::db::ServerDb,
    tailscale_auth: crate::auth::TailscaleAuthConfig,
    pty_registry: PtySessionRegistry,
) -> Router {
    let mut router_state = crate::server_state::init_router_state_with_auth(
        state,
        Some(db),
        None,
        tailscale_auth,
        false,
    );
    router_state.pty_registry = pty_registry;
    crate::server::build_router_inner(router_state)
}

/// Registers `/ws/pty` and `/acp/ws/pty` WebSocket routes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/ws/pty", get(pty_ws_handler))
        .route("/acp/ws/pty", get(pty_ws_handler))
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
    let Some(owner_key) = owner_key_from_auth(&auth) else {
        warn!("Rejected /ws/pty request: missing principal identifier");
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(handshake_permit) = state.pty_registry.try_acquire_handshake_permit() else {
        warn!("Rejected /ws/pty request: too many concurrent handshakes");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many concurrent Private Shell handshakes on this host.",
        )
            .into_response();
    };

    let pty_registry = state.pty_registry.clone();
    let fallback_cwd = state.app.registry.default_cwd.clone().unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    });
    ws.max_message_size(MAX_PTY_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_PTY_WS_MESSAGE_BYTES)
        .on_upgrade(move |socket| {
            handle_pty_socket(
                socket,
                fallback_cwd,
                pty_registry,
                owner_key,
                handshake_permit,
            )
        })
}

enum OutboundControl {
    Pong(Vec<u8>),
    KeepaliveAck,
}

#[derive(Debug, Clone, Copy)]
enum LoopDisposition {
    ExplicitClose,
    Terminate,
    ChildExited,
    Detach,
    Superseded,
}

async fn handle_pty_socket(
    mut socket: WebSocket,
    fallback_cwd: std::path::PathBuf,
    pty_registry: PtySessionRegistry,
    owner_key: String,
    handshake_permit: OwnedSemaphorePermit,
) {
    let handshake =
        perform_pty_handshake(&mut socket, &fallback_cwd, &pty_registry, &owner_key).await;
    drop(handshake_permit);
    let (cipher, attached) = match handshake {
        Ok(h) => h,
        Err(err) => {
            send_handshake_failure(&mut socket, &err).await;
            return;
        }
    };
    let AttachedPtySession {
        session_id,
        resume_token,
        attach_gen,
        resumed,
        shell: shell_name,
        cwd: _,
        label: _,
        persistent: _,
        session,
        cancel_rx,
    } = attached;
    let (mut seal_half, open_half) = cipher.into_split();
    if !send_initial_session_token(&mut socket, &mut seal_half, &session_id, resume_token).await {
        if resumed {
            pty_registry.detach_if_current(&session_id, attach_gen);
        } else {
            pty_registry.terminate(&session_id);
        }
        return;
    }
    info!(shell = %shell_name, resumed, attach_gen, "Private Shell E2EE PTY session attached");
    let (ws_tx, ws_rx) = socket.split();
    let (ctrl_tx, ctrl_rx) = mpsc::channel::<OutboundControl>(16);
    let awaiting_pong = Arc::new(AtomicBool::new(false));
    let exit_delivered = Arc::new(AtomicBool::new(false));
    let stdin_tx = session.stdin_sender();
    let mut out_handle = tokio::spawn(run_outbound_loop(
        ws_tx,
        seal_half,
        Arc::clone(&session),
        attach_gen,
        cancel_rx,
        ctrl_rx,
        Arc::clone(&awaiting_pong),
        Arc::clone(&exit_delivered),
    ));
    let mut in_handle = tokio::spawn(run_inbound_loop(
        ws_rx,
        open_half,
        Arc::clone(&session),
        attach_gen,
        stdin_tx,
        ctrl_tx,
        awaiting_pong,
    ));
    let disposition = tokio::select! {
        out_res = &mut out_handle => {
            let out_disp = out_res.unwrap_or(LoopDisposition::Detach);
            if matches!(out_disp, LoopDisposition::Detach) {
                if let Ok(Ok(
                    in_disp @ (LoopDisposition::ExplicitClose | LoopDisposition::Terminate),
                )) = tokio::time::timeout(Duration::from_millis(100), &mut in_handle).await
                {
                    in_disp
                } else {
                    in_handle.abort();
                    out_disp
                }
            } else {
                in_handle.abort();
                out_disp
            }
        }
        in_res = &mut in_handle => {
            out_handle.abort();
            in_res.unwrap_or(LoopDisposition::Detach)
        }
    };
    finalize_pty_attachment(
        &pty_registry,
        &session_id,
        &shell_name,
        attach_gen,
        exit_delivered.load(Ordering::Acquire),
        disposition,
    );
}

fn finalize_pty_attachment(
    pty_registry: &PtySessionRegistry,
    session_id: &str,
    shell_name: &str,
    attach_gen: u64,
    exit_delivered: bool,
    disposition: LoopDisposition,
) {
    if exit_delivered {
        pty_registry.terminate_if_current(session_id, attach_gen);
        info!(shell = %shell_name, "Private Shell E2EE PTY session exited and closed");
        return;
    }
    match disposition {
        LoopDisposition::ExplicitClose
        | LoopDisposition::ChildExited
        | LoopDisposition::Terminate => {
            pty_registry.terminate_if_current(session_id, attach_gen);
            info!(shell = %shell_name, reason = ?disposition, "Private Shell E2EE PTY session terminated");
        }
        LoopDisposition::Detach => pty_registry.detach_if_current(session_id, attach_gen),
        LoopDisposition::Superseded => {
            info!(shell = %shell_name, "Private Shell attachment superseded by resumed connection");
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn run_outbound_loop(
    mut ws_tx: futures_util::stream::SplitSink<WebSocket, Message>,
    mut seal: PtySealHalf,
    session: Arc<ManagedPtySession>,
    attach_gen: u64,
    mut cancel_rx: oneshot::Receiver<()>,
    mut ctrl_rx: mpsc::Receiver<OutboundControl>,
    awaiting_pong: Arc<AtomicBool>,
    exit_delivered: Arc<AtomicBool>,
) -> LoopDisposition {
    let mut ping_interval = tokio::time::interval(PTY_WS_PING_INTERVAL);
    ping_interval.tick().await;
    let mut activity_interval = tokio::time::interval(Duration::from_millis(750));
    activity_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    activity_interval.tick().await;
    let Some((mut last_fg_process, mut last_status_seq)) =
        send_initial_activity(&mut ws_tx, &mut seal, &session).await
    else {
        return LoopDisposition::Detach;
    };

    loop {
        tokio::select! {
            biased;
            _ = &mut cancel_rx => {
                let _ = tokio::time::timeout(PTY_WS_SUPERSEDED_CLOSE_TIMEOUT, ws_tx.close()).await;
                return LoopDisposition::Superseded;
            }
            mut next = session.wait_for_outbound(attach_gen, last_status_seq) => {
                match &mut next {
                    NextOutbound::Data { head_offset, bytes } => {
                        let head_offset = *head_offset;
                        let byte_len = bytes.len();
                        let frame = PtyFrame::Data(std::mem::take(bytes));
                        let Ok(wire) = seal.seal_frame(&frame) else {
                            return LoopDisposition::Terminate;
                        };
                        drop(frame);
                        if !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await {
                            return LoopDisposition::Detach;
                        }
                        if !session.ack_outbound_bytes(attach_gen, head_offset, byte_len) {
                            return LoopDisposition::Superseded;
                        }
                    }
                    NextOutbound::Status { seq, update } => {
                        last_status_seq = *seq;
                        let frame = PtyFrame::ProgramStatus {
                            status: update.as_ref().map(|u| u.status),
                            detail: update.as_ref().and_then(|u| u.detail.clone()),
                        };
                        let Ok(wire) = seal.seal_frame(&frame) else {
                            return LoopDisposition::Terminate;
                        };
                        if !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await {
                            return LoopDisposition::Detach;
                        }
                    }
                    NextOutbound::Exited(code) => {
                        let code = *code;
                        let Ok(wire) = seal.seal_frame(&PtyFrame::Exit { code }) else {
                            return LoopDisposition::Detach;
                        };
                        if !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await {
                            return LoopDisposition::Detach;
                        }
                        exit_delivered.store(true, Ordering::Release);
                        let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.close()).await;
                        return LoopDisposition::ChildExited;
                    }
                    NextOutbound::SupersededOrTerminated => {
                        let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.close()).await;
                        return LoopDisposition::Superseded;
                    }
                }
            }
            maybe_ctrl = ctrl_rx.recv() => {
                match maybe_ctrl {
                    Some(OutboundControl::Pong(payload)) => {
                        if !send_ws_timed(&mut ws_tx, Message::Pong(payload.into())).await {
                            return LoopDisposition::Detach;
                        }
                    }
                    Some(OutboundControl::KeepaliveAck) => {
                        let Ok(wire) = seal.seal_frame(&PtyFrame::Keepalive) else {
                            return LoopDisposition::Terminate;
                        };
                        if !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await {
                            return LoopDisposition::Detach;
                        }
                    }
                    None => return LoopDisposition::Detach,
                }
            }
            _ = activity_interval.tick() => {
                let current_fg = session.foreground_process();
                if current_fg != last_fg_process {
                    last_fg_process.clone_from(&current_fg);
                    let frame = PtyFrame::Activity { process: current_fg };
                    if let Ok(wire) = seal.seal_frame(&frame)
                        && !send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await
                    {
                        return LoopDisposition::Detach;
                    }
                }
            }
            _ = ping_interval.tick() => {
                if awaiting_pong.swap(true, Ordering::AcqRel) {
                    warn!("Private Shell client missed WebSocket Pong liveness deadline; detaching");
                    let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.close()).await;
                    return LoopDisposition::Detach;
                }
                if !send_ws_timed(&mut ws_tx, Message::Ping(Vec::new().into())).await {
                    return LoopDisposition::Detach;
                }
            }
        }
    }
}

async fn run_inbound_loop(
    mut ws_rx: futures_util::stream::SplitStream<WebSocket>,
    mut open: PtyOpenHalf,
    session: Arc<ManagedPtySession>,
    attach_gen: u64,
    stdin_tx: Option<mpsc::Sender<Zeroizing<Vec<u8>>>>,
    ctrl_tx: mpsc::Sender<OutboundControl>,
    awaiting_pong: Arc<AtomicBool>,
) -> LoopDisposition {
    let mut token_confirmed = false;
    while let Some(msg_res) = ws_rx.next().await {
        if !session.is_current_gen(attach_gen) {
            return LoopDisposition::Superseded;
        }
        match msg_res {
            Ok(Message::Binary(raw)) => {
                awaiting_pong.store(false, Ordering::Release);
                match &mut open.open_frame(&raw) {
                    Ok(PtyFrame::Data(bytes)) => {
                        if !session.is_current_gen(attach_gen) {
                            return LoopDisposition::Superseded;
                        }
                        let Some(tx) = &stdin_tx else {
                            return LoopDisposition::Detach;
                        };
                        let payload = Zeroizing::new(std::mem::take(bytes));
                        let sent =
                            tokio::time::timeout(PTY_STDIN_SEND_TIMEOUT, tx.send(payload)).await;
                        match sent {
                            Ok(Ok(())) => {}
                            Ok(Err(_)) => return LoopDisposition::Detach,
                            Err(_) => {
                                warn!(
                                    "Private Shell stdin backpressure timeout; terminating session"
                                );
                                return LoopDisposition::Terminate;
                            }
                        }
                    }
                    Ok(PtyFrame::Resize { cols, rows }) => {
                        if !session.is_current_gen(attach_gen) {
                            return LoopDisposition::Superseded;
                        }
                        session.resize(*cols, *rows);
                    }
                    Ok(PtyFrame::Keepalive) => {
                        if !token_confirmed {
                            session.confirm_token_delivery(attach_gen);
                            token_confirmed = true;
                        }
                        if ctrl_tx.try_send(OutboundControl::KeepaliveAck).is_err() {
                            return LoopDisposition::Detach;
                        }
                    }
                    Ok(PtyFrame::Close) => {
                        return if session.is_current_gen(attach_gen) {
                            LoopDisposition::ExplicitClose
                        } else {
                            LoopDisposition::Superseded
                        };
                    }
                    Ok(PtyFrame::Exit { .. } | PtyFrame::SessionToken { .. }) => {
                        return LoopDisposition::Terminate;
                    }
                    Ok(PtyFrame::Activity { .. } | PtyFrame::ProgramStatus { .. }) => {}
                    Err(err) => {
                        warn!(error = %err, "Private Shell AEAD verification failed; terminating session");
                        return LoopDisposition::Terminate;
                    }
                }
            }
            Ok(Message::Ping(payload)) => {
                awaiting_pong.store(false, Ordering::Release);
                if ctrl_tx
                    .try_send(OutboundControl::Pong(payload.to_vec()))
                    .is_err()
                {
                    return LoopDisposition::Detach;
                }
            }
            Ok(Message::Pong(_)) => {
                awaiting_pong.store(false, Ordering::Release);
            }
            Ok(Message::Text(_)) => return LoopDisposition::Terminate,
            Ok(Message::Close(_)) | Err(_) => return LoopDisposition::Detach,
        }
    }
    LoopDisposition::Detach
}
