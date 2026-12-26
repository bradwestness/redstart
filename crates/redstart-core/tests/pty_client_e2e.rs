//! End-to-end tests for `RedstartPtyClient` against `redstart-server`'s `/ws/pty` and `/acp/ws/pty`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redstart_core::{
    PtyEventListener, PtyScreenSnapshot, RedstartError, RedstartPtyClient, core_resolve_pty_ws_url,
};
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const TEST_TOKEN: &str = "core-pty-e2e-token-9876543210";
const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
enum RecordedPtyEvent {
    Connected {
        shell: String,
        cwd: String,
        fingerprint: String,
    },
    Reconnecting {
        attempt: u32,
        reason: String,
    },
    ScreenUpdated(PtyScreenSnapshot),
    Exited(i32),
    Error(String),
    Closed,
}

struct ChannelListener {
    tx: mpsc::UnboundedSender<RecordedPtyEvent>,
}

impl PtyEventListener for ChannelListener {
    fn on_connected(&self, shell: String, cwd: String, fingerprint: String) {
        let _ = self.tx.send(RecordedPtyEvent::Connected {
            shell,
            cwd,
            fingerprint,
        });
    }

    fn on_tab_attached(&self, _session_id: String, _label: String, _persistent: bool) {}

    fn on_reconnecting(&self, attempt: u32, reason: String) {
        let _ = self
            .tx
            .send(RecordedPtyEvent::Reconnecting { attempt, reason });
    }

    fn on_screen_updated(&self, snapshot: PtyScreenSnapshot) {
        let _ = self.tx.send(RecordedPtyEvent::ScreenUpdated(snapshot));
    }

    fn on_foreground_process_changed(&self, _process: Option<String>) {}

    fn on_program_status_changed(&self, _status: Option<String>, _detail: Option<String>) {}

    fn on_exited(&self, exit_code: i32) {
        let _ = self.tx.send(RecordedPtyEvent::Exited(exit_code));
    }

    fn on_error(&self, message: String) {
        let _ = self.tx.send(RecordedPtyEvent::Error(message));
    }

    fn on_closed(&self) {
        let _ = self.tx.send(RecordedPtyEvent::Closed);
    }
}

fn snapshot_plain_text(snap: &PtyScreenSnapshot) -> String {
    snap.lines
        .iter()
        .map(|row| {
            row.spans
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn spawn_test_server(token: Option<&str>) -> (SocketAddr, PathBuf) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let cwd = std::env::temp_dir().join(format!(
        "redstart-core-pty-e2e-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&cwd).expect("create temp cwd");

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

    let router = build_router_with_db(state, db);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, cwd)
}

#[tokio::test]
async fn rejects_insecure_non_loopback_and_malformed_pty_urls() {
    for bad_url in [
        "ws://192.168.1.50:9123/ws/pty",
        "ws://example.com/acp/ws/pty",
        "http://127.0.0.1:9123/ws/pty",
        "ws://user:pass@127.0.0.1:9123/ws/pty",
    ] {
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = RedstartPtyClient::new(
            bad_url.to_owned(),
            Some(TEST_TOKEN.to_owned()),
            80,
            24,
            None,
            Box::new(ChannelListener { tx }),
        );
        let err = client
            .connect()
            .await
            .expect_err("insecure or malformed URL must be rejected");
        assert!(
            matches!(err, RedstartError::InvalidUrl { .. }),
            "expected InvalidUrl for {bad_url}, got {err:?}"
        );
    }
}

#[tokio::test]
async fn rejects_unauthenticated_pty_connection() {
    let (addr, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;
    let url = core_resolve_pty_ws_url(&format!("ws://{addr}/acp"));
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = RedstartPtyClient::new(
        url,
        Some("wrong-token".to_owned()),
        80,
        24,
        Some(cwd.to_string_lossy().into_owned()),
        Box::new(ChannelListener { tx }),
    );
    let err = client
        .connect()
        .await
        .expect_err("wrong bearer token must fail");
    assert!(
        matches!(err, RedstartError::ConnectionFailed { .. }),
        "expected ConnectionFailed, got {err:?}"
    );
    let _ = std::fs::remove_dir_all(&cwd);
}

#[cfg(unix)]
#[tokio::test]
async fn connects_runs_command_resizes_and_reports_exit_cleanly() {
    let (addr, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;
    let url = core_resolve_pty_ws_url(&format!("ws://{addr}/acp/agy?ignored=1#frag"));
    assert_eq!(url, format!("ws://{addr}/acp/ws/pty"));

    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = RedstartPtyClient::new(
        url,
        Some(TEST_TOKEN.to_owned()),
        80,
        24,
        Some(cwd.to_string_lossy().into_owned()),
        Box::new(ChannelListener { tx }),
    );

    client.connect().await.expect("connect e2ee pty");

    let first = tokio::time::timeout(EVENT_TIMEOUT, rx.recv())
        .await
        .expect("connected timeout")
        .expect("connected event");
    match first {
        RecordedPtyEvent::Connected {
            shell,
            cwd: reported_cwd,
            fingerprint,
        } => {
            assert!(!shell.is_empty(), "shell label must be non-empty");
            assert!(!reported_cwd.is_empty(), "cwd must be non-empty");
            assert_eq!(fingerprint.len(), 9, "expected XXXX-XXXX fingerprint");
            assert_eq!(&fingerprint[4..5], "-");
        }
        other => panic!("expected Connected first, got {other:?}"),
    }

    client.resize(110, 32).await.expect("resize pty");
    let resized_snap = client.snapshot();
    assert_eq!((resized_snap.cols, resized_snap.rows), (110, 32));

    let cmd = b"printf 'REDSTART_CORE_PTY_OK_42\\n'; exit 0\r";
    client.send_input(cmd.to_vec()).await.expect("send command");

    let mut saw_marker = false;
    let mut exit_code: Option<i32> = None;
    let mut saw_closed = false;

    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while !saw_closed {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for PTY exit/close");
        let ev = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("event wait timeout")
            .expect("channel open");
        match ev {
            RecordedPtyEvent::ScreenUpdated(snap) => {
                if snapshot_plain_text(&snap).contains("REDSTART_CORE_PTY_OK_42") {
                    saw_marker = true;
                }
            }
            RecordedPtyEvent::Exited(code) => {
                exit_code = Some(code);
            }
            RecordedPtyEvent::Error(msg) => {
                panic!("unexpected PTY error during normal exit: {msg}");
            }
            RecordedPtyEvent::Closed => {
                saw_closed = true;
            }
            RecordedPtyEvent::Connected { .. } => panic!("duplicate Connected event"),
            RecordedPtyEvent::Reconnecting { .. } => panic!("unexpected Reconnecting event"),
        }
    }

    assert!(
        saw_marker,
        "expected command output marker in screen snapshot"
    );
    assert_eq!(exit_code, Some(0), "expected clean exit code 0");

    let _ = std::fs::remove_dir_all(&cwd);
}

#[cfg(unix)]
#[tokio::test]
async fn close_clears_screen_buffer_and_emits_closed_once() {
    let (addr, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;
    let url = core_resolve_pty_ws_url(&format!("ws://{addr}"));
    assert_eq!(url, format!("ws://{addr}/ws/pty"));

    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = RedstartPtyClient::new(
        url,
        Some(TEST_TOKEN.to_owned()),
        80,
        24,
        Some(cwd.to_string_lossy().into_owned()),
        Box::new(ChannelListener { tx }),
    );

    client.connect().await.expect("connect");
    let _ = tokio::time::timeout(EVENT_TIMEOUT, rx.recv())
        .await
        .expect("connected");

    client
        .send_input(b"printf 'SENSITIVE_SECRET_TOKEN_99\\n'\r".to_vec())
        .await
        .expect("send input");

    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for marker output");
        let ev = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("recv")
            .expect("open");
        if let RecordedPtyEvent::ScreenUpdated(snap) = ev
            && snapshot_plain_text(&snap).contains("SENSITIVE_SECRET_TOKEN_99")
        {
            break;
        }
    }

    client.close();
    // Calling close() twice must not panic or double-emit Closed.
    client.close();

    let cleared = snapshot_plain_text(&client.snapshot());
    assert!(
        !cleared.contains("SENSITIVE_SECRET_TOKEN_99"),
        "close() must clear terminal buffer in memory"
    );
    assert!(matches!(
        client.send_input(b"echo hi\r".to_vec()).await,
        Err(RedstartError::NotConnected)
    ));

    let mut closed_count = 0usize;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, RecordedPtyEvent::Closed) {
            closed_count += 1;
        }
    }
    assert_eq!(closed_count, 1, "expected exactly one Closed callback");

    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn resolves_pty_ws_urls_and_sanitizes_suggested_commands() {
    use redstart_core::{
        CoreRawNotification, core_classify_raw_notification, core_is_secure_pty_url,
        core_sanitize_terminal_command,
    };

    assert_eq!(core_resolve_pty_ws_url("wss://h/acp"), "wss://h/acp/ws/pty");
    assert_eq!(
        core_resolve_pty_ws_url("wss://h/acp/agy"),
        "wss://h/acp/ws/pty"
    );
    assert_eq!(
        core_resolve_pty_ws_url("wss://h/sub/acp/claude?token=bad#frag"),
        "wss://h/sub/acp/ws/pty"
    );
    assert_eq!(core_resolve_pty_ws_url("wss://h/ws"), "wss://h/ws/pty");
    assert_eq!(core_resolve_pty_ws_url("wss://h"), "wss://h/ws/pty");
    assert_eq!(core_resolve_pty_ws_url("wss://h/"), "wss://h/ws/pty");
    assert_eq!(
        core_resolve_pty_ws_url("wss://h/ws/pty?x=1#y"),
        "wss://h/ws/pty"
    );
    assert_eq!(
        core_resolve_pty_ws_url("wss://h/acp/ws/pty/"),
        "wss://h/acp/ws/pty"
    );
    assert_eq!(
        core_resolve_pty_ws_url("ws://[::1]:9123/acp"),
        "ws://[::1]:9123/acp/ws/pty"
    );
    assert_eq!(core_resolve_pty_ws_url("wss://u:p@h/acp"), "");
    assert_eq!(core_resolve_pty_ws_url("ftp://h/acp"), "");

    assert!(core_is_secure_pty_url("wss://host.ts.net/acp/ws/pty"));
    assert!(core_is_secure_pty_url("ws://127.0.0.1:9123/ws/pty"));
    assert!(!core_is_secure_pty_url("ws://192.168.1.10:9123/ws/pty"));
    assert_eq!(
        core_sanitize_terminal_command("  cargo test\r\n\x1b[31m  "),
        Some("cargo test[31m".to_owned())
    );
    assert_eq!(core_sanitize_terminal_command("\r\n\x1b\t"), None);

    let classified = core_classify_raw_notification(
        r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","command":"gh auth login\r\n\u202e\u200b --web","reason":null,"cwd":"/tmp/demo"}}"#,
    );
    assert_eq!(
        classified,
        CoreRawNotification::SuggestTerminalCommand {
            command: "gh auth login --web".to_owned(),
            reason: None,
            cwd: Some("/tmp/demo".to_owned()),
            session_id: None,
        }
    );
    assert_eq!(
        core_classify_raw_notification(
            r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","sessionId":"  sess-42  ","command":"cargo test","reason":"Run suite","cwd":"/repo"}}"#,
        ),
        CoreRawNotification::SuggestTerminalCommand {
            command: "cargo test".to_owned(),
            reason: Some("Run suite".to_owned()),
            cwd: Some("/repo".to_owned()),
            session_id: Some("sess-42".to_owned()),
        }
    );
    assert_eq!(
        core_classify_raw_notification(
            r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","command":"\r\n\t"}}"#
        ),
        CoreRawNotification::Ignored
    );
}

#[cfg(unix)]
#[tokio::test]
async fn synchronous_send_text_now_and_update_size_now_drive_live_pty() {
    let (addr, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;
    let url = core_resolve_pty_ws_url(&format!("ws://{addr}"));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = RedstartPtyClient::new(
        url,
        Some(TEST_TOKEN.to_owned()),
        80,
        24,
        Some(cwd.to_string_lossy().into_owned()),
        Box::new(ChannelListener { tx }),
    );

    // Pre-handshake resize is stored and sent automatically on connect.
    client.update_size_now(96, 30);
    assert!(!client.send_text_now("ignored", false));

    client.connect().await.expect("connect");
    let _ = tokio::time::timeout(EVENT_TIMEOUT, rx.recv())
        .await
        .expect("connected");
    assert_eq!(client.snapshot().cols, 96);
    assert_eq!(client.snapshot().rows, 30);

    assert!(client.send_text_now("printf 'SYNC_NOW_OK'\n", false));
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for SYNC_NOW_OK");
        let ev = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("recv")
            .expect("open");
        if let RecordedPtyEvent::ScreenUpdated(snap) = ev
            && snapshot_plain_text(&snap).contains("SYNC_NOW_OK")
        {
            break;
        }
    }

    client.disconnect();
    let _ = std::fs::remove_dir_all(&cwd);
}

#[cfg(unix)]
async fn spawn_droppable_tcp_proxy(
    server_addr: SocketAddr,
) -> (
    SocketAddr,
    Arc<tokio::sync::Notify>,
    tokio::task::JoinHandle<()>,
) {
    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("proxy bind");
    let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
    let drop_active = Arc::new(tokio::sync::Notify::new());
    let drop_active_srv = Arc::clone(&drop_active);
    let proxy_task = tokio::spawn(async move {
        while let Ok((mut client_tcp, _)) = proxy_listener.accept().await {
            let drop_sig = Arc::clone(&drop_active_srv);
            tokio::spawn(async move {
                let Ok(mut server_tcp) = tokio::net::TcpStream::connect(server_addr).await else {
                    return;
                };
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut client_tcp, &mut server_tcp) => {}
                    () = drop_sig.notified() => {}
                }
            });
        }
    });
    (proxy_addr, drop_active, proxy_task)
}

#[cfg(unix)]
async fn wait_for_screen_marker(rx: &mut mpsc::UnboundedReceiver<RecordedPtyEvent>, marker: &str) {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for {marker}");
        let ev = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("recv")
            .expect("open");
        if let RecordedPtyEvent::ScreenUpdated(snap) = ev
            && snapshot_plain_text(&snap).contains(marker)
        {
            return;
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn auto_reconnects_after_transport_drop_without_clearing_screen_and_resumes_io() {
    let (server_addr, cwd) = spawn_test_server(Some(TEST_TOKEN)).await;
    let (proxy_addr, drop_active, proxy_task) = spawn_droppable_tcp_proxy(server_addr).await;

    let url = core_resolve_pty_ws_url(&format!("ws://{proxy_addr}"));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = RedstartPtyClient::new(
        url,
        Some(TEST_TOKEN.to_owned()),
        90,
        28,
        Some(cwd.to_string_lossy().into_owned()),
        Box::new(ChannelListener { tx }),
    );
    client.connect().await.expect("initial connect");

    let fp1 = match tokio::time::timeout(EVENT_TIMEOUT, rx.recv())
        .await
        .expect("connected timeout")
        .expect("open")
    {
        RecordedPtyEvent::Connected { fingerprint, .. } => fingerprint,
        other => panic!("expected initial Connected, got {other:?}"),
    };

    client
        .send_input(b"export CORE_PERSIST=SURVIVED_99; printf 'BEFORE_DROP_111\\n'\r".to_vec())
        .await
        .expect("send setup");
    wait_for_screen_marker(&mut rx, "BEFORE_DROP_111").await;

    // Forcibly sever the TCP connection to simulate a sudden Wi-Fi/5G drop.
    drop_active.notify_waiters();

    let mut saw_reconnecting = false;
    let mut fp2 = String::new();
    let reconnect_deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while fp2.is_empty() {
        let remaining = reconnect_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for auto-reconnect");
        let ev = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("reconnect recv")
            .expect("open");
        match ev {
            RecordedPtyEvent::Reconnecting { attempt, reason } => {
                assert!(attempt >= 1);
                assert_ne!(reason, "");
                saw_reconnecting = true;
                client.reconnect_now();
            }
            RecordedPtyEvent::Connected { fingerprint, .. } => {
                fp2 = fingerprint;
            }
            RecordedPtyEvent::Error(msg) => panic!("unexpected fatal error during drop: {msg}"),
            RecordedPtyEvent::Closed => panic!("client must reconnect rather than closing"),
            RecordedPtyEvent::ScreenUpdated(_) | RecordedPtyEvent::Exited(_) => {}
        }
    }

    assert!(saw_reconnecting, "expected on_reconnecting callback");
    assert_ne!(
        fp2, fp1,
        "resumed connection must establish a fresh forward-secret ECDH fingerprint"
    );
    assert!(
        snapshot_plain_text(&client.snapshot()).contains("BEFORE_DROP_111"),
        "existing terminal screen must remain intact across reconnect"
    );

    client
        .send_input(b"printf 'AFTER_DROP_%s\\n' \"$CORE_PERSIST\"; exit 0\r".to_vec())
        .await
        .expect("send post-reconnect command");

    let mut saw_after = false;
    let mut exit_code = None;
    let mut saw_closed = false;
    let finish_deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while !saw_closed {
        let remaining = finish_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for post-reconnect exit"
        );
        let ev = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("finish recv")
            .expect("open");
        match ev {
            RecordedPtyEvent::ScreenUpdated(snap) => {
                if snapshot_plain_text(&snap).contains("AFTER_DROP_SURVIVED_99") {
                    saw_after = true;
                }
            }
            RecordedPtyEvent::Exited(code) => exit_code = Some(code),
            RecordedPtyEvent::Closed => saw_closed = true,
            RecordedPtyEvent::Error(msg) => panic!("unexpected error after resume: {msg}"),
            RecordedPtyEvent::Connected { .. } | RecordedPtyEvent::Reconnecting { .. } => {}
        }
    }

    assert!(
        saw_after,
        "expected surviving env var output after reconnect"
    );
    assert_eq!(exit_code, Some(0));

    proxy_task.abort();
    let _ = std::fs::remove_dir_all(&cwd);
}

#[cfg(unix)]
#[tokio::test]
async fn disconnect_from_non_tokio_thread_sends_explicit_close_and_terminates_server_pty() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let cwd = std::env::temp_dir().join(format!(
        "redstart-core-pty-non-tokio-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&cwd).expect("mkdir");

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let pty_registry =
        redstart_server::pty_registry::PtySessionRegistry::with_grace(Duration::from_secs(60));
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
    let router = redstart_server::pty_routes::build_router_with_db_and_pty_registry(
        state,
        db,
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

    let url = core_resolve_pty_ws_url(&format!("ws://{addr}"));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = RedstartPtyClient::new(
        url,
        Some(TEST_TOKEN.to_owned()),
        80,
        24,
        Some(cwd.to_string_lossy().into_owned()),
        Box::new(ChannelListener { tx }),
    );
    client.connect().await.expect("connect");
    let _ = tokio::time::timeout(EVENT_TIMEOUT, rx.recv())
        .await
        .expect("connected");
    assert_eq!(pty_registry.active_session_count(), 1);

    // Invoke synchronous `disconnect()` from a plain non-Tokio OS thread (mirrors Android UI thread).
    let client_for_thread = Arc::clone(&client);
    std::thread::spawn(move || client_for_thread.disconnect())
        .join()
        .expect("join disconnect thread");

    // Server must terminate the PTY immediately via encrypted PtyFrame::Close (not wait 60s grace).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if pty_registry.active_session_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        pty_registry.active_session_count(),
        0,
        "explicit disconnect from non-Tokio thread must immediately terminate server PTY"
    );

    let _ = std::fs::remove_dir_all(&cwd);
}
