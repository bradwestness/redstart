//! End-to-end tests for `/ws/pty` E2EE agent-blind PTY passthrough and security gates.

use std::net::SocketAddr;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{PtyFrame, PtyHandshakeKeypair, PtyRole, PtyServerHello};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use redstart_server::db::ServerDb;
use redstart_server::pty_routes::is_secure_pty_request;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const TEST_TOKEN: &str = "pty-e2e-test-token-0123456789";

async fn spawn_test_server(token: Option<&str>) -> (SocketAddr, ServerDb, std::path::PathBuf) {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let cwd = std::env::temp_dir().join(format!("redstart-pty-e2e-{}-{hex}", std::process::id()));
    std::fs::create_dir_all(&cwd).expect("mkdir");

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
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
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };

    let router = build_router_with_db(state, db.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, db, cwd)
}

#[test]
fn secure_transport_policy_rejects_plaintext_lan() {
    let lan_peer: SocketAddr = "192.168.1.50:54321".parse().expect("addr");
    let loopback_peer: SocketAddr = "127.0.0.1:54321".parse().expect("addr");

    let mut lan_headers = HeaderMap::new();
    lan_headers.insert(header::HOST, HeaderValue::from_static("192.168.1.10:9123"));
    assert!(!is_secure_pty_request(Some(lan_peer), &lan_headers));

    // Loopback proxy forwarding explicit HTTP for a non-loopback host is rejected.
    let mut http_proxy_headers = HeaderMap::new();
    http_proxy_headers.insert(header::HOST, HeaderValue::from_static("mybox.local:9123"));
    http_proxy_headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    assert!(!is_secure_pty_request(
        Some(loopback_peer),
        &http_proxy_headers
    ));

    // Loopback TLS reverse proxy (e.g., `tailscale serve`) is allowed.
    let mut ts_headers = HeaderMap::new();
    ts_headers.insert(
        header::HOST,
        HeaderValue::from_static("mybox.tailnet.ts.net"),
    );
    ts_headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    assert!(is_secure_pty_request(Some(loopback_peer), &ts_headers));

    // Direct local loopback (both IPv4 and dual-stack IPv4-mapped IPv6) is allowed.
    let mut local_headers = HeaderMap::new();
    local_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
    assert!(is_secure_pty_request(Some(loopback_peer), &local_headers));
    let mapped_v6: SocketAddr = "[::ffff:127.0.0.1]:54321".parse().expect("mapped addr");
    assert!(is_secure_pty_request(Some(mapped_v6), &local_headers));

    // DNS rebinding to loopback with attacker Host header MUST be rejected.
    let mut rebind_headers = HeaderMap::new();
    rebind_headers.insert(
        header::HOST,
        HeaderValue::from_static("rebind.attacker.example:9123"),
    );
    assert!(!is_secure_pty_request(Some(loopback_peer), &rebind_headers));

    // Client-injected leading `https` before proxy-appended `, http` MUST be rejected.
    let mut spoof_proto = HeaderMap::new();
    spoof_proto.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
    spoof_proto.insert("x-forwarded-proto", HeaderValue::from_static("https, http"));
    assert!(!is_secure_pty_request(Some(loopback_peer), &spoof_proto));

    // Plaintext reverse proxy keeping `Host: 127.0.0.1` with `X-Forwarded-For` MUST be rejected.
    let mut nginx_plain = HeaderMap::new();
    nginx_plain.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9123"));
    nginx_plain.insert("x-forwarded-for", HeaderValue::from_static("192.168.1.99"));
    assert!(!is_secure_pty_request(Some(loopback_peer), &nginx_plain));

    // Conflicting X-Forwarded-Proto: https + Forwarded: proto=http MUST fail closed.
    let mut conflicting = HeaderMap::new();
    conflicting.insert(header::HOST, HeaderValue::from_static("mybox.ts.net"));
    conflicting.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    conflicting.insert(
        "forwarded",
        HeaderValue::from_static("for=192.0.2.1;Proto=http"),
    );
    assert!(!is_secure_pty_request(Some(loopback_peer), &conflicting));
}

#[tokio::test]
async fn pty_ws_rejects_unauthenticated_and_cross_origin() {
    let (addr, _db, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;

    // 1. Missing token -> 401 Unauthorized.
    let url = format!("ws://{addr}/ws/pty");
    let err = tokio_tungstenite::connect_async(&url)
        .await
        .expect_err("must reject missing token");
    let err_str = err.to_string();
    assert!(
        err_str.contains("401"),
        "expected 401 Unauthorized, got: {err_str}"
    );

    // 2. Evil cross-origin browser header -> 403 Forbidden.
    let mut req = url.into_client_request().expect("req");
    req.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).expect("hdr"),
    );
    req.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_static("https://evil.example.com"),
    );
    let err2 = tokio_tungstenite::connect_async(req)
        .await
        .expect_err("must reject cross-origin");
    assert!(
        err2.to_string()
            .contains(&StatusCode::FORBIDDEN.as_u16().to_string()),
        "expected 403 Forbidden, got: {err2}"
    );

    let _ = std::fs::remove_dir_all(&cwd);
}

#[cfg(unix)]
#[tokio::test]
async fn pty_e2ee_round_trip_scrubs_osc52_and_never_persists_to_sqlite() {
    let (addr, db, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;

    let url = format!("ws://{addr}/ws/pty");
    let mut req = url.into_client_request().expect("req");
    req.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).expect("hdr"),
    );
    let (mut ws, _resp) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect /ws/pty");

    let client_kp = PtyHandshakeKeypair::generate().expect("kp");
    let hello = client_kp.build_client_hello(100, 30, Some(cwd.to_string_lossy().into_owned()));
    ws.send(WsMsg::Text(
        serde_json::to_string(&hello).expect("json").into(),
    ))
    .await
    .expect("send hello");

    let server_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("server_hello timeout")
        .expect("stream")
        .expect("ws ok");
    let WsMsg::Text(server_text) = server_msg else {
        panic!("expected server_hello text frame");
    };
    let server_hello: PtyServerHello =
        serde_json::from_str(&server_text).expect("parse server_hello");
    assert_eq!(server_hello.msg_type, "server_hello");
    assert_eq!(server_hello.v, 1);

    let (mut cipher, fingerprint) = client_kp
        .finish(PtyRole::Client, &server_hello.pub_key, &server_hello.salt)
        .expect("finish handshake");
    assert_eq!(fingerprint, server_hello.fingerprint);

    // Send encrypted resize + encrypted command that emits a marker, an OSC 52 query, and exits.
    let resize_wire = cipher
        .seal_frame(&PtyFrame::Resize {
            cols: 120,
            rows: 36,
        })
        .expect("seal resize");
    ws.send(WsMsg::Binary(resize_wire.into()))
        .await
        .expect("send resize");

    let cmd = "printf 'MARKER_START'; printf '\\033]52;c;?\\007'; printf 'MARKER_END_%s\\n' \"$HISTFILE\"; exit 0\r";
    let stdin_wire = cipher
        .seal_frame(&PtyFrame::Data(cmd.as_bytes().to_vec()))
        .expect("seal stdin");
    ws.send(WsMsg::Binary(stdin_wire.into()))
        .await
        .expect("send stdin");

    let mut transcript = Vec::new();
    let mut saw_exit_zero = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let Ok(next) = tokio::time::timeout(Duration::from_secs(3), ws.next()).await else {
            break;
        };
        let Some(Ok(msg)) = next else {
            break;
        };
        match msg {
            WsMsg::Binary(wire) => match &cipher.open_frame(&wire).expect("decrypt s2c") {
                PtyFrame::Data(bytes) => transcript.extend_from_slice(bytes),
                PtyFrame::Exit { code } => {
                    assert_eq!(*code, 0);
                    saw_exit_zero = true;
                    break;
                }
                PtyFrame::Keepalive
                | PtyFrame::Resize { .. }
                | PtyFrame::Activity { .. }
                | PtyFrame::ProgramStatus { .. }
                | PtyFrame::SessionToken { .. }
                | PtyFrame::Close => {}
            },
            WsMsg::Close(_) => break,
            _ => {}
        }
    }

    let out = String::from_utf8_lossy(&transcript);
    assert!(
        out.contains("MARKER_STARTMARKER_END_/dev/null"),
        "expected OSC 52 scrubbed and HISTFILE=/dev/null, got output: {out:?}"
    );
    assert!(
        !out.contains("\x1b]52;c;?\x07"),
        "OSC 52 clipboard query leaked into stdout"
    );
    assert!(saw_exit_zero, "expected encrypted Exit(0) frame");

    // Verify agent-blind guarantee: SQLite sessions & FTS5 search contain zero PTY records.
    let hits = db.search("MARKER_START", 10).await.expect("search db");
    assert!(
        hits.is_empty(),
        "PTY output must never be persisted to SQLite/FTS5"
    );

    let _ = std::fs::remove_dir_all(&cwd);
}

#[cfg(unix)]
#[tokio::test]
async fn pty_terminates_immediately_on_tampered_ciphertext() {
    let (addr, _db, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;

    let url = format!("ws://{addr}/ws/pty");
    let mut req = url.into_client_request().expect("req");
    req.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).expect("hdr"),
    );
    let (mut ws, _resp) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect /ws/pty");

    let client_kp = PtyHandshakeKeypair::generate().expect("kp");
    let hello = client_kp.build_client_hello(80, 24, Some(cwd.to_string_lossy().into_owned()));
    ws.send(WsMsg::Text(
        serde_json::to_string(&hello).expect("json").into(),
    ))
    .await
    .expect("send hello");

    let WsMsg::Text(server_text) = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timeout")
        .expect("stream")
        .expect("ok")
    else {
        panic!("expected server_hello");
    };
    let server_hello: PtyServerHello = serde_json::from_str(&server_text).expect("parse");
    let (mut cipher, _) = client_kp
        .finish(PtyRole::Client, &server_hello.pub_key, &server_hello.salt)
        .expect("finish");

    let mut bad = cipher
        .seal_frame(&PtyFrame::Data(b"echo bad\r".to_vec()))
        .expect("seal");
    let last = bad.len() - 1;
    bad[last] ^= 0xFF;
    ws.send(WsMsg::Binary(bad.into())).await.expect("send bad");

    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(item) = ws.next().await {
            match item {
                Ok(WsMsg::Close(_)) | Err(_) => return true,
                _ => {}
            }
        }
        true
    })
    .await
    .expect("server must close quickly on AEAD tamper");
    assert!(closed);

    let _ = std::fs::remove_dir_all(&cwd);
}
