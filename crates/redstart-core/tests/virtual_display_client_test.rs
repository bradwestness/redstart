use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use redstart_core::{
    CoreDisplayReticle, CoreRawNotification, CoreVirtualDisplaySummary,
    RedstartVirtualDisplayClient, VirtualDisplayEventListener, core_classify_raw_notification,
    core_derive_vdisplay_ws_url, core_validate_sandbox_url,
};
use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayReticle, VDISPLAY_PROTOCOL_VERSION, VideoFrameFormat,
    VirtualDisplayClientHello, VirtualDisplayFrame, VirtualDisplayHandshakeKeypair,
    VirtualDisplayRole, VirtualDisplayServerHello, VirtualDisplaySessionSummary,
};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message as WsMsg;

type RecordedFrame = (u16, u16, u32, String, Vec<u8>);

struct RecordingListener {
    connected: Mutex<Option<(String, CoreVirtualDisplaySummary)>>,
    frames: Mutex<Vec<RecordedFrame>>,
    reticles: Mutex<Vec<CoreDisplayReticle>>,
    closed: Mutex<Option<String>>,
    notify: Arc<Notify>,
}

impl RecordingListener {
    fn new() -> Self {
        Self {
            connected: Mutex::new(None),
            frames: Mutex::new(Vec::new()),
            reticles: Mutex::new(Vec::new()),
            closed: Mutex::new(None),
            notify: Arc::new(Notify::new()),
        }
    }
}

impl VirtualDisplayEventListener for RecordingListener {
    fn on_connected(&self, fingerprint: String, summary: CoreVirtualDisplaySummary) {
        *self.connected.lock().unwrap() = Some((fingerprint, summary));
        self.notify.notify_waiters();
    }

    fn on_frame(&self, width: u16, height: u16, seq: u32, mime_type: String, image_bytes: Vec<u8>) {
        self.frames
            .lock()
            .unwrap()
            .push((width, height, seq, mime_type, image_bytes));
        self.notify.notify_waiters();
    }

    fn on_state_changed(&self, _summary: CoreVirtualDisplaySummary) {
        self.notify.notify_waiters();
    }

    fn on_reticle(&self, reticle: CoreDisplayReticle) {
        self.reticles.lock().unwrap().push(reticle);
        self.notify.notify_waiters();
    }

    fn on_error(&self, _message: String) {
        self.notify.notify_waiters();
    }

    fn on_closed(&self, reason: String) {
        *self.closed.lock().unwrap() = Some(reason);
        self.notify.notify_waiters();
    }
}

struct SharedListener(Arc<RecordingListener>);

impl VirtualDisplayEventListener for SharedListener {
    fn on_connected(&self, fingerprint: String, summary: CoreVirtualDisplaySummary) {
        self.0.on_connected(fingerprint, summary);
    }
    fn on_frame(&self, width: u16, height: u16, seq: u32, mime_type: String, image_bytes: Vec<u8>) {
        self.0.on_frame(width, height, seq, mime_type, image_bytes);
    }
    fn on_state_changed(&self, summary: CoreVirtualDisplaySummary) {
        self.0.on_state_changed(summary);
    }
    fn on_reticle(&self, reticle: CoreDisplayReticle) {
        self.0.on_reticle(reticle);
    }
    fn on_error(&self, message: String) {
        self.0.on_error(message);
    }
    fn on_closed(&self, reason: String) {
        self.0.on_closed(reason);
    }
}

#[test]
fn derives_vdisplay_ws_url_and_validates_sandbox_urls() {
    assert_eq!(
        core_derive_vdisplay_ws_url("wss://host.ts.net/acp/agy").as_deref(),
        Some("wss://host.ts.net/acp/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("wss://host.ts.net/workstation/acp/agy").as_deref(),
        Some("wss://host.ts.net/workstation/acp/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("wss://host.ts.net/workstation/acp").as_deref(),
        Some("wss://host.ts.net/workstation/acp/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("wss://host.ts.net/workstation/ws").as_deref(),
        Some("wss://host.ts.net/workstation/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("https://host.ts.net/acp").as_deref(),
        Some("wss://host.ts.net/acp/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("https://host.ts.net/workstation/acp/agy?token=abc#frag")
            .as_deref(),
        Some("wss://host.ts.net/workstation/acp/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("http://127.0.0.1:9123/ws").as_deref(),
        Some("ws://127.0.0.1:9123/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("ws://127.0.0.1:9123/ws").as_deref(),
        Some("ws://127.0.0.1:9123/ws/vdisplay")
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("ws://192.168.1.50:9123/ws"),
        None
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("wss://user:pass@host.ts.net/acp"),
        None
    );
    assert_eq!(
        core_derive_vdisplay_ws_url("wss://host.ts.net/sub/../acp"),
        None
    );
    assert_eq!(
        core_validate_sandbox_url("https://example.com").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(core_validate_sandbox_url("file:///etc/passwd"), None);
}

#[test]
fn classifies_vdisplay_takeover_and_changed_phone_actions() {
    let takeover = r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"notify","title":"Virtual Browser Needs You","body":"Complete 2FA (https://example.com)","display_id":"vd-7"}}"#;
    assert_eq!(
        core_classify_raw_notification(takeover),
        CoreRawNotification::VirtualDisplayTakeover {
            display_id: "vd-7".to_owned(),
            title: "Virtual Browser Needs You".to_owned(),
            body: "Complete 2FA (https://example.com)".to_owned(),
        }
    );

    let changed = r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"vdisplay_changed","display":{"id":"vd-7"}}}"#;
    assert_eq!(
        core_classify_raw_notification(changed),
        CoreRawNotification::VirtualDisplayChanged {
            display_id: Some("vd-7".to_owned()),
        }
    );

    let plain_notify = r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"notify","title":"Done","body":"All tests passed"}}"#;
    assert_eq!(
        core_classify_raw_notification(plain_notify),
        CoreRawNotification::Notify {
            title: "Done".to_owned(),
            body: "All tests passed".to_owned(),
            session_id: None,
            raw_agent_id: String::new(),
        }
    );
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn vdisplay_client_completes_e2ee_handshake_streams_frames_and_sends_controls() {
    let listener_tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener_tcp.local_addr().expect("addr");

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener_tcp.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("ws accept");
        let WsMsg::Text(hello_txt) = ws.next().await.unwrap().unwrap() else {
            panic!("expected client_hello");
        };
        let hello: VirtualDisplayClientHello = serde_json::from_str(&hello_txt).unwrap();
        let kp = VirtualDisplayHandshakeKeypair::generate().unwrap();
        let s_pub = kp.pub_key_b64();
        let s_salt = kp.salt_b64();
        let (mut cipher, fp) = kp
            .finish(VirtualDisplayRole::Server, &hello.pub_key, &hello.salt)
            .unwrap();
        let reply = VirtualDisplayServerHello {
            msg_type: "server_hello".to_owned(),
            v: VDISPLAY_PROTOCOL_VERSION,
            pub_key: s_pub,
            salt: s_salt,
            fingerprint: fp,
            session: VirtualDisplaySessionSummary {
                id: hello.display_id,
                backend: "mock-cdp".to_owned(),
                url: "https://example.com".to_owned(),
                title: "Example".to_owned(),
                width: 1280,
                height: 800,
                control_mode: DisplayControlMode::AgentAutonomous,
                computer_use_enabled: true,
                viewer_count: 1,
                created_at_ms: 1,
                last_activity_ms: 2,
                takeover_reason: None,
            },
        };
        ws.send(WsMsg::Text(serde_json::to_string(&reply).unwrap().into()))
            .await
            .unwrap();

        // Send encrypted video frame + reticle.
        let w1 = cipher
            .seal_frame(&VirtualDisplayFrame::VideoFrame {
                format: VideoFrameFormat::Jpeg,
                width: 1280,
                height: 800,
                seq: 7,
                payload: vec![0xFF, 0xD8, 0xFF, 0xD9],
            })
            .unwrap();
        ws.send(WsMsg::Binary(w1.into())).await.unwrap();

        let w2 = cipher
            .seal_frame(&VirtualDisplayFrame::Reticle(DisplayReticle {
                x: 200.0,
                y: 100.0,
                action: "click".to_owned(),
                label: Some("OK".to_owned()),
                expires_ms: 1000,
            }))
            .unwrap();
        ws.send(WsMsg::Binary(w2.into())).await.unwrap();

        // Verify client replies Pong to server Ping frames so liveness checks succeed.
        ws.send(WsMsg::Ping(b"hb".to_vec().into())).await.unwrap();
        let WsMsg::Pong(pong_payload) = ws.next().await.unwrap().unwrap() else {
            panic!("expected Pong reply to server Ping");
        };
        assert_eq!(pong_payload.as_ref(), b"hb");

        // Expect client control transition frame.
        let WsMsg::Binary(c_bin) = ws.next().await.unwrap().unwrap() else {
            panic!("expected binary control frame");
        };
        let c_frame = cipher.open_frame(&c_bin).unwrap();
        assert_eq!(
            c_frame,
            VirtualDisplayFrame::Control {
                mode: DisplayControlMode::HumanControl
            }
        );

        let w3 = cipher
            .seal_frame(&VirtualDisplayFrame::Closed {
                reason: "done".to_owned(),
            })
            .unwrap();
        ws.send(WsMsg::Binary(w3.into())).await.unwrap();
    });

    let rec = Arc::new(RecordingListener::new());
    let client = RedstartVirtualDisplayClient::new(
        format!("ws://{addr}/ws/vdisplay"),
        None,
        Box::new(SharedListener(Arc::clone(&rec))),
    );
    client
        .connect("vd-test".to_owned(), 8, 72)
        .await
        .expect("connect");

    // Wait for frame + reticle using Notify (deterministic, no fixed sleep).
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while rec.frames.lock().unwrap().is_empty() || rec.reticles.lock().unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for frame/reticle"
        );
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(50), rec.notify.notified()).await;
    }

    assert!(client.set_control_mode("human_control"));

    while rec.closed.lock().unwrap().is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for close"
        );
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(50), rec.notify.notified()).await;
    }

    server_task.await.expect("server ok");
    assert_eq!(rec.frames.lock().unwrap()[0].2, 7);
    assert_eq!(rec.reticles.lock().unwrap()[0].label.as_deref(), Some("OK"));
    assert_eq!(rec.closed.lock().unwrap().as_deref(), Some("done"));
}

#[tokio::test]
async fn vdisplay_client_disconnect_during_handshake_prevents_leaked_stream() {
    let listener_tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener_tcp.local_addr().expect("addr");
    let hello_received = Arc::new(Notify::new());
    let release_server = Arc::new(Notify::new());

    let hr = Arc::clone(&hello_received);
    let rs = Arc::clone(&release_server);
    let server_task = tokio::spawn(async move {
        let (stream, _) = listener_tcp.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("ws accept");
        let WsMsg::Text(hello_txt) = ws.next().await.unwrap().unwrap() else {
            panic!("expected client_hello");
        };
        let hello: VirtualDisplayClientHello = serde_json::from_str(&hello_txt).unwrap();
        hr.notify_waiters();
        rs.notified().await;

        let kp = VirtualDisplayHandshakeKeypair::generate().unwrap();
        let s_pub = kp.pub_key_b64();
        let s_salt = kp.salt_b64();
        let (_, fp) = kp
            .finish(VirtualDisplayRole::Server, &hello.pub_key, &hello.salt)
            .unwrap();
        let reply = VirtualDisplayServerHello {
            msg_type: "server_hello".to_owned(),
            v: VDISPLAY_PROTOCOL_VERSION,
            pub_key: s_pub,
            salt: s_salt,
            fingerprint: fp,
            session: VirtualDisplaySessionSummary {
                id: hello.display_id,
                backend: "mock-cdp".to_owned(),
                url: "https://example.com".to_owned(),
                title: "Example".to_owned(),
                width: 1280,
                height: 800,
                control_mode: DisplayControlMode::HumanControl,
                computer_use_enabled: false,
                viewer_count: 1,
                created_at_ms: 1,
                last_activity_ms: 2,
                takeover_reason: None,
            },
        };
        let _ = ws
            .send(WsMsg::Text(serde_json::to_string(&reply).unwrap().into()))
            .await;
    });

    let rec = Arc::new(RecordingListener::new());
    let client = RedstartVirtualDisplayClient::new(
        format!("ws://{addr}/ws/vdisplay"),
        None,
        Box::new(SharedListener(Arc::clone(&rec))),
    );
    let c_conn = Arc::clone(&client);
    let connect_task =
        tokio::spawn(async move { c_conn.connect("vd-race".to_owned(), 8, 72).await });

    tokio::time::timeout(std::time::Duration::from_secs(2), hello_received.notified())
        .await
        .expect("hello received");
    client.disconnect();
    release_server.notify_waiters();

    let res = connect_task.await.expect("join");
    assert!(res.is_err(), "connect after disconnect must fail");
    assert!(
        rec.connected.lock().unwrap().is_none(),
        "stale connect must never invoke on_connected after disconnect"
    );
    assert!(
        !client.set_control_mode("paused"),
        "disconnected client must not have an active outbound channel"
    );
    server_task.await.expect("server ok");
}
