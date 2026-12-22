//! E2EE WebSocket handshake, Ping/Pong liveness tracking, and bidirectional binary frame loop
//! for `/ws/vdisplay`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::virtual_display::{
    VDISPLAY_PROTOCOL_VERSION, VirtualDisplayClientHello, VirtualDisplayFrame,
    VirtualDisplayHandshakeKeypair, VirtualDisplayOpenHalf, VirtualDisplayRole,
    VirtualDisplaySealHalf, VirtualDisplayServerHello,
};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};

use crate::vdisplay_backend::CapturedFrame;
use crate::vdisplay_manager::{
    AttachedViewer, DisplayEvent, VirtualDisplayManager, captured_to_wire_frame,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

enum OutboundDirect {
    Frame(VirtualDisplayFrame),
    Pong(Vec<u8>),
}

pub(crate) async fn handle_vdisplay_socket(mut socket: WebSocket, mgr: Arc<VirtualDisplayManager>) {
    let hello = match read_client_hello(&mut socket).await {
        Ok(h) => h,
        Err(msg) => {
            send_plaintext_error(&mut socket, &msg).await;
            return;
        }
    };
    let display_id = hello.display_id.clone();

    let Ok(server_kp) = VirtualDisplayHandshakeKeypair::generate() else {
        send_plaintext_error(&mut socket, "CSPRNG failure during handshake").await;
        return;
    };
    let server_pub = server_kp.pub_key_b64();
    let server_salt = server_kp.salt_b64();
    let (cipher, fingerprint) =
        match server_kp.finish(VirtualDisplayRole::Server, &hello.pub_key, &hello.salt) {
            Ok(res) => res,
            Err(err) => {
                send_plaintext_error(&mut socket, &format!("handshake crypto error: {err}")).await;
                return;
            }
        };

    let AttachedViewer {
        summary,
        latest_frame,
        frame_rx,
        event_rx,
    } = match mgr.attach_viewer(&display_id) {
        Ok(attached) => attached,
        Err(err) => {
            send_plaintext_error(&mut socket, &err).await;
            return;
        }
    };

    let server_hello = VirtualDisplayServerHello {
        msg_type: "server_hello".to_owned(),
        v: VDISPLAY_PROTOCOL_VERSION,
        pub_key: server_pub,
        salt: server_salt,
        fingerprint: fingerprint.clone(),
        session: summary,
    };
    let Ok(hello_json) = serde_json::to_string(&server_hello) else {
        mgr.detach_viewer(&display_id, false);
        return;
    };
    if tokio::time::timeout(
        WS_WRITE_TIMEOUT,
        socket.send(Message::Text(hello_json.into())),
    )
    .await
    .is_err()
    {
        mgr.detach_viewer(&display_id, false);
        return;
    }

    info!(
        display_id = %display_id,
        fingerprint = %fingerprint,
        "Virtual Display E2EE viewer attached"
    );

    let (mut seal, open) = cipher.into_split();
    if let Some(frame) = latest_frame {
        let Ok(wire) = seal.seal_frame(&captured_to_wire_frame(&frame)) else {
            mgr.detach_viewer(&display_id, false);
            return;
        };
        if tokio::time::timeout(WS_WRITE_TIMEOUT, socket.send(Message::Binary(wire.into())))
            .await
            .is_err()
        {
            mgr.detach_viewer(&display_id, false);
            return;
        }
    }

    let unresponsive = run_vdisplay_stream_loops(
        socket,
        seal,
        open,
        Arc::clone(&mgr),
        display_id.clone(),
        frame_rx,
        event_rx,
    )
    .await;
    mgr.detach_viewer(&display_id, !unresponsive);
    info!(
        display_id = %display_id,
        unresponsive,
        "Virtual Display E2EE viewer detached"
    );
}

async fn send_ws_timed(
    ws_tx: &mut SplitSink<WebSocket, Message>,
    msg: Message,
) -> Result<(), bool> {
    match tokio::time::timeout(WS_WRITE_TIMEOUT, ws_tx.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(false),
        Err(_) => Err(true),
    }
}

async fn run_vdisplay_stream_loops(
    socket: WebSocket,
    seal: VirtualDisplaySealHalf,
    open: VirtualDisplayOpenHalf,
    mgr: Arc<VirtualDisplayManager>,
    display_id: String,
    frame_rx: broadcast::Receiver<Arc<CapturedFrame>>,
    event_rx: broadcast::Receiver<DisplayEvent>,
) -> bool {
    let (ws_tx, ws_rx) = socket.split();
    let (direct_tx, direct_rx) = mpsc::channel::<OutboundDirect>(16);
    let awaiting_pong = Arc::new(AtomicBool::new(false));
    let ping_interval = mgr.ws_ping_interval();

    let mut out_task = tokio::spawn(run_outbound_loop(
        ws_tx,
        seal,
        display_id.clone(),
        ping_interval,
        Arc::clone(&awaiting_pong),
        direct_rx,
        frame_rx,
        event_rx,
    ));

    let mut in_task = tokio::spawn(run_inbound_loop(
        ws_rx,
        open,
        mgr,
        display_id,
        direct_tx,
        awaiting_pong,
    ));

    tokio::select! {
        res = &mut out_task => {
            in_task.abort();
            res.unwrap_or(false)
        }
        _ = &mut in_task => {
            out_task.abort();
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_outbound_loop(
    mut ws_tx: SplitSink<WebSocket, Message>,
    mut seal: VirtualDisplaySealHalf,
    display_id: String,
    ping_interval: Duration,
    awaiting_pong: Arc<AtomicBool>,
    mut direct_rx: mpsc::Receiver<OutboundDirect>,
    mut frame_rx: broadcast::Receiver<Arc<CapturedFrame>>,
    mut event_rx: broadcast::Receiver<DisplayEvent>,
) -> bool {
    let mut ping = tokio::time::interval(ping_interval);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping.tick().await;
    loop {
        let next_msg: Option<OutboundDirect> = tokio::select! {
            _ = ping.tick() => {
                if awaiting_pong.swap(true, Ordering::AcqRel) {
                    warn!(
                        display_id = %display_id,
                        "Virtual Display viewer missed WebSocket Pong liveness deadline; detaching"
                    );
                    let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, ws_tx.close()).await;
                    return true;
                }
                if let Err(timed_out) =
                    send_ws_timed(&mut ws_tx, Message::Ping(Vec::new().into())).await
                {
                    return timed_out;
                }
                continue;
            }
            maybe_direct = direct_rx.recv() => maybe_direct,
            res = frame_rx.recv() => match res {
                Ok(frame) => Some(OutboundDirect::Frame(captured_to_wire_frame(&frame))),
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => None,
            },
            ev = event_rx.recv() => match ev {
                Ok(DisplayEvent::State(summary)) => {
                    Some(OutboundDirect::Frame(VirtualDisplayFrame::State { summary }))
                }
                Ok(DisplayEvent::Reticle(reticle)) => {
                    Some(OutboundDirect::Frame(VirtualDisplayFrame::Reticle(reticle)))
                }
                Ok(DisplayEvent::Closed(reason)) => {
                    if let Ok(wire) = seal.seal_frame(&VirtualDisplayFrame::Closed { reason }) {
                        let _ = send_ws_timed(&mut ws_tx, Message::Binary(wire.into())).await;
                    }
                    return false;
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => None,
            },
        };
        let Some(item) = next_msg else {
            return false;
        };
        let ws_msg = match item {
            OutboundDirect::Pong(payload) => Message::Pong(payload.into()),
            OutboundDirect::Frame(frame) => {
                let Ok(wire) = seal.seal_frame(&frame) else {
                    return false;
                };
                Message::Binary(wire.into())
            }
        };
        if let Err(timed_out) = send_ws_timed(&mut ws_tx, ws_msg).await {
            return timed_out;
        }
    }
}

async fn run_inbound_loop(
    mut ws_rx: SplitStream<WebSocket>,
    mut open: VirtualDisplayOpenHalf,
    mgr: Arc<VirtualDisplayManager>,
    display_id: String,
    direct_tx: mpsc::Sender<OutboundDirect>,
    awaiting_pong: Arc<AtomicBool>,
) {
    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Binary(bytes) => {
                let Ok(frame) = open.open_frame(&bytes) else {
                    break;
                };
                awaiting_pong.store(false, Ordering::Release);
                if handle_inbound_frame(frame, &mgr, &display_id, &direct_tx).await {
                    break;
                }
            }
            Message::Ping(payload) => {
                awaiting_pong.store(false, Ordering::Release);
                if direct_tx
                    .try_send(OutboundDirect::Pong(payload.to_vec()))
                    .is_err()
                {
                    break;
                }
            }
            Message::Pong(_) => {
                awaiting_pong.store(false, Ordering::Release);
            }
            Message::Close(_) => break,
            Message::Text(_) => {}
        }
    }
}

async fn handle_inbound_frame(
    frame: VirtualDisplayFrame,
    mgr: &Arc<VirtualDisplayManager>,
    display_id: &str,
    direct_tx: &mpsc::Sender<OutboundDirect>,
) -> bool {
    match frame {
        VirtualDisplayFrame::Input(event) => {
            if let Err(err) = mgr.dispatch_human_input(display_id, event).await {
                let _ = direct_tx.try_send(OutboundDirect::Frame(VirtualDisplayFrame::Error {
                    message: err,
                }));
            }
            false
        }
        VirtualDisplayFrame::Control { mode } => {
            if let Err(err) = mgr.set_control_mode(display_id, mode, None).await {
                let _ = direct_tx.try_send(OutboundDirect::Frame(VirtualDisplayFrame::Error {
                    message: err,
                }));
            }
            false
        }
        VirtualDisplayFrame::Resize { width, height } => {
            if let Err(err) = mgr.resize_session(display_id, width, height).await {
                let _ = direct_tx.try_send(OutboundDirect::Frame(VirtualDisplayFrame::Error {
                    message: err,
                }));
            }
            false
        }
        VirtualDisplayFrame::Closed { reason } => {
            let mgr_close = Arc::clone(mgr);
            let id_close = display_id.to_owned();
            let close_task = tokio::spawn(async move {
                let _ = mgr_close.close_session(&id_close, &reason).await;
            });
            let _ = close_task.await;
            true
        }
        _ => false,
    }
}

async fn read_client_hello(socket: &mut WebSocket) -> Result<VirtualDisplayClientHello, String> {
    let raw = tokio::time::timeout(HANDSHAKE_TIMEOUT, socket.next())
        .await
        .map_err(|_| "timed out waiting for client_hello".to_owned())?
        .ok_or_else(|| "WebSocket closed before client_hello".to_owned())?
        .map_err(|e| format!("WebSocket read error: {e}"))?;
    let Message::Text(text) = raw else {
        return Err("expected JSON text client_hello frame".to_owned());
    };
    let hello: VirtualDisplayClientHello =
        serde_json::from_str(&text).map_err(|_| "malformed client_hello JSON".to_owned())?;
    if hello.msg_type != "client_hello" {
        return Err("unexpected handshake message type".to_owned());
    }
    if hello.v != VDISPLAY_PROTOCOL_VERSION {
        return Err(format!("unsupported virtual display version {}", hello.v));
    }
    if hello.display_id.trim().is_empty() {
        return Err("missing display_id in client_hello".to_owned());
    }
    Ok(hello)
}

async fn send_plaintext_error(socket: &mut WebSocket, message: &str) {
    let payload = json!({ "type": "error", "message": message }).to_string();
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        socket.send(Message::Text(payload.into())),
    )
    .await;
    let _ = socket.close().await;
}
