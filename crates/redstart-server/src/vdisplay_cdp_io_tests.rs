use std::process::Stdio;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message as WsMsg;

use crate::vdisplay_backend::CapturedFrame;
use crate::vdisplay_cdp_io::{CdpIoCommand, CdpIoContext, CdpSessionDims, run_cdp_io_loop};
use crate::vdisplay_cdp_proc::{ChildGuard, create_isolated_profile_dir};

fn assert_valid_cdp_int32_id(v: &Value) -> u64 {
    let id = v["id"].as_u64().expect("numeric id");
    let max_i32 = u64::try_from(i32::MAX).expect("i32 max");
    assert!(
        (1..=max_i32).contains(&id),
        "CDP command id must fit in Chromium crdtp int32_t (1..={max_i32}), got {id}: {v}"
    );
    id
}

async fn spawn_mock_cdp_loop(
    min_frame_interval: Duration,
    watchdog_interval: Duration,
) -> (
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    broadcast::Receiver<Arc<CapturedFrame>>,
    Arc<Mutex<CdpSessionDims>>,
    mpsc::Sender<CdpIoCommand>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("addr");
    let server_fut = async move {
        let (sock, _) = listener.accept().await.expect("accept");
        tokio_tungstenite::accept_async(sock)
            .await
            .expect("accept ws")
    };
    let client_fut = async move {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/"))
            .await
            .expect("connect ws");
        ws
    };
    let (server_ws, client_ws) = tokio::join!(server_fut, client_fut);

    let dir = create_isolated_profile_dir().expect("temp dir");
    #[cfg(unix)]
    let mut cmd = {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", "sleep 30"]).process_group(0);
        c
    };
    #[cfg(not(unix))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", "timeout /T 30 /NOBREAK"]);
        c
    };
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dummy");
    let guard = ChildGuard::new(child.id(), dir, child);

    let (cmd_tx, cmd_rx) = mpsc::channel(16);
    let (frame_tx, frame_rx) = broadcast::channel(16);
    let (exit_tx, _exit_rx) = watch::channel(false);
    let state = Arc::new(Mutex::new(CdpSessionDims {
        width: 1280,
        height: 800,
        quality: 72,
        url: "https://example.com".to_owned(),
        title: String::new(),
        latest_frame: None,
    }));
    let handle = tokio::spawn(run_cdp_io_loop(
        client_ws,
        CdpIoContext {
            cmd_rx,
            next_id: Arc::new(AtomicU32::new(0)),
            frame_tx,
            frame_seq: Arc::new(AtomicU32::new(1)),
            state: Arc::clone(&state),
            guard,
            exit_tx,
            min_frame_interval,
            watchdog_interval,
        },
    ));
    (server_ws, frame_rx, state, cmd_tx, handle)
}

#[tokio::test]
async fn trailing_edge_throttle_preserves_final_painted_frame_with_int32_ack_ids() {
    let (mut server_ws, mut frame_rx, state, _cmd_tx, handle) =
        spawn_mock_cdp_loop(Duration::from_millis(300), Duration::from_secs(60)).await;

    let f1 = BASE64.encode(b"frame-old-1");
    let f2 = BASE64.encode(b"frame-mid-2");
    let f3 = BASE64.encode(b"frame-final-3");
    for (sid, data) in [(1, f1), (2, f2), (3, f3)] {
        let msg = json!({
            "method": "Page.screencastFrame",
            "params": { "sessionId": sid, "data": data },
        })
        .to_string();
        server_ws.send(WsMsg::Text(msg.into())).await.expect("send");
    }

    let mut acked = Vec::new();
    for _ in 0..3 {
        let msg = tokio::time::timeout(Duration::from_secs(2), server_ws.next())
            .await
            .expect("ack timeout")
            .expect("stream")
            .expect("ws msg");
        let WsMsg::Text(txt) = msg else {
            panic!("expected text ack")
        };
        let v: Value = serde_json::from_str(&txt).expect("json");
        assert_valid_cdp_int32_id(&v);
        assert_eq!(v["method"], json!("Page.screencastFrameAck"));
        acked.push(v["params"]["sessionId"].as_i64().expect("sid"));
    }
    assert_eq!(acked, vec![1, 2, 3]);

    let got1 = tokio::time::timeout(Duration::from_secs(2), frame_rx.recv())
        .await
        .expect("f1 timeout")
        .expect("f1");
    assert_eq!(got1.payload, b"frame-old-1");

    let got2 = tokio::time::timeout(Duration::from_secs(2), frame_rx.recv())
        .await
        .expect("f3 timeout")
        .expect("f3");
    assert_eq!(got2.payload, b"frame-final-3");
    assert_eq!(
        state
            .lock()
            .expect("lock")
            .latest_frame
            .as_ref()
            .map(|f| f.payload.as_slice()),
        Some(b"frame-final-3".as_slice())
    );

    drop(server_ws);
    let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
}

#[tokio::test]
async fn load_event_rearms_screencast_and_watchdog_deduplicates_identical_frames() {
    let (mut server_ws, mut frame_rx, _state, _cmd_tx, handle) =
        spawn_mock_cdp_loop(Duration::from_millis(20), Duration::from_millis(80)).await;

    let load_ev = json!({ "method": "Page.loadEventFired", "params": {} }).to_string();
    server_ws
        .send(WsMsg::Text(load_ev.into()))
        .await
        .expect("send load");

    let mut saw_stop = false;
    let mut saw_start = false;
    let mut shot_count = 0usize;
    let shot_a = BASE64.encode(b"painted-new-page");
    let shot_b = BASE64.encode(b"painted-updated-page");

    while shot_count < 3 {
        let msg = tokio::time::timeout(Duration::from_secs(3), server_ws.next())
            .await
            .expect("cdp cmd timeout")
            .expect("stream")
            .expect("ws msg");
        let WsMsg::Text(txt) = msg else { continue };
        let v: Value = serde_json::from_str(&txt).expect("json");
        let id = assert_valid_cdp_int32_id(&v);
        match v["method"].as_str() {
            Some("Page.stopScreencast") => {
                saw_stop = true;
                let _ = server_ws
                    .send(WsMsg::Text(
                        json!({ "id": id, "result": {} }).to_string().into(),
                    ))
                    .await;
            }
            Some("Page.startScreencast") => {
                saw_start = true;
                let _ = server_ws
                    .send(WsMsg::Text(
                        json!({ "id": id, "result": {} }).to_string().into(),
                    ))
                    .await;
            }
            Some("Page.captureScreenshot") => {
                shot_count += 1;
                let data = if shot_count <= 2 { &shot_a } else { &shot_b };
                let reply = json!({ "id": id, "result": { "data": data } }).to_string();
                let _ = server_ws.send(WsMsg::Text(reply.into())).await;
            }
            _ => {}
        }
    }
    assert!(
        saw_stop && saw_start,
        "loadEventFired must re-arm screencast"
    );

    let first = tokio::time::timeout(Duration::from_secs(2), frame_rx.recv())
        .await
        .expect("first timeout")
        .expect("first");
    assert_eq!(first.payload, b"painted-new-page");

    let second = tokio::time::timeout(Duration::from_secs(2), frame_rx.recv())
        .await
        .expect("second timeout")
        .expect("second");
    assert_eq!(second.payload, b"painted-updated-page");

    drop(server_ws);
    let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
}

#[tokio::test]
async fn stale_inflight_screenshot_never_overwrites_newer_screencast_frame() {
    let (mut server_ws, mut frame_rx, state, _cmd_tx, handle) =
        spawn_mock_cdp_loop(Duration::from_millis(250), Duration::from_secs(60)).await;

    // Trigger loadEventFired so the loop starts an internal Page.captureScreenshot.
    let load_ev = json!({ "method": "Page.loadEventFired", "params": {} }).to_string();
    server_ws
        .send(WsMsg::Text(load_ev.into()))
        .await
        .expect("send load");

    let mut shot_id = None;
    while shot_id.is_none() {
        let msg = tokio::time::timeout(Duration::from_secs(2), server_ws.next())
            .await
            .expect("cmd timeout")
            .expect("stream")
            .expect("ws msg");
        let WsMsg::Text(txt) = msg else { continue };
        let v: Value = serde_json::from_str(&txt).expect("json");
        let id = assert_valid_cdp_int32_id(&v);
        if v["method"].as_str() == Some("Page.captureScreenshot") {
            shot_id = Some(id);
        } else {
            let _ = server_ws
                .send(WsMsg::Text(
                    json!({ "id": id, "result": {} }).to_string().into(),
                ))
                .await;
        }
    }
    let shot_id = shot_id.expect("shot id");

    // While screenshot is still in flight, send 2 newer screencast frames (second enters pending_frame).
    for (sid, payload) in [(10, b"newer-1".as_slice()), (11, b"newer-final".as_slice())] {
        let ev = json!({
            "method": "Page.screencastFrame",
            "params": { "sessionId": sid, "data": BASE64.encode(payload) },
        })
        .to_string();
        server_ws.send(WsMsg::Text(ev.into())).await.expect("send");
    }
    // Wait for both acks so we know the loop processed both screencast frames before the stale reply arrives.
    for _ in 0..2 {
        let msg = tokio::time::timeout(Duration::from_secs(2), server_ws.next())
            .await
            .expect("ack timeout")
            .expect("stream")
            .expect("ws msg");
        let WsMsg::Text(txt) = msg else {
            panic!("expected ack")
        };
        let v: Value = serde_json::from_str(&txt).expect("json");
        assert_valid_cdp_int32_id(&v);
        assert_eq!(v["method"], json!("Page.screencastFrameAck"));
    }

    // Now deliver the stale screenshot reply — it must NOT overwrite newer-1 or cancel newer-final!
    let stale_reply = json!({
        "id": shot_id,
        "result": { "data": BASE64.encode(b"stale-blank-shot") },
    })
    .to_string();
    server_ws
        .send(WsMsg::Text(stale_reply.into()))
        .await
        .expect("send stale");

    let f1 = tokio::time::timeout(Duration::from_secs(2), frame_rx.recv())
        .await
        .expect("f1 timeout")
        .expect("f1");
    assert_eq!(f1.payload, b"newer-1");

    let f2 = tokio::time::timeout(Duration::from_secs(2), frame_rx.recv())
        .await
        .expect("f2 timeout")
        .expect("f2");
    assert_eq!(f2.payload, b"newer-final");
    assert_eq!(
        state
            .lock()
            .expect("lock")
            .latest_frame
            .as_ref()
            .map(|f| f.payload.as_slice()),
        Some(b"newer-final".as_slice())
    );

    drop(server_ws);
    let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
}
