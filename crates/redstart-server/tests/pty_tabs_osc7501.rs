//! End-to-end tests for Multi-Tab Persistent PTY Panes, OSC 7501 program status,
//! authenticated cross-device E2EE handoff, and owner isolation.

#![cfg(unix)]

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::pty_status::PtyProgramStatus;
use redstart_protocol::{PtyCipherState, PtyFrame, PtyHandshakeKeypair, PtyRole, PtyServerHello};
use redstart_server::agent::AgentHandle;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::pty_registry::PtySessionRegistry;
use redstart_server::pty_routes::build_router_with_db_and_pty_registry;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::AppState;
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower::ServiceExt;

const TEST_TOKEN: &str = "pty-tabs-test-token-0123456789";

type TestWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn spawn_tabs_server(grace: Duration) -> (SocketAddr, PtySessionRegistry, PathBuf) {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let cwd = std::env::temp_dir().join(format!("redstart-pty-tabs-{}-{hex}", std::process::id()));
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
    let router = build_router_with_db_and_pty_registry(state, db, pty_registry.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, pty_registry, cwd)
}

async fn connect_ws(addr: SocketAddr) -> TestWs {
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

async fn handshake_tab(
    addr: SocketAddr,
    cwd: &std::path::Path,
    label: Option<&str>,
    persistent: bool,
    resume: Option<(&str, &str)>,
) -> (TestWs, PtyCipherState, PtyServerHello, String, String) {
    let mut ws = connect_ws(addr).await;
    let kp = PtyHandshakeKeypair::generate().expect("kp");
    let hello = match resume {
        Some((sid, tok)) => kp.build_resume_client_hello(
            80,
            24,
            Some(cwd.to_string_lossy().into_owned()),
            sid.to_owned(),
            tok.to_owned(),
        ),
        None => kp.build_tab_client_hello(
            80,
            24,
            Some(cwd.to_string_lossy().into_owned()),
            label.map(ToOwned::to_owned),
            persistent,
        ),
    };
    ws.send(WsMsg::Text(
        serde_json::to_string(&hello).expect("json").into(),
    ))
    .await
    .expect("send hello");

    let text = match ws.next().await.expect("msg").expect("ok") {
        WsMsg::Text(t) => t.to_string(),
        other => panic!("expected server_hello text, got {other:?}"),
    };
    let sh: PtyServerHello = serde_json::from_str(&text).expect("server_hello");
    let (mut cipher, fp) = kp
        .finish(PtyRole::Client, &sh.pub_key, &sh.salt)
        .expect("ecdh");
    assert_eq!(fp, sh.fingerprint);

    let (sid, tok) = match ws.next().await.expect("token msg").expect("ok") {
        WsMsg::Binary(raw) => match &cipher.open_frame(&raw).expect("open token") {
            PtyFrame::SessionToken {
                session_id,
                resume_token,
            } => (session_id.clone(), resume_token.clone()),
            other => panic!("expected SessionToken, got {other:?}"),
        },
        other => panic!("expected binary SessionToken, got {other:?}"),
    };
    let ack = cipher.seal_frame(&PtyFrame::Keepalive).expect("seal ack");
    ws.send(WsMsg::Binary(ack.into())).await.expect("send ack");
    (ws, cipher, sh, sid, tok)
}

async fn api_request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    body: Option<Value>,
) -> (reqwest::StatusCode, Option<String>, Value) {
    let mut req = client
        .request(method, url)
        .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"));
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.expect("http req");
    let status = resp.status();
    let cache_ctrl = resp
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let val = resp.json::<Value>().await.unwrap_or(Value::Null);
    (status, cache_ctrl, val)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn persistent_pty_tabs_osc7501_and_cross_device_handoff() {
    redstart_server::install_rustls_provider();
    let (addr, pty_registry, cwd) = spawn_tabs_server(Duration::from_millis(250)).await;
    let http = reqwest::Client::new();
    let base = format!("http://{addr}");

    // 1. Open persistent labeled tab.
    let (mut ws1, mut cipher1, sh1, sid, _tok1) =
        handshake_tab(addr, &cwd, Some("Build Runner"), true, None).await;
    assert_eq!(sh1.session_id.as_deref(), Some(sid.as_str()));
    assert_eq!(sh1.label.as_deref(), Some("Build Runner"));
    assert!(sh1.persistent);

    // 2. GET /api/pty/tabs lists the tab without exposing resume_token.
    let (st, cache_ctrl, list_val) = api_request(
        &http,
        reqwest::Method::GET,
        &format!("{base}/api/pty/tabs"),
        None,
    )
    .await;
    assert_eq!(st, reqwest::StatusCode::OK);
    assert_eq!(cache_ctrl.as_deref(), Some("no-store"));
    let tabs = list_val["tabs"].as_array().expect("tabs array");
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0]["label"], json!("Build Runner"));
    assert_eq!(tabs[0]["attached"], json!(true));
    assert_eq!(tabs[0]["persistent"], json!(true));
    assert!(tabs[0].get("resume_token").is_none());

    // 3. Emit OSC 7501 program status from inside the shell and confirm encrypted ProgramStatus frame.
    let cmd = b"printf '\\033]7501;needs_input;Approve deploy\\007'\n";
    let wire = cipher1
        .seal_frame(&PtyFrame::Data(cmd.to_vec()))
        .expect("seal");
    ws1.send(WsMsg::Binary(wire.into()))
        .await
        .expect("send cmd");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_status = None;
    let mut raw_stdout = Vec::new();
    while Instant::now() < deadline && got_status.is_none() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let Ok(Some(Ok(msg))) = tokio::time::timeout(remaining, ws1.next()).await else {
            break;
        };
        if let WsMsg::Binary(raw) = msg {
            match &cipher1.open_frame(&raw).expect("open") {
                PtyFrame::ProgramStatus { status, detail } => {
                    got_status = Some((*status, detail.clone()));
                }
                PtyFrame::Data(bytes) => raw_stdout.extend_from_slice(bytes),
                _ => {}
            }
        }
    }
    assert_eq!(
        got_status,
        Some((
            Some(PtyProgramStatus::NeedsInput),
            Some("Approve deploy".to_owned())
        )),
        "expected encrypted ProgramStatus frame"
    );
    assert!(
        !String::from_utf8_lossy(&raw_stdout).contains("\x1b]7501;"),
        "OSC 7501 sequence must be stripped from raw PTY stdout"
    );

    // 4. Detach WITHOUT explicit Close and verify persistent tab survives well past 250ms grace.
    drop(ws1);
    let wait_detach = Instant::now() + Duration::from_secs(3);
    loop {
        let (_, _, v) = api_request(
            &http,
            reqwest::Method::GET,
            &format!("{base}/api/pty/tabs"),
            None,
        )
        .await;
        if v["tabs"]
            .as_array()
            .is_some_and(|a| a.len() == 1 && a[0]["attached"] == json!(false))
        {
            assert_eq!(v["tabs"][0]["program_status"], json!("needs_input"));
            assert_eq!(v["tabs"][0]["status_detail"], json!("Approve deploy"));
            break;
        }
        assert!(
            Instant::now() < wait_detach,
            "tab never transitioned to detached"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        pty_registry.active_session_count(),
        1,
        "persistent tab must survive past non-persistent grace window"
    );

    // 5. Rename tab via PATCH /api/pty/tabs/{id}.
    let (patch_st, _, patched) = api_request(
        &http,
        reqwest::Method::PATCH,
        &format!("{base}/api/pty/tabs/{sid}"),
        Some(json!({ "label": "Deploy Box" })),
    )
    .await;
    assert_eq!(patch_st, reqwest::StatusCode::OK);
    assert_eq!(patched["label"], json!("Deploy Box"));

    // 6. Issue single-use cross-device handoff token & re-attach from a second E2EE client.
    let (h_st, h_cache, handoff) = api_request(
        &http,
        reqwest::Method::POST,
        &format!("{base}/api/pty/tabs/{sid}/handoff"),
        None,
    )
    .await;
    assert_eq!(h_st, reqwest::StatusCode::OK);
    assert_eq!(h_cache.as_deref(), Some("no-store"));
    let handoff_tok = handoff["resume_token"].as_str().expect("handoff token");

    let (mut ws2, mut cipher2, sh2, sid2, _tok2) =
        handshake_tab(addr, &cwd, None, true, Some((&sid, handoff_tok))).await;
    assert!(sh2.resumed);
    assert_eq!(sid2, sid);
    assert_eq!(sh2.label.as_deref(), Some("Deploy Box"));

    // Verify initial ProgramStatus is re-delivered on attach.
    let status_deadline = Instant::now() + Duration::from_secs(3);
    let mut restored_status = None;
    while Instant::now() < status_deadline && restored_status.is_none() {
        let rem = status_deadline.saturating_duration_since(Instant::now());
        if let Ok(Some(Ok(WsMsg::Binary(raw)))) = tokio::time::timeout(rem, ws2.next()).await
            && let PtyFrame::ProgramStatus { status, detail } =
                &cipher2.open_frame(&raw).expect("open")
        {
            restored_status = Some((*status, detail.clone()));
        }
    }
    assert_eq!(
        restored_status,
        Some((
            Some(PtyProgramStatus::NeedsInput),
            Some("Approve deploy".to_owned())
        ))
    );

    // Reusing the same single-use handoff token must fail with session_expired.
    let mut ws_replay = connect_ws(addr).await;
    let kp3 = PtyHandshakeKeypair::generate().expect("kp3");
    let replay_hello =
        kp3.build_resume_client_hello(80, 24, None, sid.clone(), handoff_tok.to_owned());
    ws_replay
        .send(WsMsg::Text(
            serde_json::to_string(&replay_hello).expect("json").into(),
        ))
        .await
        .expect("send replay");
    if let Some(Ok(WsMsg::Text(err_text))) = ws_replay.next().await {
        let err_val: Value = serde_json::from_str(&err_text).expect("err json");
        assert_eq!(err_val["code"], json!("session_expired"));
    } else {
        panic!("expected session_expired error on replayed handoff token");
    }

    // 7. Explicitly terminate via DELETE /api/pty/tabs/{id}.
    let (del_st, _, del_val) = api_request(
        &http,
        reqwest::Method::DELETE,
        &format!("{base}/api/pty/tabs/{sid}"),
        None,
    )
    .await;
    assert_eq!(del_st, reqwest::StatusCode::OK);
    assert_eq!(del_val["removed"], json!(true));
    assert_eq!(pty_registry.active_session_count(), 0);
    drop(ws2);
    let _ = std::fs::remove_dir_all(&cwd);
}

struct TwoPeerWhoIs {
    peers: HashMap<IpAddr, TailscaleWhoIs>,
}

impl WhoIsProvider for TwoPeerWhoIs {
    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo> {
        Box::pin(async {
            TailscaleSelfInfo {
                available: true,
                dns_name: Some("host.tail99.ts.net".to_owned()),
                tailnet_suffix: Some("tail99.ts.net".to_owned()),
                user_id: Some(1),
                login_name: Some("alice@example.com".to_owned()),
                tags: Vec::new(),
            }
        })
    }

    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        let found = self.peers.get(&ip).cloned();
        Box::pin(async move { found })
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn pty_tabs_api_enforces_owner_isolation_and_origin_guards() {
    let alice_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 10));
    let bob_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 11));
    let whois = Arc::new(TwoPeerWhoIs {
        peers: HashMap::from([
            (
                alice_ip,
                TailscaleWhoIs {
                    stable_id: "nAlice".to_owned(),
                    node_name: "alice.tail99.ts.net".to_owned(),
                    host_name: "alice".to_owned(),
                    user_id: Some(1),
                    login_name: Some("alice@example.com".to_owned()),
                    display_name: Some("Alice".to_owned()),
                    tags: Vec::new(),
                    redstart_grants: Vec::new(),
                },
            ),
            (
                bob_ip,
                TailscaleWhoIs {
                    stable_id: "nBob".to_owned(),
                    node_name: "bob.tail99.ts.net".to_owned(),
                    host_name: "bob".to_owned(),
                    user_id: Some(2),
                    login_name: Some("bob@example.com".to_owned()),
                    display_name: Some("Bob".to_owned()),
                    tags: Vec::new(),
                    redstart_grants: Vec::new(),
                },
            ),
        ]),
    });

    let db = ServerDb::open_in_memory().await.expect("db");
    let handle = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let state = AppState {
        registry: AgentRegistry::single("mock", "Mock", handle),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let pty_registry = PtySessionRegistry::new();
    let cwd = std::env::temp_dir();
    let attached = pty_registry
        .create_session_with_options(
            None,
            &cwd,
            80,
            24,
            "ts-login:alice@example.com".to_owned(),
            Some("Alice Shell"),
            true,
        )
        .expect("create alice tab");
    let alice_sid = attached.session_id.clone();

    let mut router_state = redstart_server::server::build_router_with_db_and_auth(
        state,
        db,
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::On,
            provider: whois,
            ..TailscaleAuthConfig::default()
        },
    );
    let _ = &mut router_state;

    // Directly check owner isolation on PtySessionRegistry & cross-origin rejection on HTTP.
    assert_eq!(
        pty_registry
            .list_tabs_for_owner("ts-login:alice@example.com")
            .len(),
        1
    );
    assert_eq!(
        pty_registry
            .list_tabs_for_owner("ts-login:bob@example.com")
            .len(),
        0
    );
    assert!(
        pty_registry
            .issue_handoff_for_owner(&alice_sid, "ts-login:bob@example.com")
            .is_err()
    );
    assert!(
        pty_registry
            .update_tab_for_owner(&alice_sid, "ts-login:bob@example.com", Some("Pwn"), None)
            .is_none()
    );
    assert!(!pty_registry.terminate_for_owner(&alice_sid, "ts-login:bob@example.com"));

    // Unauthenticated & cross-origin requests are rejected by the HTTP router.
    let mut unauth_req = Request::builder()
        .method(Method::GET)
        .uri("/api/pty/tabs")
        .header(header::HOST, "127.0.0.1:9123")
        .body(Body::empty())
        .expect("req");
    unauth_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            12345,
        )));
    let resp = router_state
        .clone()
        .oneshot(unauth_req)
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let mut evil_origin_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/pty/tabs/{alice_sid}/handoff"))
        .header(header::HOST, "127.0.0.1:9123")
        .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .expect("req");
    evil_origin_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            12345,
        )));
    let evil_resp = router_state.oneshot(evil_origin_req).await.expect("resp");
    assert_eq!(evil_resp.status(), StatusCode::FORBIDDEN);

    pty_registry.terminate(&alice_sid);
}

#[tokio::test]
async fn detached_persistent_pty_exit_reaps_permit_and_ram_buffer() {
    redstart_server::install_rustls_provider();
    let (addr, pty_registry, cwd) = spawn_tabs_server(Duration::from_secs(60)).await;

    // Open a persistent tab, queue delayed `exit 0` so it exits while detached.
    let (mut ws1, mut cipher1, sh1, _sid, _tok) =
        handshake_tab(addr, &cwd, Some("Short Job"), true, None).await;
    assert!(sh1.persistent);
    assert_eq!(pty_registry.active_session_count(), 1);

    let cmd = b"sleep 0.15; exit 0\n";
    let wire = cipher1
        .seal_frame(&PtyFrame::Data(cmd.to_vec()))
        .expect("seal");
    ws1.send(WsMsg::Binary(wire.into())).await.expect("send");
    drop(ws1);

    // Wait for detached persistent session to exit and be automatically reaped.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if pty_registry.active_session_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        pty_registry.active_session_count(),
        0,
        "exited detached persistent PTY must be reaped immediately"
    );

    // Confirm semaphore permit was released: creating MAX_CONCURRENT_PTY_SESSIONS succeeds.
    let mut created = Vec::new();
    for i in 0..redstart_server::pty_registry::MAX_CONCURRENT_PTY_SESSIONS {
        let attached = pty_registry
            .create_session_with_options(
                None,
                &cwd,
                80,
                24,
                "owner:token".to_owned(),
                Some(&format!("slot-{i}")),
                true,
            )
            .expect("all concurrency permits must be available after reap");
        created.push(attached.session_id);
    }
    for sid in created {
        pty_registry.terminate(&sid);
    }
    assert_eq!(pty_registry.active_session_count(), 0);
    let _ = std::fs::remove_dir_all(&cwd);
}

async fn connect_acp_ws_as_proxy_peer(
    addr: SocketAddr,
    xff_ip: &str,
    ts_login: Option<&str>,
    forwarded_proto: &str,
) -> TestWs {
    let url = format!("ws://{addr}/ws");
    let mut req = url.into_client_request().expect("req");
    req.headers_mut()
        .insert(header::HOST, HeaderValue::from_static("host.tail99.ts.net"));
    req.headers_mut().insert(
        header::HeaderName::from_static("x-forwarded-for"),
        HeaderValue::from_str(xff_ip).expect("xff"),
    );
    req.headers_mut().insert(
        header::HeaderName::from_static("x-forwarded-proto"),
        HeaderValue::from_str(forwarded_proto).expect("xfp"),
    );
    if let Some(login) = ts_login {
        req.headers_mut().insert(
            header::HeaderName::from_static("tailscale-user-login"),
            HeaderValue::from_str(login).expect("ts login"),
        );
    }
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect /ws");
    ws
}

async fn drain_ws_until_pong_collecting_pty_events(ws: &mut TestWs, ping_id: u64) -> Vec<Value> {
    let ping = json!({ "jsonrpc": "2.0", "id": ping_id, "method": "$/ping" }).to_string();
    ws.send(WsMsg::Text(ping.into())).await.expect("send ping");
    let mut pty_events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        let Ok(Some(Ok(msg))) = tokio::time::timeout(rem, ws.next()).await else {
            break;
        };
        if let WsMsg::Text(txt) = msg
            && let Ok(val) = serde_json::from_str::<Value>(&txt)
        {
            if val.get("id").and_then(Value::as_u64) == Some(ping_id) {
                break;
            }
            if val.pointer("/params/action").and_then(Value::as_str) == Some("pty_tabs_changed") {
                pty_events.push(val);
            }
        }
    }
    pty_events
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn pty_tabs_changed_ws_events_and_rest_enforce_owner_and_capability_isolation() {
    use redstart_server::pty_routes::build_router_with_db_auth_and_pty_registry;
    use redstart_server::tailscale_whois::TailscaleAclGrant;

    redstart_server::install_rustls_provider();
    let alice_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 10));
    let bob_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 11));
    let peer_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 12));
    let whois = Arc::new(TwoPeerWhoIs {
        peers: HashMap::from([
            (
                alice_ip,
                TailscaleWhoIs {
                    stable_id: "nAlice".to_owned(),
                    node_name: "alice.tail99.ts.net".to_owned(),
                    host_name: "alice".to_owned(),
                    user_id: Some(1),
                    login_name: Some("alice@example.com".to_owned()),
                    display_name: Some("Alice".to_owned()),
                    tags: Vec::new(),
                    redstart_grants: Vec::new(),
                },
            ),
            (
                bob_ip,
                TailscaleWhoIs {
                    stable_id: "nBob".to_owned(),
                    node_name: "bob.tail99.ts.net".to_owned(),
                    host_name: "bob".to_owned(),
                    user_id: Some(2),
                    login_name: Some("bob@example.com".to_owned()),
                    display_name: Some("Bob".to_owned()),
                    tags: Vec::new(),
                    redstart_grants: vec![TailscaleAclGrant {
                        role: Some("owner".to_owned()),
                        capabilities: Vec::new(),
                    }],
                },
            ),
            (
                peer_ip,
                TailscaleWhoIs {
                    stable_id: "nPeer".to_owned(),
                    node_name: "peer.tail99.ts.net".to_owned(),
                    host_name: "peer".to_owned(),
                    user_id: None,
                    login_name: None,
                    display_name: None,
                    tags: vec!["tag:redstart".to_owned()],
                    redstart_grants: Vec::new(),
                },
            ),
        ]),
    });

    let cwd = std::env::temp_dir().join(format!("redstart-pty-iso-{}", std::process::id()));
    std::fs::create_dir_all(&cwd).expect("mkdir");
    let db = ServerDb::open_in_memory().await.expect("db");
    let pty_registry = PtySessionRegistry::new();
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
    let router = build_router_with_db_auth_and_pty_registry(
        state,
        db,
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::On,
            provider: whois,
            ..TailscaleAuthConfig::default()
        },
        pty_registry.clone(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    // Restricted `tag:redstart` peer MUST be blocked with 403 on `/api/pty/tabs`.
    let http = reqwest::Client::new();
    let peer_tabs_resp = http
        .get(format!("http://{addr}/api/pty/tabs"))
        .header(header::HOST, "host.tail99.ts.net")
        .header("x-forwarded-for", "100.64.0.12")
        .header("x-forwarded-proto", "https")
        .send()
        .await
        .expect("peer tabs req");
    assert_eq!(peer_tabs_resp.status(), reqwest::StatusCode::FORBIDDEN);

    // Connect 4 ACP `/ws` clients concurrently:
    // 1) Alice (owner, HTTPS) - SHOULD receive her own `pty_tabs_changed`
    // 2) Bob (different owner, HTTPS) - MUST NOT receive Alice's `pty_tabs_changed`
    // 3) Peer (`tag:redstart`, SESSIONS only, HTTPS) - MUST NOT receive Alice's `pty_tabs_changed`
    // 4) Alice over plaintext HTTP proxy - MUST NOT receive `pty_tabs_changed`
    let mut ws_alice_https =
        connect_acp_ws_as_proxy_peer(addr, "100.64.0.10", Some("alice@example.com"), "https").await;
    let mut ws_bob_https =
        connect_acp_ws_as_proxy_peer(addr, "100.64.0.11", Some("bob@example.com"), "https").await;
    let mut ws_peer_https = connect_acp_ws_as_proxy_peer(addr, "100.64.0.12", None, "https").await;
    let mut ws_alice_http =
        connect_acp_ws_as_proxy_peer(addr, "100.64.0.10", Some("alice@example.com"), "http").await;

    // Create a Private Shell tab owned by Alice and emit an OSC 7501 status detail.
    let attached = pty_registry
        .create_session_with_options(
            None,
            &cwd,
            80,
            24,
            "ts-login:alice@example.com".to_owned(),
            Some("Prod DB"),
            true,
        )
        .expect("create alice tab");
    let alice_sid = attached.session_id.clone();
    let stdin_tx = attached.session.stdin_sender().expect("stdin");
    stdin_tx
        .send(zeroize::Zeroizing::new(
            b"printf '\\033]7501;needs_input;Confirm prod deploy key\\007'\n".to_vec(),
        ))
        .await
        .expect("send osc");

    // Wait for Alice's secure `/ws` to observe the OSC 7501 `pty_tabs_changed` event.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut alice_saw_status = false;
    while Instant::now() < deadline && !alice_saw_status {
        let rem = deadline.saturating_duration_since(Instant::now());
        if let Ok(Some(Ok(WsMsg::Text(txt)))) =
            tokio::time::timeout(rem, ws_alice_https.next()).await
            && let Ok(val) = serde_json::from_str::<Value>(&txt)
            && val.pointer("/params/action").and_then(Value::as_str) == Some("pty_tabs_changed")
            && val.pointer("/params/status").and_then(Value::as_str) == Some("needs_input")
        {
            assert_eq!(
                val.pointer("/params/detail").and_then(Value::as_str),
                Some("Confirm prod deploy key")
            );
            assert_eq!(
                val.pointer("/params/label").and_then(Value::as_str),
                Some("Prod DB")
            );
            alice_saw_status = true;
        }
    }
    assert!(
        alice_saw_status,
        "owner Alice on secure /ws must receive her own pty_tabs_changed status event"
    );

    // Deterministic barrier: ping all other WebSockets and verify ZERO leaked `pty_tabs_changed` frames.
    assert!(
        drain_ws_until_pong_collecting_pty_events(&mut ws_bob_https, 101)
            .await
            .is_empty(),
        "non-owner Bob must never receive Alice's pty_tabs_changed frames"
    );
    assert!(
        drain_ws_until_pong_collecting_pty_events(&mut ws_peer_https, 102)
            .await
            .is_empty(),
        "restricted TailscalePeer must never receive pty_tabs_changed frames"
    );
    assert!(
        drain_ws_until_pong_collecting_pty_events(&mut ws_alice_http, 103)
            .await
            .is_empty(),
        "plaintext HTTP /ws must never receive pty_tabs_changed frames"
    );

    pty_registry.terminate(&alice_sid);
    let _ = std::fs::remove_dir_all(&cwd);
}
