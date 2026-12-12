//! Host A outbound multiplexed WebSocket tunnel supervisor (`supervise_remote_tunnel`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Mutex as AsyncMutex, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tracing::{info, warn};

use crate::agent_supervisor_state::SupervisorState;
use crate::fleet_client::peer_endpoint_url;
use crate::fleet_store::FleetPeerRecord;
use crate::remote_agent_catalog::{
    RemoteAgentSpec, bind_created_session_cwd, fail_unsent_acp_in, track_session_cwd_from_outbound,
};
use crate::remote_tunnel_client_core::ClientTunnelCore;
use crate::remote_tunnel_host_core::{DEFAULT_KEEPALIVE_INTERVAL, DEFAULT_KEEPALIVE_TIMEOUT};
use crate::remote_tunnel_proto::{
    REMOTE_TUNNEL_PROTOCOL_VERSION, TunnelFrame, encode_tunnel_frame, parse_tunnel_frame,
};
use crate::remote_ws_exec::RemoteWsExecutor;
use crate::terminal::TerminalManager;

const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(8);
const ACK_BATCH_INTERVAL: u64 = 16;

fn is_shutdown(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow() || rx.has_changed().is_err()
}

fn random_tunnel_id() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Converts a peer HTTP(S) endpoint URL into a WS(S) URL for `/api/fleet/remote-tunnel`.
///
/// # Errors
/// Returns an error if the peer base URL cannot be normalized.
pub fn build_peer_tunnel_ws_url(
    peer: &FleetPeerRecord,
    remote_agent_id: &str,
    tunnel_id: &str,
    after_seq: u64,
) -> Result<String> {
    let path = format!(
        "/api/fleet/remote-tunnel?agent={}&tunnel_id={}&after_seq={after_seq}",
        crate::fleet_client::encode_uri_segment(remote_agent_id),
        crate::fleet_client::encode_uri_segment(tunnel_id),
    );
    let http_url = peer_endpoint_url(peer, &path)?;
    if let Some(rest) = http_url.strip_prefix("https://") {
        Ok(format!("wss://{rest}"))
    } else if let Some(rest) = http_url.strip_prefix("http://") {
        Ok(format!("ws://{rest}"))
    } else {
        Err(anyhow!("unsupported peer URL scheme for remote tunnel"))
    }
}

/// Supervises a persistent outbound multiplexed WebSocket tunnel to Host B's ACP agent.
pub(crate) async fn supervise_remote_tunnel(
    spec: RemoteAgentSpec,
    stdin_rx: Arc<AsyncMutex<mpsc::Receiver<String>>>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut restart_rx: watch::Receiver<u64>,
    st: SupervisorState,
) {
    let mut tunnel_id = random_tunnel_id();
    let executor = RemoteWsExecutor::new(spec.default_cwd.clone());
    let mut client_core = ClientTunnelCore::new(Arc::new(executor.clone()));
    let pending_create_cwds: Arc<Mutex<HashMap<String, PathBuf>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let mut backoff = Duration::from_secs(1);
    let mut has_connected_once = false;
    let reset_for_restart =
        |tid: &mut String, core: &mut ClientTunnelCore, bo: &mut Duration, conn: &mut bool| {
            core.cancel_all_in_flight();
            pending_create_cwds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
            executor.clear_session_cwds();
            st.reset_child_state();
            *tid = random_tunnel_id();
            *core = ClientTunnelCore::new(Arc::new(executor.clone()));
            *bo = Duration::from_secs(1);
            *conn = false;
        };

    loop {
        if is_shutdown(&shutdown_rx) {
            break;
        }
        let _ = restart_rx.borrow_and_update();
        let term_mgr = TerminalManager::default();
        let outcome = run_tunnel_once(
            &spec,
            &tunnel_id,
            &executor,
            &client_core,
            &pending_create_cwds,
            &stdin_rx,
            &mut shutdown_rx,
            &mut restart_rx,
            &term_mgr,
            &st,
            &mut has_connected_once,
        )
        .await;
        client_core.set_outbound(None);
        st.mark_running(false);
        term_mgr.close().await;

        match outcome {
            TunnelOutcome::Shutdown => break,
            TunnelOutcome::RestartRequested => {
                reset_for_restart(
                    &mut tunnel_id,
                    &mut client_core,
                    &mut backoff,
                    &mut has_connected_once,
                );
                continue;
            }
            TunnelOutcome::Disconnected { was_connected, err } => {
                if was_connected {
                    backoff = Duration::from_secs(1);
                }
                if let Some(err) = err {
                    warn!(agent_id = %spec.id, remote_host = %spec.remote_host_name, error = %err, "Remote-agent tunnel disconnected; will reconnect");
                }
            }
        }
        if is_shutdown(&shutdown_rx) {
            break;
        }
        let delay = backoff;
        backoff = (backoff * 2).min(MAX_RECONNECT_BACKOFF);
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            changed = restart_rx.changed() => {
                if changed.is_ok() {
                    reset_for_restart(&mut tunnel_id, &mut client_core, &mut backoff, &mut has_connected_once);
                }
            }
        }
    }
    client_core.cancel_all_in_flight();
    st.reset_child_state();
}

enum TunnelOutcome {
    Shutdown,
    RestartRequested,
    Disconnected {
        was_connected: bool,
        err: Option<anyhow::Error>,
    },
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_and_handshake(
    spec: &RemoteAgentSpec,
    tunnel_id: &str,
    after_seq: u64,
    cwd_label: String,
) -> Result<(WsStream, bool, u64)> {
    let ws_url = build_peer_tunnel_ws_url(&spec.peer, &spec.remote_agent_id, tunnel_id, after_seq)?;
    let mut req = ws_url
        .as_str()
        .into_client_request()
        .map_err(|err| anyhow!("invalid remote tunnel WS request: {err}"))?;
    if let Some(tok) = spec
        .peer
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(val) = HeaderValue::from_str(&format!("Bearer {tok}"))
    {
        req.headers_mut().insert("authorization", val);
    }
    if !spec.self_host_id.is_empty()
        && let Ok(val) = HeaderValue::from_str(&spec.self_host_id)
    {
        req.headers_mut().insert("x-redstart-peer-id", val);
    }

    let (mut ws_stream, _) = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| anyhow!("remote tunnel connect timed out"))?
    .map_err(|err| anyhow!("remote tunnel connect failed: {err}"))?;

    let hello = TunnelFrame::Hello {
        tunnel_id: tunnel_id.to_owned(),
        host_id: spec.self_host_id.clone(),
        host_name: spec.self_host_name.clone(),
        agent_id: spec.remote_agent_id.clone(),
        workspace_cwd_label: cwd_label,
        after_seq,
        protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
    };
    let hello_raw = encode_tunnel_frame(&hello)?;
    ws_stream
        .send(Message::Text(hello_raw.into()))
        .await
        .map_err(|err| anyhow!("failed sending Hello: {err}"))?;

    match tokio::time::timeout(Duration::from_secs(10), ws_stream.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => match parse_tunnel_frame(&text) {
            Ok(TunnelFrame::HelloAck {
                resumed,
                latest_seq,
                ..
            }) => {
                info!(
                    agent_id = %spec.id, remote_host = %spec.remote_host_name,
                    %tunnel_id, resumed, latest_seq, "Connected outbound remote-agent tunnel"
                );
                Ok((ws_stream, resumed, latest_seq))
            }
            Ok(TunnelFrame::Error { code, message }) => {
                Err(anyhow!("peer rejected remote tunnel ({code}): {message}"))
            }
            _ => Err(anyhow!("unexpected handshake response from peer")),
        },
        _ => Err(anyhow!("timed out waiting for HelloAck from peer")),
    }
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::cognitive_complexity
)]
async fn run_tunnel_once(
    spec: &RemoteAgentSpec,
    tunnel_id: &str,
    executor: &RemoteWsExecutor,
    client_core: &ClientTunnelCore,
    pending_create_cwds: &Arc<Mutex<HashMap<String, PathBuf>>>,
    stdin_rx: &Arc<AsyncMutex<mpsc::Receiver<String>>>,
    shutdown_rx: &mut watch::Receiver<bool>,
    restart_rx: &mut watch::Receiver<u64>,
    term_mgr: &TerminalManager,
    st: &SupervisorState,
    has_connected_once: &mut bool,
) -> TunnelOutcome {
    let cwd_label = executor.resolve_cwd(None).to_string_lossy().into_owned();
    let (ws_stream, resumed, peer_latest_seq) = tokio::select! {
        res = connect_and_handshake(spec, tunnel_id, client_core.last_received_seq(), cwd_label) => {
            match res {
                Ok(pair) => pair,
                Err(err) => {
                    return TunnelOutcome::Disconnected {
                        was_connected: false,
                        err: Some(err),
                    };
                }
            }
        }
        changed = shutdown_rx.changed() => {
            if changed.is_err() || *shutdown_rx.borrow() {
                return TunnelOutcome::Shutdown;
            }
            return TunnelOutcome::Disconnected { was_connected: false, err: None };
        }
        changed = restart_rx.changed() => {
            return if changed.is_ok() {
                TunnelOutcome::RestartRequested
            } else {
                TunnelOutcome::Shutdown
            };
        }
    };

    let was_reconnect = *has_connected_once;
    *has_connected_once = true;
    let local_seq = client_core.last_received_seq();
    if (!resumed && (was_reconnect || local_seq > 0)) || peer_latest_seq < local_seq {
        warn!(
            agent_id = %spec.id, %tunnel_id, resumed, peer_latest_seq, local_seq,
            "Peer reset tunnel session or sequence regressed; resetting local ACP sequence state"
        );
        client_core.reset();
        pending_create_cwds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        st.reset_child_state();
    }
    let (out_tx, mut out_rx) = mpsc::channel::<TunnelFrame>(256);
    client_core.set_outbound(Some(out_tx.clone()));
    st.mark_running(true);
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut stdin_guard = stdin_rx.lock().await;
    let mut keepalive = tokio::time::interval(DEFAULT_KEEPALIVE_INTERVAL);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.tick().await;
    let mut last_inbound = Instant::now();
    let mut unacked_count = 0u64;

    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    let _ = ws_tx.send(Message::Close(None)).await;
                    return TunnelOutcome::Shutdown;
                }
            }
            changed = restart_rx.changed() => {
                if changed.is_ok() {
                    let _ = ws_tx.send(Message::Close(None)).await;
                    return TunnelOutcome::RestartRequested;
                }
            }
            _ = keepalive.tick() => {
                if last_inbound.elapsed() > DEFAULT_KEEPALIVE_TIMEOUT {
                    return TunnelOutcome::Disconnected {
                        was_connected: true,
                        err: Some(anyhow!("remote tunnel keepalive timeout")),
                    };
                }
                let ping = TunnelFrame::Ping { ts_ms: now_ms() };
                if let Ok(raw) = encode_tunnel_frame(&ping)
                    && ws_tx.send(Message::Text(raw.into())).await.is_err()
                {
                    return TunnelOutcome::Disconnected { was_connected: true, err: None };
                }
            }
            out_frame = out_rx.recv() => {
                let Some(frame) = out_frame else { break; };
                let raw = match encode_tunnel_frame(&frame) {
                    Ok(r) => r,
                    Err(err) => {
                        warn!(error = %err, "Tunnel frame failed encoding");
                        if let TunnelFrame::WsRpcRes { rpc_id, .. } = frame {
                            let fallback = TunnelFrame::WsRpcRes {
                                rpc_id,
                                ok: false,
                                content: serde_json::Value::Null,
                                error: Some(format!("response exceeded tunnel frame size limit: {err}")),
                            };
                            match encode_tunnel_frame(&fallback) {
                                Ok(r) => r,
                                Err(_) => continue,
                            }
                        } else {
                            continue;
                        }
                    }
                };
                if ws_tx.send(Message::Text(raw.into())).await.is_err() {
                    return TunnelOutcome::Disconnected { was_connected: true, err: None };
                }
            }
            maybe_line = stdin_guard.recv() => {
                let Some(line) = maybe_line else {
                    return TunnelOutcome::Shutdown;
                };
                track_session_cwd_from_outbound(&line, executor, pending_create_cwds);
                let raw = match encode_tunnel_frame(&TunnelFrame::AcpIn { line: line.clone() }) {
                    Ok(raw) => raw,
                    Err(err) => {
                        warn!(agent_id = %spec.id, error = %err, "Failed encoding outbound AcpIn tunnel frame");
                        fail_unsent_acp_in(&line, pending_create_cwds, st, &format!("Remote tunnel frame rejected: {err}"));
                        continue;
                    }
                };
                if ws_tx.send(Message::Text(raw.into())).await.is_err() {
                    fail_unsent_acp_in(&line, pending_create_cwds, st, "Remote tunnel disconnected before frame delivery");
                    return TunnelOutcome::Disconnected { was_connected: true, err: None };
                }
            }
            inbound = ws_rx.next() => {
                match inbound {
                    Some(Ok(Message::Text(text))) => {
                        last_inbound = Instant::now();
                        if let Some(err) = handle_client_inbound_text(
                            &text,
                            client_core,
                            executor,
                            pending_create_cwds,
                            &out_tx,
                            term_mgr,
                            st,
                            &mut unacked_count,
                        ) {
                            return TunnelOutcome::Disconnected {
                                was_connected: true,
                                err: Some(err),
                            };
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_inbound = Instant::now();
                        let _ = ws_tx.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Pong(_))) => last_inbound = Instant::now(),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => {
                        return TunnelOutcome::Disconnected { was_connected: true, err: None };
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    }

    TunnelOutcome::Disconnected {
        was_connected: true,
        err: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_client_inbound_text(
    text: &str,
    client_core: &ClientTunnelCore,
    executor: &RemoteWsExecutor,
    pending_create_cwds: &Arc<Mutex<HashMap<String, PathBuf>>>,
    out_tx: &mpsc::Sender<TunnelFrame>,
    term_mgr: &TerminalManager,
    st: &SupervisorState,
    unacked_count: &mut u64,
) -> Option<anyhow::Error> {
    match parse_tunnel_frame(text) {
        Ok(TunnelFrame::AcpOut { seq, line }) => {
            if let Some(accepted) = client_core.accept_acp_out(seq, line) {
                bind_created_session_cwd(&accepted, executor, pending_create_cwds);
                st.handle_stdout_line(accepted, term_mgr);
                *unacked_count += 1;
                if *unacked_count >= ACK_BATCH_INTERVAL {
                    *unacked_count = 0;
                    let _ = out_tx.try_send(TunnelFrame::AcpAck { seq });
                }
            }
            None
        }
        Ok(TunnelFrame::WsRpcReq {
            rpc_id,
            session_id,
            tool,
            args,
            idempotent,
            replay,
        }) => {
            client_core.handle_ws_rpc_req(rpc_id, session_id, tool, args, idempotent, replay);
            None
        }
        Ok(TunnelFrame::WsRpcCancel { rpc_id }) => {
            client_core.handle_ws_rpc_cancel(&rpc_id);
            None
        }
        Ok(TunnelFrame::Ping { ts_ms }) => {
            let _ = out_tx.try_send(TunnelFrame::Pong { ts_ms });
            None
        }
        Ok(TunnelFrame::Error { code, message }) => {
            Some(anyhow!("peer tunnel error ({code}): {message}"))
        }
        Ok(_) | Err(_) => None,
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
