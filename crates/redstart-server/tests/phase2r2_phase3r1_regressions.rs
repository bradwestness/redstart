//! Targeted regression tests for Phase 2 Round 2 and Phase 3 Round 1 fixes.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{FleetPeerRecord, PeerSource};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::remote_agent_catalog::RemoteAgentSpec;
use redstart_server::remote_tunnel_client_core::{ClientTunnelCore, ClientWsRpcPlan, WsRpcHandler};
use redstart_server::remote_tunnel_host_core::{
    HostTunnelCore, MAX_TUNNEL_REPLAY_FRAMES, WsRpcOutcome,
};
use redstart_server::remote_tunnel_proto::{
    MAX_TUNNEL_FRAME_BYTES, REMOTE_TUNNEL_PROTOCOL_VERSION, TunnelFrame, encode_tunnel_frame,
    parse_tunnel_frame,
};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tower::ServiceExt;

const TEST_TOKEN: &str = "phase2r2-phase3r1-test-token-0123456789";

const MOCK_ACP_PY: &str = r#"
import json, sys, time

sid_counter = 0

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        msg = json.loads(raw)
    except Exception:
        emit({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-new-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "GOT_INVALID_JSON"}
                }
            }
        })
        continue
    req_id = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}
    if method is None and req_id is not None:
        emit({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-new-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": f"GOT_AGENT_REPLY:{req_id}"}
                }
            }
        })
        continue
    if method == "initialize":
        emit({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-acp", "version": "1.0"},
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"close": {}}
                }
            }
        })
    elif method == "session/new":
        sid_counter += 1
        emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": f"s-new-{sid_counter}"}})
    elif method == "session/list":
        emit({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessions": [
                    {"sessionId": "host-b-local-secret-1", "title": "Local secret"},
                    {"sessionId": "s-new-1", "title": "Owned remote session"}
                ],
                "nextCursor": "cursor-page-2"
            }
        })
    elif method == "session/load":
        sid = params.get("sessionId")
        if sid == "s-hang-load":
            # Intentionally never reply so /open times out.
            continue
        emit({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/prompt":
        sid = params.get("sessionId")
        prompt_text = ""
        for blk in params.get("prompt") or []:
            if isinstance(blk, dict) and blk.get("type") == "text":
                prompt_text += blk.get("text", "")
        if "LAG_FLOOD" in prompt_text:
            # Emit > 512 session/update frames (exceeding broadcast capacity 512) before replying,
            # ending with a distinct tail marker that must be flushed before the prompt reply.
            for idx in range(600):
                emit({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": f"chunk-{idx} "}
                        }
                    }
                })
            emit({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "TAIL_MARKER_BEFORE_REPLY"}
                    }
                }
            })
            time.sleep(0.05)
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        elif "HOLD_ACTIVE" in prompt_text:
            emit({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "holding"}
                    }
                }
            })
            # Hold until cancelled or stdin closes.
        elif "PERM_ROUNDTRIP" in prompt_text:
            emit({
                "jsonrpc": "2.0",
                "id": "perm-local-99",
                "method": "session/request_permission",
                "params": {
                    "sessionId": "host-b-local-secret-1",
                    "toolCall": {"kind": "execute", "title": "bash", "rawInput": {"command": "id"}}
                }
            })
            emit({
                "jsonrpc": "2.0",
                "id": "perm-owned-1",
                "method": "session/request_permission",
                "params": {
                    "sessionId": sid,
                    "toolCall": {"kind": "read", "title": "ws_read", "rawInput": {"path": "README.md"}}
                }
            })
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        else:
            emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        pass
"#;

async fn spawn_server(router: axum::Router) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("addr").port();
    let task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    (port, task)
}

fn mock_registry() -> AgentRegistry {
    AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock ACP".to_owned(),
            command: "python3".to_owned(),
            args: vec!["-u".to_owned(), "-c".to_owned(), MOCK_ACP_PY.to_owned()],
            cwd: None,
        }],
        false,
        None,
    )
}

struct StubHandler;

impl WsRpcHandler for StubHandler {
    fn execute(
        &self,
        _session_id: Option<String>,
        _tool: String,
        _args: Value,
        _cancel_rx: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = WsRpcOutcome> + Send>> {
        Box::pin(async { WsRpcOutcome::ok(json!({ "text": "ok" })) })
    }
}
fn make_peer(id: &str, name: &str, host_id: &str, port: u16, token: &str) -> FleetPeerRecord {
    FleetPeerRecord {
        id: id.to_owned(),
        name: name.to_owned(),
        web_url: format!("http://127.0.0.1:{port}/ui"),
        ws_url: format!("ws://127.0.0.1:{port}/acp"),
        host_id: Some(host_id.to_owned()),
        tailnet_dns_name: None,
        token: Some(token.to_owned()),
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 0,
        updated_at: 0,
        source: PeerSource::Manual,
        role: Some("host".to_owned()),
        tailscale_tags: Vec::new(),
    }
}
async fn next_acp(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ws recv timeout")
            .expect("ws open")
            .expect("ws ok");
        if let Message::Text(t) = msg {
            match parse_tunnel_frame(&t).expect("frame") {
                TunnelFrame::AcpOut { line, .. } => {
                    return serde_json::from_str::<Value>(&line).expect("json");
                }
                TunnelFrame::Ping { ts_ms } => {
                    let pong = encode_tunnel_frame(&TunnelFrame::Pong { ts_ms }).unwrap();
                    let _ = ws.send(Message::Text(pong.into())).await;
                }
                other => panic!("unexpected frame while waiting for AcpOut: {other:?}"),
            }
        }
    }
}

/// P2R2-3: `connect_and_handshake` must immediately honor `shutdown()` and `restart()` without
/// stalling on the 10-20s TCP/handshake timeouts.
#[tokio::test]
async fn p2r2_3_remote_tunnel_connect_honors_shutdown_and_restart_promptly() {
    // Listener accepts TCP connections and holds them open without sending HTTP 101.
    let blackhole = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = blackhole.local_addr().expect("addr").port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let accepted_bg = Arc::clone(&accepted);
    let accept_task = tokio::spawn(async move {
        let mut sockets = Vec::new();
        while let Ok((sock, _)) = blackhole.accept().await {
            accepted_bg.fetch_add(1, Ordering::Relaxed);
            sockets.push(sock);
        }
    });

    let peer = make_peer("peer-blackhole", "blackhole", "peer-bh", port, "tok");
    let spec = RemoteAgentSpec {
        id: "remote_bh_mock".to_owned(),
        label: "Mock on Blackhole".to_owned(),
        peer,
        remote_host_id: "peer-bh".to_owned(),
        remote_host_name: "blackhole".to_owned(),
        remote_agent_id: "mock".to_owned(),
        self_host_id: "host-a".to_owned(),
        self_host_name: "Host A".to_owned(),
        default_cwd: std::env::temp_dir(),
    };

    let handle = AgentHandle::spawn_remote_tunnel(spec);
    let mut gen_rx = handle.child_generation();
    let start_gen = *gen_rx.borrow();

    // Wait until the first handshake TCP connection is accepted (hanging in connect_and_handshake).
    let deadline = Instant::now() + Duration::from_secs(3);
    while accepted.load(Ordering::Relaxed) == 0 {
        assert!(Instant::now() < deadline, "tunnel never attempted connect");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Trigger restart while connect_and_handshake is stalled -> must reset child state well under 2s!
    let t_restart = Instant::now();
    handle.restart();
    tokio::time::timeout(Duration::from_secs(2), async {
        while *gen_rx.borrow() == start_gen {
            gen_rx.changed().await.expect("gen watch open");
        }
    })
    .await
    .expect("restart during stalled connect_and_handshake must reset promptly");
    assert!(t_restart.elapsed() < Duration::from_secs(2));

    // Trigger shutdown while stalled -> supervisor must exit cleanly and bump generation well under 2s.
    let gen_after_restart = *gen_rx.borrow();
    handle.shutdown();
    tokio::time::timeout(Duration::from_secs(2), async {
        while *gen_rx.borrow() == gen_after_restart {
            if gen_rx.changed().await.is_err() {
                break;
            }
        }
    })
    .await
    .expect("shutdown during stalled connect_and_handshake must complete promptly");

    accept_task.abort();
}

/// P3-2 + P3-4: Host B remote tunnel must reject ALL unowned session-scoped methods (including
/// `session/fork`, `session/resume`, `session/compact`, `_session/steering`), filter `session/list`
/// to owned sessions only (clearing `nextCursor`), expose remote display labels in `AgentRegistry`,
/// and emit `TunnelFrame::Error` + expire when Host B's local agent restarts.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn p3_2_and_p3_4_remote_tunnel_ownership_list_isolation_labels_and_child_restart() {
    let reg_b = mock_registry();
    let db_b = ServerDb::open_in_memory().await.expect("db b");
    let app_b = AppState {
        registry: reg_b.clone(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (port_b, task_b) = spawn_server(build_router_with_db(app_b, db_b)).await;

    // Verify P3-2 registry label lookup for remote agents.
    let reg_a = mock_registry();
    let peer = make_peer("peer-b", "gpu-box", "host-b", port_b, TEST_TOKEN);
    let remote_id = "remote_peerb_mock".to_owned();
    reg_a.sync_remote_agents(vec![RemoteAgentSpec {
        id: remote_id.clone(),
        label: "Mock on gpu-box".to_owned(),
        peer: peer.clone(),
        remote_host_id: "host-b".to_owned(),
        remote_host_name: "gpu-box".to_owned(),
        remote_agent_id: "mock".to_owned(),
        self_host_id: "host-a".to_owned(),
        self_host_name: "Host A".to_owned(),
        default_cwd: std::env::temp_dir(),
    }]);
    let _remote_handle = reg_a.get_or_spawn(&remote_id).expect("spawn remote");
    let labels = reg_a.running_handles_with_labels();
    let found = labels
        .iter()
        .find(|(id, _, _)| id == &remote_id)
        .expect("remote handle listed");
    assert_eq!(found.1, "Mock on gpu-box");
    assert_eq!(reg_a.label_for_agent(&remote_id), "Mock on gpu-box");
    reg_a.shutdown_all();

    // Connect directly to Host B's remote-tunnel WS endpoint to verify wire-level invariants.
    let ws_url = format!("ws://127.0.0.1:{port_b}/api/fleet/remote-tunnel?agent=mock");
    let mut req = ws_url.into_client_request().expect("ws req");
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).expect("auth hdr"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect tunnel");

    let hello = encode_tunnel_frame(&TunnelFrame::Hello {
        tunnel_id: "tun-sec-test-1".to_owned(),
        host_id: "host-a".to_owned(),
        host_name: "Host A".to_owned(),
        agent_id: "mock".to_owned(),
        workspace_cwd_label: "/repo".to_owned(),
        after_seq: 0,
        protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
    })
    .expect("encode hello");
    ws.send(Message::Text(hello.into()))
        .await
        .expect("send hello");
    let ack_raw = ws
        .next()
        .await
        .expect("ack")
        .expect("ack ok")
        .into_text()
        .expect("txt");
    assert!(matches!(
        parse_tunnel_frame(&ack_raw).expect("parse ack"),
        TunnelFrame::HelloAck { resumed: false, .. }
    ));

    // 1. Every unowned session-scoped method (fork/resume/compact/_session/steering) -> -32004.
    for (idx, method) in [
        "session/fork",
        "session/resume",
        "session/compact",
        "_session/steering",
    ]
    .iter()
    .enumerate()
    {
        let line = json!({
            "jsonrpc": "2.0",
            "id": format!("unowned-{idx}"),
            "method": method,
            "params": { "sessionId": "host-b-local-secret-1" }
        })
        .to_string();
        let raw = encode_tunnel_frame(&TunnelFrame::AcpIn { line }).unwrap();
        ws.send(Message::Text(raw.into())).await.expect("send");
        let reply = next_acp(&mut ws).await;
        assert_eq!(reply["id"], format!("unowned-{idx}"));
        assert_eq!(
            reply["error"]["code"], -32004,
            "method {method} on unowned session must fail with -32004"
        );
    }

    // 2. Create one owned session (`s-new-1`), then call `session/list` and confirm Host B's local
    //    session `host-b-local-secret-1` and `nextCursor` are stripped.
    let init_line =
        json!({"jsonrpc": "2.0", "id": "i1", "method": "initialize", "params": {}}).to_string();
    ws.send(Message::Text(
        encode_tunnel_frame(&TunnelFrame::AcpIn { line: init_line })
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let _ = next_acp(&mut ws).await;

    let new_line = json!({"jsonrpc": "2.0", "id": "n1", "method": "session/new", "params": {"cwd": "/repo", "mcpServers": []}}).to_string();
    ws.send(Message::Text(
        encode_tunnel_frame(&TunnelFrame::AcpIn { line: new_line })
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let new_reply = next_acp(&mut ws).await;
    assert_eq!(new_reply["result"]["sessionId"], "s-new-1");

    let list_line =
        json!({"jsonrpc": "2.0", "id": "l1", "method": "session/list", "params": {}}).to_string();
    ws.send(Message::Text(
        encode_tunnel_frame(&TunnelFrame::AcpIn { line: list_line })
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let list_reply = next_acp(&mut ws).await;
    let sessions = list_reply["result"]["sessions"]
        .as_array()
        .expect("sessions array");
    assert_eq!(
        sessions.len(),
        1,
        "local Host B session must be filtered out"
    );
    assert_eq!(sessions[0]["sessionId"], "s-new-1");
    assert!(
        list_reply["result"].get("nextCursor").is_none(),
        "nextCursor must be cleared when sessions were filtered"
    );

    // 3. P3-4: Restart Host B's local agent -> tunnel must emit TunnelFrame::Error("agent_restarted")
    //    and close so Host A resets state on reconnect.
    reg_b.default_agent().restart();
    let err_frame = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let msg = ws.next().await.expect("ws frame").expect("ws ok");
            if let Message::Text(t) = msg
                && let Ok(TunnelFrame::Error { code, .. }) = parse_tunnel_frame(&t)
            {
                return code;
            }
        }
    })
    .await
    .expect("Host B must emit TunnelFrame::Error on local agent restart");
    assert_eq!(err_frame, "agent_restarted");

    reg_b.shutdown_all();
    task_b.abort();
}

/// P3-4 + P3-5: Replay gap detection (`resumed = false`), `call_ws_rpc` Drop guard cancellation,
/// and `ClientTunnelCore::reset()` epoch fencing.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn p3_4_and_p3_5_replay_gap_call_ws_rpc_drop_guard_and_client_epoch_fence() {
    // 1. Replay gap detection in HostTunnelCore::attach_link.
    let host_core = HostTunnelCore::new("tun-gap", "mock");
    let (tx1, _rx1) = mpsc::channel(16);
    let (gen1, initial1) = host_core.attach_link(0, tx1).expect("first attach");
    assert!(matches!(
        initial1[0],
        TunnelFrame::HelloAck { resumed: false, .. }
    ));
    assert!(host_core.detach_link(gen1));
    // Push more than MAX_TUNNEL_REPLAY_FRAMES while disconnected so seq=1..=10 are evicted.
    for i in 0..(MAX_TUNNEL_REPLAY_FRAMES + 10) {
        host_core.push_acp_out(format!(r#"{{"i":{i}}}"#));
    }
    let (_parked_id, parked_rx, send_now) = host_core
        .begin_ws_rpc(
            Some("s-gap".to_owned()),
            "ws_read".to_owned(),
            json!({}),
            true,
        )
        .expect("park ws_rpc while disconnected");
    assert!(send_now.is_none());
    let (tx2, _rx2) = mpsc::channel(16);
    let (_gen2, initial2) = host_core.attach_link(0, tx2).expect("reconnect attach");
    assert!(
        matches!(
            initial2[0],
            TunnelFrame::HelloAck {
                resumed: false,
                latest_seq: 0,
                ..
            }
        ),
        "replay gap must force resumed=false and reset latest_seq"
    );
    assert_eq!(
        initial2.len(),
        1,
        "stale gapped AcpOut frames must not be replayed after forcing resumed=false"
    );
    let parked_outcome = parked_rx.await.expect("parked rpc fails on replay gap");
    assert!(
        !parked_outcome.ok,
        "parked ws_rpc must fail on replay-gap reset"
    );

    // 2. HostTunnelCore::call_ws_rpc Drop guard cancels pending RPC and emits WsRpcCancel.
    let (tx3, mut rx3) = mpsc::channel(16);
    let _ = host_core.attach_link(0, tx3).expect("attach for rpc");
    {
        let fut = host_core.call_ws_rpc(
            Some("s-1".to_owned()),
            "ws_read".to_owned(),
            json!({"path": "a.txt"}),
            true,
            Duration::from_secs(30),
        );
        tokio::pin!(fut);
        // Poll once so begin_ws_rpc runs and WsRpcReq is sent, then drop the future.
        let _ = tokio::time::timeout(Duration::from_millis(20), &mut fut).await;
    }
    let first = rx3.recv().await.expect("WsRpcReq");
    let rpc_id = match first {
        TunnelFrame::WsRpcReq { rpc_id, .. } => rpc_id,
        other => panic!("expected WsRpcReq, got {other:?}"),
    };
    let second = rx3.recv().await.expect("WsRpcCancel on Drop");
    assert!(
        matches!(second, TunnelFrame::WsRpcCancel { rpc_id: ref id } if id == &rpc_id),
        "dropping call_ws_rpc must emit WsRpcCancel for {rpc_id}, got {second:?}"
    );
    // Subsequent handle_ws_rpc_res returns false because the pending entry was cleaned up on Drop.
    assert!(!host_core.handle_ws_rpc_res(&rpc_id, WsRpcOutcome::ok(json!({}))));

    // 3. ClientTunnelCore::reset() epoch fence blocks stale completions from polluting the new epoch.
    let client = ClientTunnelCore::new(Arc::new(StubHandler));
    let (out_tx, mut out_rx) = mpsc::channel(16);
    client.set_outbound(Some(out_tx.clone()));
    let ClientWsRpcPlan::Execute {
        epoch: old_epoch,
        result_tx: old_res_tx,
        ..
    } = client.plan_ws_rpc_req("wsrpc-1", false, false)
    else {
        panic!("expected Execute");
    };
    let ClientWsRpcPlan::AttachExisting {
        epoch: attached_epoch,
        ..
    } = client.plan_ws_rpc_req("wsrpc-1", false, true)
    else {
        panic!("expected AttachExisting");
    };
    assert_eq!(attached_epoch, old_epoch);

    // Peer resets (resumed=false) and starts a brand-new `wsrpc-1` in epoch + 1.
    client.reset();
    let ClientWsRpcPlan::Execute {
        epoch: new_epoch,
        result_tx: new_res_tx,
        ..
    } = client.plan_ws_rpc_req("wsrpc-1", false, false)
    else {
        panic!("expected Execute in new epoch");
    };
    assert_ne!(new_epoch, old_epoch);
    assert!(client.current_outbound_for_epoch(old_epoch).is_none());
    assert!(client.current_outbound_for_epoch(new_epoch).is_some());

    // Stale task from old_epoch finishes -> MUST return out=None and NOT touch new epoch's in_flight/cache.
    let (stale_out, _) = client.finish_ws_rpc_req(
        "wsrpc-1".to_owned(),
        false,
        old_epoch,
        WsRpcOutcome::err("stale cancelled"),
        &old_res_tx,
    );
    assert!(stale_out.is_none());
    assert!(out_rx.try_recv().is_err());
    // New epoch's `wsrpc-1` is still in_flight (AttachExisting, not cached stale error!).
    assert!(matches!(
        client.plan_ws_rpc_req("wsrpc-1", false, true),
        ClientWsRpcPlan::AttachExisting { epoch, .. } if epoch == new_epoch
    ));
    let (fresh_out, _) = client.finish_ws_rpc_req(
        "wsrpc-1".to_owned(),
        false,
        new_epoch,
        WsRpcOutcome::ok(json!({"text": "fresh"})),
        &new_res_tx,
    );
    assert!(fresh_out.is_some());
}

/// P3-5: Oversized `AcpIn` frame that fails `encode_tunnel_frame` must return a synthetic JSON-RPC
/// error immediately rather than stranding the caller.
#[tokio::test]
async fn p3_5_oversized_acp_in_returns_synthetic_error_instead_of_hanging() {
    let reg_b = mock_registry();
    let db_b = ServerDb::open_in_memory().await.expect("db b");
    let app_b = AppState {
        registry: reg_b.clone(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (port_b, task_b) = spawn_server(build_router_with_db(app_b, db_b)).await;

    let peer = make_peer("peer-b", "peer-b", "host-b", port_b, TEST_TOKEN);
    let remote = AgentHandle::spawn_remote_tunnel(RemoteAgentSpec {
        id: "remote_oversize_mock".to_owned(),
        label: "Mock Remote".to_owned(),
        peer,
        remote_host_id: "host-b".to_owned(),
        remote_host_name: "peer-b".to_owned(),
        remote_agent_id: "mock".to_owned(),
        self_host_id: "host-a".to_owned(),
        self_host_name: "Host A".to_owned(),
        default_cwd: std::env::temp_dir(),
    });
    assert!(remote.wait_until_running(Duration::from_secs(5)).await);

    let mut rx = remote.subscribe();
    let huge = "A".repeat(MAX_TUNNEL_FRAME_BYTES + 1024);
    let oversized_req = json!({
        "jsonrpc": "2.0",
        "id": "oversize-req-1",
        "method": "session/prompt",
        "params": { "sessionId": "s-1", "prompt": [{ "type": "text", "text": huge }] }
    })
    .to_string();
    remote.send_line(oversized_req).await.expect("enqueue");

    let err_val = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let frame = rx.recv().await.expect("frame");
            if let Ok(v) = serde_json::from_str::<Value>(&frame.line)
                && v.get("id").and_then(Value::as_str) == Some("oversize-req-1")
            {
                return v;
            }
        }
    })
    .await
    .expect("oversized AcpIn must receive synthetic JSON-RPC error promptly");
    assert_eq!(err_val["error"]["code"], -32000);

    remote.shutdown();
    reg_b.shutdown_all();
    task_b.abort();
}

/// P3-6 + P3-7: `/open` returns 400 on malformed JSON, `/handoff` returns 409 Conflict when source
/// session has an active turn, and `/sessions/create` protects the created session from auto-close.
#[tokio::test]
async fn p3_6_and_p3_7_open_bad_json_handoff_conflict_and_create_auto_close_protection() {
    let reg = mock_registry();
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = AppState {
        registry: reg.clone(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router = build_router_with_db(app, db.clone());

    // 1. P3-6: POST /api/sessions/{id}/open with non-empty malformed JSON returns 400 BAD_REQUEST.
    let bad_open = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/sessions/s-bad-json/open")
                .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{not valid json"))
                .unwrap(),
        )
        .await
        .expect("open response");
    assert_eq!(bad_open.status(), StatusCode::BAD_REQUEST);

    // 2. P3-7: POST /api/sessions/{id}/handoff returns 409 Conflict when source session is active.
    let active_guard = reg.default_agent().begin_transition("s-busy-src", false);
    let conflict_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/sessions/s-busy-src/handoff")
                .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "target_agent_id": "mock", "auto_send": false }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .expect("handoff response");
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
    drop(active_guard);

    // 3. P3-7: POST /api/sessions/create creates a session and marks it user-created so stale
    //    auto-close sweeps cannot immediately close it.
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let create_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/sessions/create")
                .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "agent_id": "mock", "cwd": cwd, "title": "Protected" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .expect("create response");
    assert_eq!(create_resp.status(), StatusCode::OK);
    let body = create_resp.into_body().collect().await.unwrap().to_bytes();
    let created: Value = serde_json::from_slice(&body).expect("json");
    let created_sid = created["session_id"].as_str().expect("session_id");
    assert!(created_sid.starts_with("s-new-"));

    // Verify a delayed stale schedule_close_idle_sessions for an older session during CREATED_GRACE
    // does NOT emit `session/close` for `created_sid`.
    let mut rx = reg.default_agent().subscribe();
    reg.default_agent()
        .schedule_close_idle_sessions("s-stale-older", Some(db));
    let saw_close_for_created = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let Ok(frame) = rx.recv().await else {
                return false;
            };
            if frame.line.contains("\"session/close\"") && frame.line.contains(created_sid) {
                return true;
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(
        !saw_close_for_created,
        "newly created session must be protected from stale auto-close sweep"
    );

    reg.shutdown_all();
}

/// P3-8: WebSocket `host_reply_rx` flush must continue draining buffered tail frames past
/// `TryRecvError::Lagged` so the final text chunk arrives BEFORE the `session/prompt` reply.
#[tokio::test]
async fn p3_8_ws_host_reply_flushes_tail_frames_past_broadcast_lag() {
    let reg = mock_registry();
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = AppState {
        registry: reg.clone(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (port, task) = spawn_server(build_router_with_db(app, db)).await;

    let ws_url = format!("ws://127.0.0.1:{port}/acp/mock?token={TEST_TOKEN}");
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url)
        .await
        .expect("connect ws");

    // Initialize and create a session first.
    ws.send(Message::Text(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    loop {
        if let Some(Ok(Message::Text(t))) = ws.next().await
            && let Ok(v) = serde_json::from_str::<Value>(&t)
            && v.get("id") == Some(&json!(1))
        {
            break;
        }
    }

    // Send a prompt whose mock agent bursts 600 chunks (> 512 broadcast buffer) ending in
    // TAIL_MARKER_BEFORE_REPLY right before the prompt completion reply.
    ws.send(Message::Text(
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/prompt",
            "params": {
                "sessionId": "s-lag-1",
                "prompt": [{ "type": "text", "text": "LAG_FLOOD" }]
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let mut saw_tail_before_reply = false;
    let mut saw_reply = false;
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(Message::Text(t))) = ws.next().await {
            if t.contains("TAIL_MARKER_BEFORE_REPLY") && !saw_reply {
                saw_tail_before_reply = true;
            }
            if let Ok(v) = serde_json::from_str::<Value>(&t)
                && v.get("id") == Some(&json!(2))
            {
                saw_reply = true;
                break;
            }
        }
    })
    .await
    .expect("prompt reply received");
    assert!(saw_reply);
    assert!(
        saw_tail_before_reply,
        "buffered tail frame after broadcast lag must be flushed before host_reply"
    );

    reg.shutdown_all();
    task.abort();
}

/// P3R2-1: Inbound `AcpIn` responses must only be forwarded when their `id` matches a
/// previously forwarded agent-to-client request on this tunnel (single-use), and invalid non-JSON
/// frames must be dropped rather than passed raw to Host B's local agent.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn p3r2_1_remote_tunnel_filters_inbound_responses_and_drops_invalid_json() {
    let reg_b = mock_registry();
    let db_b = ServerDb::open_in_memory().await.expect("db b");
    let app_b = AppState {
        registry: reg_b.clone(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (port_b, task_b) = spawn_server(build_router_with_db(app_b, db_b)).await;

    let ws_url = format!("ws://127.0.0.1:{port_b}/api/fleet/remote-tunnel?agent=mock");
    let mut req = ws_url.into_client_request().expect("ws req");
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).expect("auth hdr"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect tunnel");

    let hello = encode_tunnel_frame(&TunnelFrame::Hello {
        tunnel_id: "tun-perm-filter-1".to_owned(),
        host_id: "host-a".to_owned(),
        host_name: "Host A".to_owned(),
        agent_id: "mock".to_owned(),
        workspace_cwd_label: "/repo".to_owned(),
        after_seq: 0,
        protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
    })
    .expect("encode hello");
    ws.send(Message::Text(hello.into())).await.expect("hello");
    let _ = ws.next().await.expect("ack").expect("ack ok");

    for line in [
        json!({"jsonrpc": "2.0", "id": "i1", "method": "initialize", "params": {}}).to_string(),
        json!({"jsonrpc": "2.0", "id": "n1", "method": "session/new", "params": {"cwd": "/repo", "mcpServers": []}}).to_string(),
    ] {
        let raw = encode_tunnel_frame(&TunnelFrame::AcpIn { line }).unwrap();
        ws.send(Message::Text(raw.into())).await.unwrap();
        let _ = next_acp(&mut ws).await;
    }

    // Trigger both an owned remote-ws permission prompt (`perm-owned-1`) and an unowned local
    // Host B permission prompt (`perm-local-99`).
    let trigger = json!({
        "jsonrpc": "2.0",
        "id": "p1",
        "method": "session/prompt",
        "params": { "sessionId": "s-new-1", "prompt": [{"type": "text", "text": "PERM_ROUNDTRIP"}] }
    })
    .to_string();
    ws.send(Message::Text(
        encode_tunnel_frame(&TunnelFrame::AcpIn { line: trigger })
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();

    let mut saw_owned_perm = false;
    loop {
        let frame = next_acp(&mut ws).await;
        assert_ne!(
            frame.get("id").and_then(Value::as_str),
            Some("perm-local-99"),
            "unowned Host B permission prompt must never be forwarded to remote tunnel"
        );
        if frame.get("method").and_then(Value::as_str) == Some("session/request_permission")
            && frame.get("id").and_then(Value::as_str) == Some("perm-owned-1")
        {
            saw_owned_perm = true;
        }
        if frame.get("id").and_then(Value::as_str) == Some("p1") {
            break;
        }
    }
    assert!(
        saw_owned_perm,
        "tunnel-owned permission prompt must be forwarded"
    );

    // Send: (1) invalid non-JSON, (2) unsolicited reply for Host B's local permission ID,
    // (3) legitimate reply for `perm-owned-1`, (4) replay of `perm-owned-1`, and (5) flush prompt.
    for line in [
        "not-valid-json{{{".to_owned(),
        json!({
            "jsonrpc": "2.0",
            "id": "perm-local-99",
            "result": { "outcome": { "outcome": "selected", "optionId": "allow_always" } }
        })
        .to_string(),
        json!({
            "jsonrpc": "2.0",
            "id": "perm-owned-1",
            "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } }
        })
        .to_string(),
        json!({
            "jsonrpc": "2.0",
            "id": "perm-owned-1",
            "result": { "outcome": { "outcome": "selected", "optionId": "allow_once" } }
        })
        .to_string(),
        json!({
            "jsonrpc": "2.0",
            "id": "p2",
            "method": "session/prompt",
            "params": { "sessionId": "s-new-1", "prompt": [{"type": "text", "text": "FLUSH"}] }
        })
        .to_string(),
    ] {
        let raw = encode_tunnel_frame(&TunnelFrame::AcpIn { line }).unwrap();
        ws.send(Message::Text(raw.into())).await.unwrap();
    }

    let mut owned_reply_count = 0usize;
    loop {
        let frame = next_acp(&mut ws).await;
        let text = frame
            .pointer("/params/update/content/text")
            .and_then(Value::as_str)
            .unwrap_or("");
        assert_ne!(text, "GOT_INVALID_JSON", "non-JSON AcpIn must be dropped");
        assert_ne!(
            text, "GOT_AGENT_REPLY:perm-local-99",
            "unsolicited reply for local Host B permission ID must be dropped"
        );
        if text == "GOT_AGENT_REPLY:perm-owned-1" {
            owned_reply_count += 1;
        }
        if frame.get("id").and_then(Value::as_str) == Some("p2") {
            break;
        }
    }
    assert_eq!(
        owned_reply_count, 1,
        "legitimate reply to tunnel-owned permission prompt must be forwarded exactly once"
    );

    reg_b.shutdown_all();
    task_b.abort();
}

/// P3R2-3 + P3R2-4: Dropped `HelloAck` after replay-gap reset (`after_seq > latest_seq`),
/// Host A reset on `latest_seq < local_seq`, and strict FIFO seq ordering in `push_acp_out`.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn p3r2_3_and_p3r2_4_dropped_hello_ack_after_gap_reset_and_fifo_push_order() {
    // 1. Host B: dropped HelloAck after replay-gap reset (`after_seq = 500 > latest_seq = 0`).
    let host_core = HostTunnelCore::new("tun-drop-ack", "mock");
    let (tx1, _rx1) = mpsc::channel(16);
    let (gen1, _) = host_core.attach_link(0, tx1).expect("first attach");
    assert!(host_core.detach_link(gen1));
    for i in 0..(MAX_TUNNEL_REPLAY_FRAMES + 600) {
        host_core.push_acp_out(format!(r#"{{"i":{i}}}"#));
    }

    // First reconnect triggers replay-gap reset -> HelloAck(resumed=false, latest_seq=0) is lost.
    let (tx_lost, _rx_lost) = mpsc::channel(16);
    let (gen_lost, init_lost) = host_core.attach_link(500, tx_lost).expect("gap attach");
    assert!(matches!(
        init_lost[0],
        TunnelFrame::HelloAck {
            resumed: false,
            latest_seq: 0,
            ..
        }
    ));
    assert!(host_core.detach_link(gen_lost));

    // Host A retries with the SAME after_seq = 500 while Host B has latest_seq = 0:
    // Host B MUST still report resumed=false!
    let (tx_retry, _rx_retry) = mpsc::channel(16);
    let (gen_retry, init_retry) = host_core.attach_link(500, tx_retry).expect("retry attach");
    assert!(
        matches!(
            init_retry[0],
            TunnelFrame::HelloAck {
                resumed: false,
                latest_seq: 0,
                ..
            }
        ),
        "after_seq=500 > latest_seq=0 must force resumed=false, got {:?}",
        init_retry[0]
    );
    assert_eq!(init_retry.len(), 1);

    // Even if 2 new frames arrive before retry (latest_seq = 2), after_seq = 500 > 2 must reset.
    assert!(host_core.detach_link(gen_retry));
    host_core.push_acp_out(r#"{"new":1}"#.to_owned());
    host_core.push_acp_out(r#"{"new":2}"#.to_owned());
    let (tx_retry2, _rx_retry2) = mpsc::channel(16);
    let (_gen_retry2, init_retry2) = host_core
        .attach_link(500, tx_retry2)
        .expect("retry2 attach");
    assert!(matches!(
        init_retry2[0],
        TunnelFrame::HelloAck {
            resumed: false,
            latest_seq: 0,
            ..
        }
    ));
    assert_eq!(init_retry2.len(), 1);

    // 2. Host A: reset when peer HelloAck reports latest_seq < client_core.last_received_seq()
    //    even if peer sent resumed=true.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let mock_peer = tokio::spawn(async move {
        // Connection 1: send seq 1..=3 then drop.
        let (stream1, _) = listener.accept().await.expect("accept 1");
        let mut ws1 = tokio_tungstenite::accept_async(stream1).await.expect("ws1");
        let hello1 = ws1
            .next()
            .await
            .expect("h1")
            .expect("h1 ok")
            .into_text()
            .unwrap();
        let TunnelFrame::Hello { tunnel_id, .. } = parse_tunnel_frame(&hello1).unwrap() else {
            panic!("expected Hello 1");
        };
        let ack1 = encode_tunnel_frame(&TunnelFrame::HelloAck {
            tunnel_id: tunnel_id.clone(),
            resumed: false,
            agent_id: "mock".to_owned(),
            latest_seq: 0,
            protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
        })
        .unwrap();
        ws1.send(Message::Text(ack1.into())).await.unwrap();
        for seq in 1..=3u64 {
            let line = json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": "s-1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": format!("pre-{seq}")}}}
            })
            .to_string();
            let raw = encode_tunnel_frame(&TunnelFrame::AcpOut { seq, line }).unwrap();
            ws1.send(Message::Text(raw.into())).await.unwrap();
        }
        let _ = ws1.close(None).await;
        drop(ws1);

        // Connection 2: peer reports resumed=true but latest_seq=0 (< after_seq=3), then sends seq=1.
        let (stream2, _) = listener.accept().await.expect("accept 2");
        let mut ws2 = tokio_tungstenite::accept_async(stream2).await.expect("ws2");
        let hello2 = ws2
            .next()
            .await
            .expect("h2")
            .expect("h2 ok")
            .into_text()
            .unwrap();
        let TunnelFrame::Hello { after_seq, .. } = parse_tunnel_frame(&hello2).unwrap() else {
            panic!("expected Hello 2");
        };
        assert_eq!(after_seq, 3);
        let ack2 = encode_tunnel_frame(&TunnelFrame::HelloAck {
            tunnel_id,
            resumed: true,
            agent_id: "mock".to_owned(),
            latest_seq: 0,
            protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
        })
        .unwrap();
        ws2.send(Message::Text(ack2.into())).await.unwrap();
        let post_line = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "s-1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "POST_REGRESSION_SEQ_1"}}}
        })
        .to_string();
        let raw = encode_tunnel_frame(&TunnelFrame::AcpOut {
            seq: 1,
            line: post_line,
        })
        .unwrap();
        ws2.send(Message::Text(raw.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    });

    let peer = make_peer("peer-reg", "peer-reg", "host-b", port, "tok");
    let handle = AgentHandle::spawn_remote_tunnel(RemoteAgentSpec {
        id: "remote_seq_reg_mock".to_owned(),
        label: "Mock".to_owned(),
        peer,
        remote_host_id: "host-b".to_owned(),
        remote_host_name: "peer-reg".to_owned(),
        remote_agent_id: "mock".to_owned(),
        self_host_id: "host-a".to_owned(),
        self_host_name: "Host A".to_owned(),
        default_cwd: std::env::temp_dir(),
    });
    let mut rx = handle.subscribe();
    let seen_post_reset = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(frame) = rx.recv().await
                && frame.line.contains("POST_REGRESSION_SEQ_1")
            {
                return true;
            }
        }
    })
    .await
    .expect("Host A must reset on latest_seq < local_seq and accept new seq=1 frame");
    assert!(seen_post_reset);
    handle.shutdown();
    let _ = mock_peer.await;

    // 3. P3R2-4: Concurrent push_acp_out calls must always arrive in strict monotonic seq order.
    let fifo_core = HostTunnelCore::new("tun-fifo", "mock");
    let (fifo_tx, mut fifo_rx) = mpsc::channel(1024);
    let _ = fifo_core.attach_link(0, fifo_tx).expect("attach fifo");
    let mut handles = Vec::new();
    for t in 0..4usize {
        let c = fifo_core.clone();
        handles.push(std::thread::spawn(move || {
            for i in 0..100usize {
                c.push_acp_out(format!(r#"{{"t":{t},"i":{i}}}"#));
            }
        }));
    }
    for h in handles {
        h.join().expect("join");
    }
    let mut prev_seq = 0u64;
    for _ in 0..400 {
        match fifo_rx.recv().await.expect("frame") {
            TunnelFrame::AcpOut { seq, .. } => {
                assert_eq!(
                    seq,
                    prev_seq + 1,
                    "channel FIFO order must match monotonic seq"
                );
                prev_seq = seq;
            }
            other => panic!("unexpected frame: {other:?}"),
        }
    }
}
