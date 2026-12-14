//! End-to-end network-resilience tests for `/ws/pty` detach/resume, token rotation,
//! explicit close termination, grace expiry, and zero-persistence invariants.

#![cfg(unix)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::http::{HeaderValue, header};
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{PtyCipherState, PtyFrame, PtyHandshakeKeypair, PtyRole, PtyServerHello};
use redstart_server::db::ServerDb;
use redstart_server::pty_registry::PtySessionRegistry;
use redstart_server::pty_routes::build_router_with_db_and_pty_registry;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::AppState;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const TEST_TOKEN: &str = "pty-resilience-test-token-0123456789";

type TestWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn spawn_resilience_server(
    grace: Duration,
) -> (SocketAddr, ServerDb, PtySessionRegistry, PathBuf) {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let cwd = std::env::temp_dir().join(format!(
        "redstart-pty-resilience-{}-{hex}",
        std::process::id()
    ));
    std::fs::create_dir_all(&cwd).expect("mkdir");

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let pty_registry = PtySessionRegistry::with_grace(grace);
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), "cat".to_owned()],
            cwd: Some(cwd.clone()),
        }],
        false,
        Some(cwd.clone()),
    );
    let state = AppState {
        registry,
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router = build_router_with_db_and_pty_registry(state, db.clone(), pty_registry.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, db, pty_registry, cwd)
}

async fn connect_raw_ws(addr: SocketAddr) -> TestWs {
    let url = format!("ws://{addr}/ws/pty");
    let mut req = url.into_client_request().expect("req");
    req.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).expect("hdr"),
    );
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect /ws/pty");
    ws
}

async fn handshake_and_get_token(
    addr: SocketAddr,
    cwd: &std::path::Path,
    resume: Option<(&str, &str)>,
    confirm_keepalive: bool,
) -> Result<(TestWs, PtyCipherState, PtyServerHello, String, String), serde_json::Value> {
    let mut ws = connect_raw_ws(addr).await;
    let kp = PtyHandshakeKeypair::generate().expect("kp");
    let hello = match resume {
        Some((sid, tok)) => kp.build_resume_client_hello(
            100,
            30,
            Some(cwd.to_string_lossy().into_owned()),
            sid.to_owned(),
            tok.to_owned(),
        ),
        None => kp.build_client_hello(100, 30, Some(cwd.to_string_lossy().into_owned())),
    };
    ws.send(WsMsg::Text(
        serde_json::to_string(&hello).expect("json").into(),
    ))
    .await
    .expect("send hello");

    let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("hello timeout")
        .expect("stream")
        .expect("ws ok");
    let WsMsg::Text(server_text) = msg else {
        panic!("expected server text frame");
    };
    let val: serde_json::Value = serde_json::from_str(&server_text).expect("json");
    if val.get("type").and_then(serde_json::Value::as_str) == Some("error") {
        return Err(val);
    }
    let sh: PtyServerHello = serde_json::from_value(val).expect("parse server_hello");
    let (mut cipher, fp) = kp
        .finish(PtyRole::Client, &sh.pub_key, &sh.salt)
        .expect("finish");
    assert_eq!(fp, sh.fingerprint);

    let first_bin = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("session_token timeout")
        .expect("stream")
        .expect("ws ok");
    let WsMsg::Binary(wire) = first_bin else {
        panic!("expected encrypted SessionToken frame");
    };
    let frame = cipher.open_frame(&wire).expect("decrypt session_token");
    let PtyFrame::SessionToken {
        ref session_id,
        ref resume_token,
    } = frame
    else {
        panic!("expected SessionToken as first binary frame");
    };
    let session_id = session_id.clone();
    let resume_token = resume_token.clone();
    drop(frame);

    if confirm_keepalive {
        let ka = cipher
            .seal_frame(&PtyFrame::Keepalive)
            .expect("seal keepalive");
        ws.send(WsMsg::Binary(ka.into()))
            .await
            .expect("send keepalive");
    }

    Ok((ws, cipher, sh, session_id, resume_token))
}

async fn read_until_marker(ws: &mut TestWs, cipher: &mut PtyCipherState, marker: &str) -> String {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let msg = tokio::time::timeout(remaining, ws.next())
            .await
            .expect("timed out waiting for marker")
            .expect("ws closed early")
            .expect("ws ok");
        if let WsMsg::Binary(wire) = msg
            && let PtyFrame::Data(ref bytes) = cipher.open_frame(&wire).expect("decrypt")
        {
            out.extend_from_slice(bytes);
            if String::from_utf8_lossy(&out).contains(marker) {
                return String::from_utf8_lossy(&out).into_owned();
            }
        }
    }
    panic!("marker {marker:?} never appeared");
}

async fn close_ws_gracefully(ws: &mut TestWs, cipher: &mut PtyCipherState) {
    let close_wire = cipher.seal_frame(&PtyFrame::Close).expect("seal close");
    ws.send(WsMsg::Binary(close_wire.into()))
        .await
        .expect("send close");
    let _ = ws.close(None).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(Ok(msg)) = ws.next().await {
            if matches!(msg, WsMsg::Close(_)) {
                break;
            }
        }
    })
    .await;
}

async fn poll_session_count(registry: &PtySessionRegistry, expected: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if registry.active_session_count() == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(registry.active_session_count(), expected);
}

#[tokio::test]
async fn pty_detach_buffers_output_resumes_with_rotated_token_and_explicit_close_terminates() {
    let (addr, db, registry, cwd) = spawn_resilience_server(Duration::from_secs(30)).await;

    let (mut ws1, mut cipher1, sh1, sid, tok1) = handshake_and_get_token(addr, &cwd, None, true)
        .await
        .expect("initial handshake");
    assert!(!sh1.resumed);
    assert_eq!(sh1.grace_secs, Some(30));
    assert_eq!(registry.active_session_count(), 1);

    // Export shell state and trigger output that arrives while detached.
    let setup = b"export RESUME_VAR=STILL_ALIVE_42; printf 'READY_BEFORE_DROP\\n'\r";
    let w1 = cipher1
        .seal_frame(&PtyFrame::Data(setup.to_vec()))
        .expect("seal setup");
    ws1.send(WsMsg::Binary(w1.into())).await.expect("send");
    read_until_marker(&mut ws1, &mut cipher1, "READY_BEFORE_DROP").await;

    // Queue delayed output, then abruptly drop the TCP socket WITHOUT sending PtyFrame::Close.
    let detached_cmd = b"sleep 0.15; printf 'MISSED_WHILE_DETACHED_99\\n'\r";
    let w2 = cipher1
        .seal_frame(&PtyFrame::Data(detached_cmd.to_vec()))
        .expect("seal delayed");
    ws1.send(WsMsg::Binary(w2.into())).await.expect("send");
    drop(ws1);

    // Wait briefly so the command executes while detached, then resume with a fresh ECDH keypair.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(registry.active_session_count(), 1);

    let (mut ws2, mut cipher2, sh2, sid2, tok2) =
        handshake_and_get_token(addr, &cwd, Some((&sid, &tok1)), true)
            .await
            .expect("resume handshake");
    assert!(sh2.resumed);
    assert_eq!(sid2, sid);
    assert_ne!(tok2, tok1, "resume token must rotate on every reconnect");
    assert_ne!(
        sh2.fingerprint, sh1.fingerprint,
        "resumed connection must use fresh ephemeral ECDH keys"
    );

    // Verify buffered output produced while detached is replayed seamlessly.
    read_until_marker(&mut ws2, &mut cipher2, "MISSED_WHILE_DETACHED_99").await;

    // Verify the exact same shell process (with exported env var) is still alive.
    let check_cmd = b"printf 'AFTER_RESUME_%s\\n' \"$RESUME_VAR\"\r";
    let w3 = cipher2
        .seal_frame(&PtyFrame::Data(check_cmd.to_vec()))
        .expect("seal check");
    ws2.send(WsMsg::Binary(w3.into())).await.expect("send");
    read_until_marker(&mut ws2, &mut cipher2, "AFTER_RESUME_STILL_ALIVE_42").await;

    // Stale pre-rotation token `tok1` must now be rejected because `tok2` was confirmed.
    let Err(stale_err) = handshake_and_get_token(addr, &cwd, Some((&sid, &tok1)), true).await
    else {
        panic!("stale rotated token must be rejected");
    };
    assert_eq!(
        stale_err.get("code").and_then(serde_json::Value::as_str),
        Some("session_expired")
    );

    // Explicit encrypted PtyFrame::Close terminates the shell immediately (zero grace wait).
    close_ws_gracefully(&mut ws2, &mut cipher2).await;
    drop(ws2);
    poll_session_count(&registry, 0).await;

    // Subsequent resume with `tok2` must be rejected.
    let Err(after_close_err) = handshake_and_get_token(addr, &cwd, Some((&sid, &tok2)), true).await
    else {
        panic!("closed session must reject resume");
    };
    assert_eq!(
        after_close_err
            .get("code")
            .and_then(serde_json::Value::as_str),
        Some("session_expired")
    );

    // Agent-blind guarantee: nothing from detached replay ever hits SQLite/FTS5.
    let hits = db
        .search("MISSED_WHILE_DETACHED_99", 10)
        .await
        .expect("search");
    assert_eq!(hits.len(), 0);

    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn pty_detach_grace_expiry_terminates_session_and_rejects_late_resume() {
    let (addr, _db, registry, cwd) = spawn_resilience_server(Duration::from_millis(250)).await;

    let (ws1, _cipher1, _sh1, sid, tok1) = handshake_and_get_token(addr, &cwd, None, true)
        .await
        .expect("initial handshake");
    assert_eq!(registry.active_session_count(), 1);
    drop(ws1);

    poll_session_count(&registry, 0).await;

    let Err(err) = handshake_and_get_token(addr, &cwd, Some((&sid, &tok1)), true).await else {
        panic!("expired session must reject resume");
    };
    assert_eq!(
        err.get("code").and_then(serde_json::Value::as_str),
        Some("session_expired")
    );

    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn pty_rejects_bad_token_and_recovers_if_resume_drops_before_token_confirmation() {
    let (addr, _db, registry, cwd) = spawn_resilience_server(Duration::from_secs(30)).await;

    let (ws1, _c1, _sh1, sid, tok1) = handshake_and_get_token(addr, &cwd, None, true)
        .await
        .expect("initial handshake");
    drop(ws1);

    // Wrong token must fail without terminating the detached session.
    let Err(bad) =
        handshake_and_get_token(addr, &cwd, Some((&sid, "not-the-real-token")), true).await
    else {
        panic!("bad token must fail");
    };
    assert_eq!(
        bad.get("code").and_then(serde_json::Value::as_str),
        Some("session_expired")
    );
    assert_eq!(registry.active_session_count(), 1);

    // Simulate a flaky resume where WS2 sends a catchup Resize (not Keepalive) and drops BEFORE
    // confirming receipt of `tok2`.
    let (mut ws2, mut c2, sh2, _sid2, tok2) =
        handshake_and_get_token(addr, &cwd, Some((&sid, &tok1)), false)
            .await
            .expect("flaky resume");
    assert!(sh2.resumed);
    assert_ne!(tok2, tok1);
    let resize_wire = c2
        .seal_frame(&PtyFrame::Resize {
            cols: 110,
            rows: 32,
        })
        .expect("seal resize");
    ws2.send(WsMsg::Binary(resize_wire.into()))
        .await
        .expect("send resize");
    drop(ws2);

    // Client that never received `tok2` can safely retry ONCE with `tok1` and recover.
    let (mut ws3, mut c3, sh3, _sid3, _tok3) =
        handshake_and_get_token(addr, &cwd, Some((&sid, &tok1)), false)
            .await
            .expect("retry with pre-rotation token must recover once");
    assert!(sh3.resumed);

    // Fallback pre-rotation token `tok1` is strictly single-use: replaying it a second time
    // (even without Keepalive confirmation) MUST be rejected!
    let Err(replay_err) = handshake_and_get_token(addr, &cwd, Some((&sid, &tok1)), false).await
    else {
        panic!("replaying pre-rotation fallback token twice must be rejected");
    };
    assert_eq!(
        replay_err.get("code").and_then(serde_json::Value::as_str),
        Some("session_expired")
    );

    // Confirm `tok3` and cleanly terminate via explicit Close frame.
    let ka_wire = c3.seal_frame(&PtyFrame::Keepalive).expect("seal keepalive");
    ws3.send(WsMsg::Binary(ka_wire.into()))
        .await
        .expect("send keepalive");
    close_ws_gracefully(&mut ws3, &mut c3).await;
    drop(ws3);
    poll_session_count(&registry, 0).await;

    let _ = std::fs::remove_dir_all(&cwd);
}
