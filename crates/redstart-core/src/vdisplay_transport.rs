//! WebSocket handshake, request builder, and encrypted binary I/O loop for `RedstartVirtualDisplayClient`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::virtual_display::{
    VDISPLAY_PROTOCOL_VERSION, VirtualDisplayCipherState, VirtualDisplayFrame,
    VirtualDisplayHandshakeKeypair, VirtualDisplayOpenHalf, VirtualDisplayRole,
    VirtualDisplaySealHalf, VirtualDisplayServerHello,
};
use redstart_protocol::{has_url_userinfo, is_secure_pty_url};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, Request};

use crate::RedstartError;
use crate::api::{CoreDisplayReticle, CoreVirtualDisplaySummary};
use crate::vdisplay_client::VirtualDisplayEventListener;

pub(crate) const VDISPLAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const VDISPLAY_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) type VdisplayWsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) fn build_vdisplay_ws_request(
    url: &str,
    token: Option<&str>,
) -> Result<Request<()>, RedstartError> {
    let trimmed = url.trim();
    if !is_secure_pty_url(trimmed) {
        return Err(RedstartError::InvalidUrl {
            reason: "Virtual Display requires encrypted wss:// or loopback ws://".to_owned(),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("wss://") && !lower.starts_with("ws://") {
        return Err(RedstartError::InvalidUrl {
            reason: "Virtual Display URL must use ws:// (loopback) or wss://".to_owned(),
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

pub(crate) async fn perform_vdisplay_handshake(
    ws_stream: &mut VdisplayWsStream,
    display_id: String,
    max_fps: u8,
    quality: u8,
) -> Result<(VirtualDisplayCipherState, String, CoreVirtualDisplaySummary), RedstartError> {
    let kp = VirtualDisplayHandshakeKeypair::generate().map_err(|e| {
        RedstartError::ConnectionFailed {
            reason: e.to_string(),
        }
    })?;
    let client_hello = kp.build_client_hello(display_id, Some(max_fps), Some(quality));
    let hello_json =
        serde_json::to_string(&client_hello).map_err(|e| RedstartError::ConnectionFailed {
            reason: e.to_string(),
        })?;
    tokio::time::timeout(
        VDISPLAY_WRITE_TIMEOUT,
        ws_stream.send(WsMsg::Text(hello_json.into())),
    )
    .await
    .map_err(|_| RedstartError::ConnectionFailed {
        reason: "timed out sending client_hello".to_owned(),
    })?
    .map_err(|e| RedstartError::ConnectionFailed {
        reason: e.to_string(),
    })?;

    let raw_reply = tokio::time::timeout(VDISPLAY_CONNECT_TIMEOUT, ws_stream.next())
        .await
        .map_err(|_| RedstartError::ConnectionFailed {
            reason: "timed out waiting for server_hello".to_owned(),
        })?
        .ok_or_else(|| RedstartError::ConnectionFailed {
            reason: "server closed before server_hello".to_owned(),
        })?
        .map_err(|e| RedstartError::ConnectionFailed {
            reason: e.to_string(),
        })?;
    let WsMsg::Text(reply_text) = raw_reply else {
        return Err(RedstartError::ConnectionFailed {
            reason: "expected text server_hello".to_owned(),
        });
    };
    let reply_val: serde_json::Value =
        serde_json::from_str(reply_text.as_str()).map_err(|_| RedstartError::ConnectionFailed {
            reason: "malformed server_hello JSON".to_owned(),
        })?;
    if reply_val.get("type").and_then(serde_json::Value::as_str) == Some("error") {
        let msg = reply_val
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("handshake rejected");
        return Err(RedstartError::ConnectionFailed {
            reason: msg.to_owned(),
        });
    }
    let server_hello: VirtualDisplayServerHello =
        serde_json::from_value(reply_val).map_err(|_| RedstartError::ConnectionFailed {
            reason: "invalid server_hello payload".to_owned(),
        })?;
    if server_hello.v != VDISPLAY_PROTOCOL_VERSION {
        return Err(RedstartError::ConnectionFailed {
            reason: format!("unsupported virtual display version {}", server_hello.v),
        });
    }

    let (cipher, fingerprint) = kp
        .finish(
            VirtualDisplayRole::Client,
            &server_hello.pub_key,
            &server_hello.salt,
        )
        .map_err(|e| RedstartError::ConnectionFailed {
            reason: e.to_string(),
        })?;
    if fingerprint != server_hello.fingerprint {
        return Err(RedstartError::ConnectionFailed {
            reason: "E2EE handshake fingerprint mismatch".to_owned(),
        });
    }
    Ok((
        cipher,
        fingerprint,
        CoreVirtualDisplaySummary::from(server_hello.session),
    ))
}

pub(crate) async fn run_vdisplay_io(
    ws_stream: VdisplayWsStream,
    mut seal: VirtualDisplaySealHalf,
    mut open: VirtualDisplayOpenHalf,
    mut outbound_rx: mpsc::Receiver<VirtualDisplayFrame>,
    listener: Arc<dyn VirtualDisplayEventListener>,
    epoch: Arc<AtomicU64>,
    my_epoch: u64,
) {
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut close_reason = "disconnected".to_owned();

    loop {
        tokio::select! {
            maybe_out = outbound_rx.recv() => {
                let Some(frame) = maybe_out else { break };
                let is_close = matches!(frame, VirtualDisplayFrame::Closed { .. });
                let Ok(wire) = seal.seal_frame(&frame) else { break };
                if tokio::time::timeout(
                    VDISPLAY_WRITE_TIMEOUT,
                    ws_tx.send(WsMsg::Binary(wire.into())),
                )
                .await
                .is_err()
                {
                    break;
                }
                if is_close {
                    "closed by user".clone_into(&mut close_reason);
                    break;
                }
            }
            maybe_in = ws_rx.next() => {
                let Some(Ok(msg)) = maybe_in else { break };
                match msg {
                    WsMsg::Binary(bytes) => {
                        let frame = match open.open_frame(&bytes) {
                            Ok(f) => f,
                            Err(err) => {
                                if epoch.load(Ordering::SeqCst) == my_epoch {
                                    listener.on_error(err.to_string());
                                }
                                break;
                            }
                        };
                        if epoch.load(Ordering::SeqCst) != my_epoch {
                            break;
                        }
                        if dispatch_inbound_frame(frame, &listener, &mut close_reason) {
                            break;
                        }
                    }
                    WsMsg::Ping(payload) => {
                        if tokio::time::timeout(
                            VDISPLAY_WRITE_TIMEOUT,
                            ws_tx.send(WsMsg::Pong(payload)),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    WsMsg::Close(_) => break,
                    _ => {}
                }
            }
        }
    }

    if epoch.load(Ordering::SeqCst) == my_epoch {
        listener.on_closed(close_reason);
    }
}

fn dispatch_inbound_frame(
    frame: VirtualDisplayFrame,
    listener: &Arc<dyn VirtualDisplayEventListener>,
    close_reason: &mut String,
) -> bool {
    match frame {
        VirtualDisplayFrame::VideoFrame {
            format,
            width,
            height,
            seq,
            payload,
        } => {
            listener.on_frame(width, height, seq, format.mime_type().to_owned(), payload);
            false
        }
        VirtualDisplayFrame::State { summary } => {
            listener.on_state_changed(CoreVirtualDisplaySummary::from(summary));
            false
        }
        VirtualDisplayFrame::Reticle(reticle) => {
            listener.on_reticle(CoreDisplayReticle::from(reticle));
            false
        }
        VirtualDisplayFrame::Error { message } => {
            listener.on_error(message);
            false
        }
        VirtualDisplayFrame::Closed { reason } => {
            *close_reason = reason;
            true
        }
        VirtualDisplayFrame::Keepalive
        | VirtualDisplayFrame::Input(_)
        | VirtualDisplayFrame::Control { .. }
        | VirtualDisplayFrame::Resize { .. } => false,
    }
}
