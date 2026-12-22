//! Round 1 regression tests for Sandboxed Virtual Display concurrency, lifecycle,
//! control-mode arbitration, crash cleanup, shutdown races, and close teardown.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayInputEvent, DisplayPointerAction, HistoryDirection, MouseButton,
    VideoFrameFormat, VirtualDisplayFrame, VirtualDisplayHandshakeKeypair, VirtualDisplayRole,
    VirtualDisplayServerHello,
};
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::AppState;
use redstart_server::vdisplay_backend::{
    BoxFuture, CapturedFrame, PageMeta, VirtualDisplayBackend, VirtualDisplayLaunchOpts,
    VirtualDisplaySessionHandle,
};
use redstart_server::vdisplay_manager::{MAX_VIRTUAL_DISPLAYS, VirtualDisplayManager};
use redstart_server::vdisplay_routes::build_router_with_db_auth_and_vdisplay;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Notify, broadcast, watch};
use tokio_tungstenite::tungstenite::Message as WsMsg;

struct ControlledSession {
    tx: broadcast::Sender<Arc<CapturedFrame>>,
    events: std::sync::Mutex<Vec<String>>,
    input_entered: Arc<Notify>,
    input_release: Arc<Notify>,
    block_first_input: AtomicBool,
    close_delay: Duration,
    close_completed: Arc<AtomicBool>,
    crash_rx: watch::Receiver<bool>,
}

impl ControlledSession {
    fn new(
        block_first_input: bool,
        close_delay: Duration,
        crash_rx: watch::Receiver<bool>,
    ) -> Self {
        let (tx, _) = broadcast::channel(16);
        Self {
            tx,
            events: std::sync::Mutex::new(Vec::new()),
            input_entered: Arc::new(Notify::new()),
            input_release: Arc::new(Notify::new()),
            block_first_input: AtomicBool::new(block_first_input),
            close_delay,
            close_completed: Arc::new(AtomicBool::new(false)),
            crash_rx,
        }
    }

    fn recorded(&self) -> Vec<String> {
        self.events.lock().map_or_default(|g| g.clone())
    }
}

impl VirtualDisplaySessionHandle for ControlledSession {
    fn subscribe_frames(&self) -> broadcast::Receiver<Arc<CapturedFrame>> {
        self.tx.subscribe()
    }

    fn latest_frame(&self) -> Option<Arc<CapturedFrame>> {
        Some(Arc::new(CapturedFrame {
            format: VideoFrameFormat::Png,
            width: 1280,
            height: 800,
            seq: 1,
            payload: vec![0x89, 0x50, 0x4E, 0x47],
        }))
    }

    fn navigate(&self, url: String) -> BoxFuture<'_, Result<PageMeta, String>> {
        Box::pin(async move {
            Ok(PageMeta {
                url,
                title: "Controlled".to_owned(),
            })
        })
    }

    fn history(&self, _direction: HistoryDirection) -> BoxFuture<'_, Result<PageMeta, String>> {
        Box::pin(async move {
            Ok(PageMeta {
                url: "https://example.com".to_owned(),
                title: "Controlled".to_owned(),
            })
        })
    }

    fn dispatch_input(&self, event: DisplayInputEvent) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut log) = self.events.lock() {
                log.push(format!("{event:?}"));
            }
            if self.block_first_input.swap(false, Ordering::AcqRel) {
                self.input_entered.notify_waiters();
                self.input_release.notified().await;
            }
            Ok(())
        })
    }

    fn resize(&self, _w: u16, _h: u16) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn screenshot(&self) -> BoxFuture<'_, Result<CapturedFrame, String>> {
        Box::pin(async move {
            Ok(CapturedFrame {
                format: VideoFrameFormat::Png,
                width: 1280,
                height: 800,
                seq: 2,
                payload: vec![0x89, 0x50, 0x4E, 0x47],
            })
        })
    }

    fn current_meta(&self) -> BoxFuture<'_, PageMeta> {
        Box::pin(async move {
            PageMeta {
                url: "https://example.com".to_owned(),
                title: "Controlled".to_owned(),
            }
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if !self.close_delay.is_zero() {
                tokio::time::sleep(self.close_delay).await;
            }
            self.close_completed.store(true, Ordering::Release);
        })
    }

    fn wait_exit(&self) -> BoxFuture<'_, String> {
        let mut rx = self.crash_rx.clone();
        Box::pin(async move {
            let _ = rx.wait_for(|&c| c).await;
            "browser process exited".to_owned()
        })
    }
}

struct ControlledBackend {
    launch_gate: Option<Arc<Notify>>,
    launch_entered: Arc<Notify>,
    total_launches: Arc<AtomicUsize>,
    block_first_input: bool,
    close_delay: Duration,
    crash_tx: watch::Sender<bool>,
    last_session: std::sync::Mutex<Option<Arc<ControlledSession>>>,
}

impl ControlledBackend {
    fn new(
        launch_gate: Option<Arc<Notify>>,
        block_first_input: bool,
        close_delay: Duration,
    ) -> Self {
        let (crash_tx, _) = watch::channel(false);
        Self {
            launch_gate,
            launch_entered: Arc::new(Notify::new()),
            total_launches: Arc::new(AtomicUsize::new(0)),
            block_first_input,
            close_delay,
            crash_tx,
            last_session: std::sync::Mutex::new(None),
        }
    }

    fn last(&self) -> Arc<ControlledSession> {
        self.last_session
            .lock()
            .unwrap()
            .clone()
            .expect("session launched")
    }
}

impl VirtualDisplayBackend for ControlledBackend {
    fn backend_name(&self) -> &'static str {
        "controlled-mock"
    }

    fn launch(
        &self,
        _opts: VirtualDisplayLaunchOpts,
    ) -> BoxFuture<'_, Result<Arc<dyn VirtualDisplaySessionHandle>, String>> {
        Box::pin(async move {
            self.total_launches.fetch_add(1, Ordering::SeqCst);
            self.launch_entered.notify_waiters();
            if let Some(gate) = &self.launch_gate {
                gate.notified().await;
            }
            let session = Arc::new(ControlledSession::new(
                self.block_first_input,
                self.close_delay,
                self.crash_tx.subscribe(),
            ));
            *self.last_session.lock().unwrap() = Some(Arc::clone(&session));
            Ok(session as Arc<dyn VirtualDisplaySessionHandle>)
        })
    }
}

async fn spawn_server_with_backend(
    backend: Arc<dyn VirtualDisplayBackend>,
) -> (SocketAddr, Arc<VirtualDisplayManager>) {
    redstart_server::install_rustls_provider();
    let db = ServerDb::open_in_memory().await.expect("db");
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "dummy".to_owned(),
            label: "Dummy".to_owned(),
            command: "true".to_owned(),
            args: vec![],
            cwd: None,
        }],
        false,
        None,
    );
    let app_state = AppState {
        registry,
        token: Some(Arc::new("test-token".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let mgr = VirtualDisplayManager::with_backend(backend, true);
    let router = build_router_with_db_auth_and_vdisplay(
        app_state,
        db,
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::Off,
            ..TailscaleAuthConfig::default()
        },
        Arc::clone(&mgr),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, mgr)
}

#[tokio::test]
async fn desktop_close_mcp_is_blocked_during_human_control_and_paused() {
    let backend = Arc::new(ControlledBackend::new(None, false, Duration::ZERO));
    let (addr, mgr) = spawn_server_with_backend(Arc::clone(&backend) as _).await;
    let session = mgr
        .create_session(
            Some("https://example.com"),
            None,
            None,
            DisplayControlMode::HumanControl,
        )
        .await
        .expect("create");
    let client = reqwest::Client::new();

    for mode in [DisplayControlMode::HumanControl, DisplayControlMode::Paused] {
        mgr.set_control_mode(&session.id, mode, None)
            .await
            .expect("mode");
        let resp: Value = client
            .post(format!("http://{addr}/mcp"))
            .header("Authorization", "Bearer test-token")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "desktop_close", "arguments": { "display_id": session.id } }
            }))
            .send()
            .await
            .expect("call")
            .json()
            .await
            .expect("json");
        assert_eq!(
            resp.pointer("/result/isError"),
            Some(&json!(true)),
            "desktop_close must fail in {mode:?}"
        );
        assert_eq!(mgr.list_sessions().len(), 1);
    }

    mgr.set_control_mode(&session.id, DisplayControlMode::AgentAutonomous, None)
        .await
        .expect("handback");
    let ok_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "desktop_close", "arguments": { "display_id": session.id } }
        }))
        .send()
        .await
        .expect("call")
        .json()
        .await
        .expect("json");
    assert_eq!(ok_resp.pointer("/result/isError"), Some(&json!(false)));
    assert_eq!(mgr.list_sessions().len(), 0);
}

#[tokio::test]
async fn human_takeover_drains_inflight_agent_key_press_without_stuck_key() {
    let backend = Arc::new(ControlledBackend::new(None, true, Duration::ZERO));
    let mgr = VirtualDisplayManager::with_backend(Arc::clone(&backend) as _, true);
    let session = mgr
        .create_session(
            Some("https://example.com"),
            None,
            None,
            DisplayControlMode::AgentAutonomous,
        )
        .await
        .expect("create");
    let ctrl = backend.last();

    let entered = ctrl.input_entered.notified();
    let mgr_agent = Arc::clone(&mgr);
    let id_agent = session.id.clone();
    let key_task = tokio::spawn(async move {
        mgr_agent
            .agent_key_press(&id_agent, "Enter".to_owned(), true, false, false, false)
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered)
        .await
        .expect("agent entered dispatch_input");

    let mgr_human = Arc::clone(&mgr);
    let id_human = session.id.clone();
    let mut takeover_task = tokio::spawn(async move {
        mgr_human
            .set_control_mode(&id_human, DisplayControlMode::HumanControl, None)
            .await
    });

    // Takeover must wait for the in-flight key press to complete (cannot finish while blocked).
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut takeover_task)
            .await
            .is_err(),
        "set_control_mode must serialize behind in-flight agent op"
    );

    ctrl.input_release.notify_waiters();
    key_task.await.expect("join").expect("key press ok");
    let updated = tokio::time::timeout(Duration::from_secs(2), takeover_task)
        .await
        .expect("takeover finished")
        .expect("join")
        .expect("takeover ok");
    assert_eq!(updated.control_mode, DisplayControlMode::HumanControl);

    let events = ctrl.recorded();
    assert_eq!(events.len(), 2, "must dispatch both keyDown and keyUp");
    assert!(events[0].contains("down: true"));
    assert!(events[1].contains("down: false"));

    // Subsequent agent click must be rejected now that human owns control.
    let err = mgr
        .agent_action(
            &session.id,
            DisplayInputEvent::Pointer {
                action: DisplayPointerAction::Click,
                x: 10.0,
                y: 10.0,
                button: MouseButton::Left,
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(err.contains("human_control"));
    mgr.shutdown_all().await;
}

#[tokio::test]
async fn create_session_rejects_post_shutdown_and_prevents_spawn_storms() {
    let gate = Arc::new(Notify::new());
    let backend = Arc::new(ControlledBackend::new(
        Some(Arc::clone(&gate)),
        false,
        Duration::ZERO,
    ));
    let mgr = VirtualDisplayManager::with_backend(Arc::clone(&backend) as _, true);

    // Burst of 8 concurrent create_session calls must spawn at most MAX_VIRTUAL_DISPLAYS (4).
    let mut tasks = Vec::new();
    for _ in 0..(MAX_VIRTUAL_DISPLAYS + 4) {
        let m = Arc::clone(&mgr);
        tasks.push(tokio::spawn(async move {
            m.create_session(None, None, None, DisplayControlMode::HumanControl)
                .await
        }));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while backend.total_launches.load(Ordering::SeqCst) < MAX_VIRTUAL_DISPLAYS {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Shut down while all 4 launches are still blocked inside backend.launch().
    mgr.shutdown_all().await;
    gate.notify_waiters();

    for t in tasks {
        assert!(
            t.await.expect("join").is_err(),
            "all launches must fail after shutdown_all"
        );
    }
    assert_eq!(
        backend.total_launches.load(Ordering::SeqCst),
        MAX_VIRTUAL_DISPLAYS,
        "pending_launches must prevent spawning more than MAX_VIRTUAL_DISPLAYS"
    );
    assert_eq!(mgr.list_sessions().len(), 0);
    assert!(
        backend.last().close_completed.load(Ordering::Acquire),
        "late-finishing handle after shutdown must be closed immediately"
    );
}

#[tokio::test]
async fn unexpected_browser_exit_notifies_viewers_and_frees_slot() {
    let backend = Arc::new(ControlledBackend::new(None, false, Duration::ZERO));
    let (addr, mgr) = spawn_server_with_backend(Arc::clone(&backend) as _).await;
    let session = mgr
        .create_session(None, None, None, DisplayControlMode::HumanControl)
        .await
        .expect("create");
    let ctrl = backend.last();

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws/vdisplay?token=test-token"))
            .await
            .expect("ws");
    let kp = VirtualDisplayHandshakeKeypair::generate().expect("kp");
    let hello = kp.build_client_hello(session.id.clone(), Some(8), Some(72));
    ws.send(WsMsg::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .expect("hello");
    let WsMsg::Text(reply_txt) = ws.next().await.unwrap().unwrap() else {
        panic!("expected server_hello");
    };
    let reply: VirtualDisplayServerHello = serde_json::from_str(&reply_txt).expect("parse");
    let (mut cipher, _) = kp
        .finish(VirtualDisplayRole::Client, &reply.pub_key, &reply.salt)
        .expect("ecdh");

    // Simulate unexpected browser crash while viewer is attached.
    let _ = backend.crash_tx.send(true);

    let mut saw_closed = false;
    for _ in 0..8 {
        if let Ok(Some(Ok(WsMsg::Binary(bin)))) =
            tokio::time::timeout(Duration::from_secs(2), ws.next()).await
            && let Ok(VirtualDisplayFrame::Closed { reason }) = cipher.open_frame(&bin)
        {
            assert!(reason.contains("exited"), "unexpected reason: {reason}");
            saw_closed = true;
            break;
        }
    }
    assert!(saw_closed, "viewer must receive Closed on browser crash");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !mgr.list_sessions().is_empty() || !ctrl.close_completed.load(Ordering::Acquire) {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    mgr.shutdown_all().await;
}

#[tokio::test]
async fn client_closed_frame_completes_async_teardown_without_abort() {
    let backend = Arc::new(ControlledBackend::new(
        None,
        false,
        Duration::from_millis(120),
    ));
    let (addr, mgr) = spawn_server_with_backend(Arc::clone(&backend) as _).await;
    let session = mgr
        .create_session(None, None, None, DisplayControlMode::HumanControl)
        .await
        .expect("create");
    let ctrl = backend.last();

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws/vdisplay?token=test-token"))
            .await
            .expect("ws");
    let kp = VirtualDisplayHandshakeKeypair::generate().expect("kp");
    let hello = kp.build_client_hello(session.id.clone(), Some(8), Some(72));
    ws.send(WsMsg::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .expect("hello");
    let WsMsg::Text(reply_txt) = ws.next().await.unwrap().unwrap() else {
        panic!("expected server_hello");
    };
    let reply: VirtualDisplayServerHello = serde_json::from_str(&reply_txt).expect("parse");
    let (mut cipher, _) = kp
        .finish(VirtualDisplayRole::Client, &reply.pub_key, &reply.salt)
        .expect("ecdh");

    let wire_close = cipher
        .seal_frame(&VirtualDisplayFrame::Closed {
            reason: "client closed".to_owned(),
        })
        .expect("seal");
    ws.send(WsMsg::Binary(wire_close.into()))
        .await
        .expect("send close");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while !ctrl.close_completed.load(Ordering::Acquire) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "close_session teardown must finish even if out_task exits first"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert_eq!(mgr.list_sessions().len(), 0);
}

#[tokio::test]
async fn half_open_vdisplay_viewer_misses_pong_detaches_without_resetting_idle_clock() {
    let backend = Arc::new(ControlledBackend::new(None, false, Duration::ZERO));
    let (addr, mgr) = spawn_server_with_backend(Arc::clone(&backend) as _).await;
    mgr.set_ws_ping_interval(Duration::from_millis(80));
    let session = mgr
        .create_session(None, None, None, DisplayControlMode::HumanControl)
        .await
        .expect("create");

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws/vdisplay?token=test-token"))
            .await
            .expect("ws");
    let kp = VirtualDisplayHandshakeKeypair::generate().expect("kp");
    let hello = kp.build_client_hello(session.id.clone(), Some(8), Some(72));
    ws.send(WsMsg::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .expect("hello");
    let WsMsg::Text(reply_txt) = ws.next().await.unwrap().unwrap() else {
        panic!("expected server_hello");
    };
    let reply: VirtualDisplayServerHello = serde_json::from_str(&reply_txt).expect("parse");
    assert_eq!(reply.session.viewer_count, 1);
    let activity_at_attach = mgr.list_sessions()[0].last_activity_ms;

    // Hold `ws` open WITHOUT polling `ws.next()` or replying to Ping frames (simulates half-open TCP).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while mgr.list_sessions()[0].viewer_count != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "unresponsive viewer must be detached after missing WebSocket Pong deadline"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let after = &mgr.list_sessions()[0];
    assert_eq!(after.viewer_count, 0);
    assert_eq!(
        after.last_activity_ms, activity_at_attach,
        "detaching an unresponsive viewer must not reset last_activity_ms for the idle reaper"
    );
    drop(ws);
    mgr.shutdown_all().await;
}

#[tokio::test]
async fn responsive_vdisplay_viewer_stays_connected_across_ping_ticks() {
    let backend = Arc::new(ControlledBackend::new(None, false, Duration::ZERO));
    let (addr, mgr) = spawn_server_with_backend(Arc::clone(&backend) as _).await;
    mgr.set_ws_ping_interval(Duration::from_millis(60));
    let session = mgr
        .create_session(None, None, None, DisplayControlMode::HumanControl)
        .await
        .expect("create");

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws/vdisplay?token=test-token"))
            .await
            .expect("ws");
    let kp = VirtualDisplayHandshakeKeypair::generate().expect("kp");
    let hello = kp.build_client_hello(session.id.clone(), Some(8), Some(72));
    ws.send(WsMsg::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .expect("hello");
    let WsMsg::Text(_) = ws.next().await.unwrap().unwrap() else {
        panic!("expected server_hello");
    };

    let mut pings_seen = 0usize;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while pings_seen < 3 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for server WebSocket Ping frames"
        );
        match tokio::time::timeout(Duration::from_millis(500), ws.next()).await {
            Ok(Some(Ok(WsMsg::Ping(payload)))) => {
                pings_seen += 1;
                ws.send(WsMsg::Pong(payload)).await.expect("send pong");
            }
            Ok(Some(Ok(WsMsg::Binary(_) | WsMsg::Pong(_)))) => {}
            other => panic!("unexpected ws message while answering pings: {other:?}"),
        }
    }
    assert_eq!(
        mgr.list_sessions()[0].viewer_count,
        1,
        "viewer answering Pong frames must remain attached"
    );
    let _ = ws.close(None).await;
    mgr.shutdown_all().await;
}
