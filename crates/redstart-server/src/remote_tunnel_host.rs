//! Host B remote-agent tunnel WebSocket endpoint (`GET /api/fleet/remote-tunnel`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::auth::{AuthPrincipal, CapabilitySet, RequestAuth};
use crate::remote_tunnel_host_core::{
    DEFAULT_KEEPALIVE_INTERVAL, DEFAULT_KEEPALIVE_TIMEOUT, DEFAULT_RECONNECT_GRACE, WsRpcOutcome,
};
use crate::remote_tunnel_host_mcp::{prepare_acp_in_for_host_agent, remote_ws_mcp_handler};
use crate::remote_tunnel_host_registry::HostTunnelSession;
pub use crate::remote_tunnel_host_registry::RemoteTunnelHostRegistry;
use crate::remote_tunnel_proto::{
    MAX_TUNNEL_FRAME_BYTES, REMOTE_TUNNEL_PROTOCOL_VERSION, TunnelFrame, encode_tunnel_frame,
    parse_tunnel_frame,
};
use crate::server::RouterState;

const MAX_TUNNEL_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;
const TUNNEL_OUTBOUND_QUEUE: usize = 256;

#[derive(Debug, Deserialize)]
struct RemoteTunnelQuery {
    agent: String,
}

/// Mounts the Host B remote-tunnel WS endpoint and loopback reverse-workspace MCP routes.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/fleet/remote-tunnel", get(remote_tunnel_ws_handler))
        .route(
            "/acp/api/fleet/remote-tunnel",
            get(remote_tunnel_ws_handler),
        )
        .route("/mcp/remote-ws/{mcp_token}", post(remote_ws_mcp_handler))
        .route(
            "/acp/mcp/remote-ws/{mcp_token}",
            post(remote_ws_mcp_handler),
        )
}

fn principal_owner_key(auth: &AuthPrincipal) -> String {
    format!(
        "{:?}:{:?}:{:?}:{:?}",
        auth.kind, auth.login, auth.stable_id, auth.node_name
    )
}

async fn remote_tunnel_ws_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<RemoteTunnelQuery>,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> axum::response::Response {
    // Strictly server-to-server: block browser Origin headers to prevent CSWSH.
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(resp) = auth.require_json(CapabilitySet::FLEET_EXEC.union(CapabilitySet::SESSIONS)) {
        return resp.into_response();
    }
    let Ok(ws) = ws else {
        return (
            StatusCode::UPGRADE_REQUIRED,
            Json(json!({"error": "WebSocket upgrade required"})),
        )
            .into_response();
    };
    let agent_id = query.agent.trim().to_owned();
    let Some(agent) = state.app.registry.get_or_spawn_local(&agent_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("unknown local agent `{agent_id}`")})),
        )
            .into_response();
    };
    let owner_principal = principal_owner_key(&auth);
    let registry = state.remote_tunnels.clone();

    ws.max_message_size(MAX_TUNNEL_FRAME_BYTES)
        .max_frame_size(MAX_TUNNEL_WS_FRAME_BYTES)
        .on_upgrade(move |socket| {
            handle_host_tunnel_socket(socket, registry, agent_id, owner_principal, agent)
        })
}

async fn handle_host_tunnel_socket(
    mut socket: WebSocket,
    registry: RemoteTunnelHostRegistry,
    agent_id: String,
    owner_principal: String,
    agent: AgentHandle,
) {
    let Some((tunnel_id, after_seq, cwd_label)) = read_initial_hello(&mut socket, &agent_id).await
    else {
        return;
    };

    let session = match registry.get_or_create(&tunnel_id, &agent_id, &owner_principal, agent) {
        Ok(s) => s,
        Err(err) => {
            send_error_frame(&mut socket, "tunnel_rejected", err).await;
            return;
        }
    };
    let (out_tx, mut out_rx) = mpsc::channel::<TunnelFrame>(TUNNEL_OUTBOUND_QUEUE);
    let Some((link_gen, initial_frames)) = session.core.attach_link(after_seq, out_tx) else {
        send_error_frame(
            &mut socket,
            "tunnel_closed",
            "tunnel session already expired; reconnect with a fresh tunnel_id".to_owned(),
        )
        .await;
        return;
    };
    info!(%tunnel_id, %agent_id, link_gen, after_seq, "Host B attached remote-agent tunnel");
    let (mut ws_tx, mut ws_rx) = socket.split();
    for frame in initial_frames {
        if !send_sink_frame(&mut ws_tx, &frame).await {
            detach_and_arm_grace(registry, tunnel_id, session, link_gen);
            return;
        }
    }
    run_host_tunnel_loop(
        &registry,
        &tunnel_id,
        &session,
        &cwd_label,
        &mut ws_tx,
        &mut ws_rx,
        &mut out_rx,
    )
    .await;
    detach_and_arm_grace(registry, tunnel_id, session, link_gen);
}

async fn send_error_frame(socket: &mut WebSocket, code: &str, message: String) {
    let _ = send_ws_frame(
        socket,
        &TunnelFrame::Error {
            code: code.to_owned(),
            message,
        },
    )
    .await;
}

async fn send_sink_frame(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    frame: &TunnelFrame,
) -> bool {
    let raw = match encode_tunnel_frame(frame) {
        Ok(raw) => raw,
        Err(err) => {
            warn!(error = %err, "Failed encoding outbound Host B tunnel frame; closing link");
            return false;
        }
    };
    ws_tx.send(Message::Text(raw.into())).await.is_ok()
}

async fn run_host_tunnel_loop(
    registry: &RemoteTunnelHostRegistry,
    tunnel_id: &str,
    session: &Arc<HostTunnelSession>,
    cwd_label: &str,
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    ws_rx: &mut futures_util::stream::SplitStream<WebSocket>,
    out_rx: &mut mpsc::Receiver<TunnelFrame>,
) {
    let mut keepalive = tokio::time::interval(DEFAULT_KEEPALIVE_INTERVAL);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.tick().await;
    let mut last_inbound = Instant::now();
    loop {
        tokio::select! {
            outbound = out_rx.recv() => {
                let Some(frame) = outbound else { break; };
                if !send_sink_frame(ws_tx, &frame).await { break; }
            }
            _ = keepalive.tick() => {
                if last_inbound.elapsed() > DEFAULT_KEEPALIVE_TIMEOUT {
                    warn!(%tunnel_id, "Host B remote tunnel keepalive timeout; closing stale link");
                    break;
                }
                if !send_sink_frame(ws_tx, &TunnelFrame::Ping { ts_ms: now_ms() }).await { break; }
            }
            inbound = ws_rx.next() => match inbound {
                Some(Ok(Message::Text(text))) => {
                    last_inbound = Instant::now();
                    if !dispatch_host_text(registry, tunnel_id, session, cwd_label, ws_tx, &text).await {
                        break;
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    last_inbound = Instant::now();
                    let _ = ws_tx.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) => last_inbound = Instant::now(),
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            }
        }
    }
}

async fn dispatch_host_text(
    registry: &RemoteTunnelHostRegistry,
    tunnel_id: &str,
    session: &Arc<HostTunnelSession>,
    cwd_label: &str,
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    text: &str,
) -> bool {
    match parse_tunnel_frame(text) {
        Ok(TunnelFrame::Ping { ts_ms }) => {
            send_sink_frame(ws_tx, &TunnelFrame::Pong { ts_ms }).await
        }
        Ok(frame) => {
            handle_host_inbound_frame(registry, session, frame, cwd_label).await;
            true
        }
        Err(err) => {
            warn!(%tunnel_id, error = %err, "Ignoring malformed tunnel frame");
            true
        }
    }
}

async fn read_initial_hello(
    socket: &mut WebSocket,
    expected_agent_id: &str,
) -> Option<(String, u64, String)> {
    let Ok(Some(Ok(Message::Text(text)))) =
        tokio::time::timeout(Duration::from_secs(10), socket.next()).await
    else {
        return None;
    };
    match parse_tunnel_frame(&text) {
        Ok(TunnelFrame::Hello {
            tunnel_id,
            agent_id,
            after_seq,
            workspace_cwd_label,
            protocol_version,
            ..
        }) if is_valid_tunnel_id(&tunnel_id)
            && protocol_version == REMOTE_TUNNEL_PROTOCOL_VERSION
            && agent_id.eq_ignore_ascii_case(expected_agent_id) =>
        {
            Some((tunnel_id, after_seq, workspace_cwd_label))
        }
        Ok(_) => {
            let _ = send_ws_frame(
                socket,
                &TunnelFrame::Error {
                    code: "expected_hello".to_owned(),
                    message: "first tunnel frame must be valid matching `hello`".to_owned(),
                },
            )
            .await;
            None
        }
        Err(err) => {
            let _ = send_ws_frame(
                socket,
                &TunnelFrame::Error {
                    code: "bad_frame".to_owned(),
                    message: err.to_string(),
                },
            )
            .await;
            None
        }
    }
}

fn detach_and_arm_grace(
    registry: RemoteTunnelHostRegistry,
    tunnel_id: String,
    session: Arc<HostTunnelSession>,
    link_gen: u64,
) {
    if !session.core.detach_link(link_gen) {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(DEFAULT_RECONNECT_GRACE).await;
        if registry.expire_if_disconnected(&tunnel_id, &session, link_gen) {
            info!(%tunnel_id, "Expired disconnected remote-agent tunnel after grace period");
        }
    });
}

async fn handle_host_inbound_frame(
    registry: &RemoteTunnelHostRegistry,
    session: &HostTunnelSession,
    frame: TunnelFrame,
    cwd_label: &str,
) {
    match frame {
        TunnelFrame::AcpIn { line } => {
            if let Some((rewritten, wire_id)) =
                prepare_acp_in_for_host_agent(registry, session, line, cwd_label)
                && let Err(err) = session.agent.send_line(rewritten).await
            {
                if let Some(wid) = wire_id {
                    let _ = session.remove_pending_req(&wid);
                }
                warn!(error = %err, "Failed forwarding AcpIn to Host B agent");
            }
        }
        TunnelFrame::AcpAck { seq } => session.core.handle_acp_ack(seq),
        TunnelFrame::WsRpcRes {
            rpc_id,
            ok,
            content,
            error,
        } => {
            session
                .core
                .handle_ws_rpc_res(&rpc_id, WsRpcOutcome { ok, content, error });
        }
        _ => {}
    }
}

async fn send_ws_frame(socket: &mut WebSocket, frame: &TunnelFrame) -> Result<(), ()> {
    let raw = encode_tunnel_frame(frame).map_err(|_| ())?;
    socket.send(Message::Text(raw.into())).await.map_err(|_| ())
}

fn is_valid_tunnel_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthKind;

    fn tagged_peer(stable_id: &str, node_name: &str) -> AuthPrincipal {
        AuthPrincipal {
            kind: AuthKind::TailscalePeer,
            peer_is_loopback: false,
            capabilities: CapabilitySet::HOST_PEER_DEFAULT,
            login: None,
            node_name: Some(node_name.to_owned()),
            stable_id: Some(stable_id.to_owned()),
            tags: vec!["tag:redstart".to_owned()],
            role: Some("host"),
        }
    }

    #[test]
    fn tagged_tailscale_peers_have_distinct_owner_keys() {
        let peer_a = tagged_peer("node-A", "host-a.example.ts.net");
        let peer_a_reconnect = tagged_peer("node-A", "host-a.example.ts.net");
        let peer_c = tagged_peer("node-C", "host-c.example.ts.net");
        let empty_stable_alpha = tagged_peer("", "host-c.example.ts.net");
        let empty_stable_beta = tagged_peer("", "host-d.example.ts.net");

        assert_eq!(
            principal_owner_key(&peer_a),
            principal_owner_key(&peer_a_reconnect)
        );
        assert_ne!(principal_owner_key(&peer_a), principal_owner_key(&peer_c));
        assert_ne!(
            principal_owner_key(&empty_stable_alpha),
            principal_owner_key(&empty_stable_beta)
        );
    }

    #[tokio::test]
    async fn distinct_tagged_peers_cannot_hijack_existing_tunnel() {
        let registry = RemoteTunnelHostRegistry::default();
        let agent = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
        let owner_a = principal_owner_key(&tagged_peer("node-A", "host-a.example.ts.net"));
        let owner_c = principal_owner_key(&tagged_peer("node-C", "host-c.example.ts.net"));

        let sess = registry
            .get_or_create("tun-shared", "agent-1", &owner_a, agent.clone())
            .expect("host A opens tunnel");
        let reclaimed = registry
            .get_or_create("tun-shared", "agent-1", &owner_a, agent.clone())
            .expect("host A reconnects to own tunnel");
        assert_eq!(sess.instance_id, reclaimed.instance_id);

        let err = registry
            .get_or_create("tun-shared", "agent-1", &owner_c, agent.clone())
            .err()
            .expect("peer C must be rejected");
        assert!(
            err.contains("different principal"),
            "unexpected error: {err}"
        );

        sess.teardown();
        agent.shutdown();
    }
}
