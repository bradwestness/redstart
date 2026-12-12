use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use crate::{
    ActiveConnection, ConnectionState, EVENT_CHANNEL_CAPACITY, EventEnvelope, PendingMap,
    PendingRpcKind, PendingState, RedstartClient, RedstartError, RedstartEvent,
    RedstartEventListener, drain_pending,
};

struct RecordingListener {
    events: Arc<StdMutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for RecordingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock events").push(event);
    }
}

struct PanicOnceListener {
    panicked: AtomicBool,
    events: Arc<StdMutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for PanicOnceListener {
    fn on_event(&self, event: RedstartEvent) {
        assert!(
            self.panicked.swap(true, Ordering::SeqCst),
            "simulated Kotlin exception in RedstartEventListener::on_event"
        );
        self.events.lock().expect("lock events").push(event);
    }
}

fn client_with_timeouts(
    url: String,
    listener: Box<dyn RedstartEventListener>,
    ws_ping_interval: Duration,
    ws_write_timeout: Duration,
    ping_rpc_timeout: Duration,
) -> Arc<RedstartClient> {
    let mut client = Arc::try_unwrap(RedstartClient::new(url, None, listener))
        .ok()
        .expect("unique arc");
    client.ws_ping_interval = ws_ping_interval;
    client.ws_write_timeout = ws_write_timeout;
    client.ping_rpc_timeout = ping_rpc_timeout;
    Arc::new(client)
}

#[tokio::test]
async fn pending_state_closed_prevents_call_rpc_hang_after_drain() {
    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        "ws://127.0.0.1:1/acp".to_owned(),
        None,
        Box::new(RecordingListener { events }),
    );
    let (outbound_tx, _outbound_rx) = mpsc::channel::<String>(128);
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let dummy_task = tokio::spawn(async {});

    // Simulate `_drain_guard::drop()` running BEFORE `outbound_rx` is dropped.
    drain_pending(&pending);

    {
        let mut guard = client.conn.lock().await;
        *guard = Some(ActiveConnection {
            epoch: 1,
            outbound_tx,
            pending: Arc::clone(&pending),
            task: dummy_task,
        });
    }

    // Previously, `call_rpc` inserted into `pending` and succeeded on `outbound_tx.send`,
    // hanging forever on `resp_rx.await`. Now it must immediately return `NotConnected`.
    let res = tokio::time::timeout(
        Duration::from_millis(200),
        client.call_unbounded_rpc(
            42,
            r#"{"jsonrpc":"2.0","id":42,"method":"$/ping"}"#.to_owned(),
            PendingRpcKind::None,
        ),
    )
    .await
    .expect("call_rpc must not hang after drain_pending");
    assert!(matches!(res, Err(RedstartError::NotConnected)));
}

#[tokio::test]
async fn stale_disconnect_does_not_abort_newer_epoch_connection() {
    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        "ws://127.0.0.1:1/acp".to_owned(),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );

    // Hold `conn` lock so a spawned `disconnect()` bumps epoch to 1 and parks on `conn.lock()`.
    let mut conn_guard = client.conn.lock().await;
    let client_for_disc = Arc::clone(&client);
    let disc_task = tokio::spawn(async move {
        client_for_disc.disconnect().await;
    });

    // Wait until `disconnect()` has bumped `epoch` to 1.
    for _ in 0..50 {
        if client.epoch.load(Ordering::SeqCst) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(client.epoch.load(Ordering::SeqCst), 1);

    // Simulate a newer `connect()` advancing epoch to 2 and installing ActiveConnection { epoch: 2 }.
    client.epoch.store(2, Ordering::SeqCst);
    let (outbound_tx, _outbound_rx) = mpsc::channel::<String>(8);
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let (alive_tx, mut alive_rx) = oneshot::channel::<()>();
    let live_task = tokio::spawn(async move {
        let _guard = alive_tx;
        std::future::pending::<()>().await;
    });
    *conn_guard = Some(ActiveConnection {
        epoch: 2,
        outbound_tx,
        pending: Arc::clone(&pending),
        task: live_task,
    });
    drop(conn_guard);

    // Let the stale `disconnect()` (my_epoch = 1) run to completion.
    disc_task.await.expect("disconnect task");

    // Epoch 2's connection and task must remain intact and not aborted/drained!
    {
        let guard = client.conn.lock().await;
        assert_eq!(guard.as_ref().map(|c| c.epoch), Some(2));
    }
    assert!(
        matches!(
            alive_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ),
        "newer epoch task must not be aborted by stale disconnect"
    );

    // Clean up background task.
    if let Some(active) = client.conn.lock().await.take() {
        active.task.abort();
    }
}

#[tokio::test]
async fn dispatcher_survives_listener_panic_and_continues_delivering_events() {
    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        "ws://127.0.0.1:1/acp".to_owned(),
        None,
        Box::new(PanicOnceListener {
            panicked: AtomicBool::new(false),
            events: Arc::clone(&events),
        }),
    );
    client.ensure_dispatcher();

    client
        .emit(
            None,
            RedstartEvent::TextDelta {
                session_id: "s-1".to_owned(),
                text: "triggers-panic".to_owned(),
            },
        )
        .await;
    client
        .emit(
            None,
            RedstartEvent::TextDelta {
                session_id: "s-1".to_owned(),
                text: "delivered-after-panic".to_owned(),
            },
        )
        .await;

    tokio::time::timeout(Duration::from_secs(1), client.flush_events())
        .await
        .expect("dispatcher must survive panic and answer flush barrier");

    let recorded = events.lock().expect("lock events");
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::TextDelta { text, .. } if text == "delivered-after-panic"
    )));
}

#[test]
fn event_channel_is_bounded_for_backpressure() {
    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        "ws://127.0.0.1:1/acp".to_owned(),
        None,
        Box::new(RecordingListener { events }),
    );
    // Do not start dispatcher; fill the bounded channel to exact capacity.
    for _ in 0..EVENT_CHANNEL_CAPACITY {
        client
            .event_tx
            .try_send(EventEnvelope::Event(
                None,
                Box::new(RedstartEvent::TextDelta {
                    session_id: "s-1".to_owned(),
                    text: "x".to_owned(),
                }),
            ))
            .expect("within bounded capacity");
    }
    let overflow = client.event_tx.try_send(EventEnvelope::Event(
        None,
        Box::new(RedstartEvent::TextDelta {
            session_id: "s-1".to_owned(),
            text: "overflow".to_owned(),
        }),
    ));
    assert!(
        matches!(overflow, Err(mpsc::error::TrySendError::Full(_))),
        "event_tx must enforce bounded backpressure"
    );
}

#[tokio::test]
async fn keepalive_disconnects_unresponsive_peer_and_unblocks_pending_rpc() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    // Mock WS server that accepts the connection and then never reads or sends Pong/responses,
    // simulating a blackholed half-open TCP socket.
    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let _ws = accept_async(stream).await.expect("ws handshake");
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = client_with_timeouts(
        format!("ws://{addr}/acp"),
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
        Duration::from_millis(50),
        Duration::from_millis(200),
        Duration::from_secs(5),
    );
    client.connect().await.expect("connect");

    // Start an RPC that will never get a reply; keepalive failure must unblock it promptly.
    let rpc_res = tokio::time::timeout(Duration::from_secs(2), client.list_sessions())
        .await
        .expect("keepalive must unblock pending RPC");
    assert!(matches!(rpc_res, Err(RedstartError::NotConnected)));

    client.flush_events().await;
    let recorded = events.lock().expect("lock events").clone();
    assert!(
        recorded.iter().any(|e| matches!(
            e,
            RedstartEvent::ConnectionChanged {
                state: ConnectionState::Error { message }
            } if message.contains("keepalive")
        )),
        "expected keepalive error event, got {recorded:?}"
    );
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::ConnectionChanged {
            state: ConnectionState::Disconnected
        }
    )));
    server_task.abort();
}

#[tokio::test]
async fn send_ping_times_out_when_server_never_replies() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(stream).await.expect("ws handshake");
        // Drain incoming frames so WS stays healthy, but never reply to `$/ping`.
        while ws.next().await.is_some() {}
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = client_with_timeouts(
        format!("ws://{addr}/acp"),
        Box::new(RecordingListener { events }),
        Duration::from_secs(30),
        Duration::from_secs(5),
        Duration::from_millis(80),
    );
    client.connect().await.expect("connect");

    let res = tokio::time::timeout(Duration::from_secs(1), client.send_ping())
        .await
        .expect("send_ping must enforce its own timeout");
    assert!(matches!(
        res,
        Err(RedstartError::RequestFailed { reason }) if reason.contains("timed out")
    ));

    client.disconnect().await;
    server_task.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn string_and_negative_permission_ids_roundtrip_verbatim_over_websocket() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let (received_tx, mut received_rx) = mpsc::channel::<Value>(4);
    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(stream).await.expect("ws handshake");

        // Send permission request with string JSON-RPC ID.
        ws.send(Message::Text(
            r#"{"jsonrpc":"2.0","id":"perm-str-1","method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"title":"Run cargo check"},"options":[{"optionId":"allow_once","name":"Allow"}]}}"#
                .into(),
        ))
        .await
        .expect("send str perm");

        if let Some(Ok(Message::Text(reply))) = ws.next().await {
            let v: Value = serde_json::from_str(reply.as_str()).expect("valid json");
            let _ = received_tx.send(v).await;
        }

        // Send permission request with negative integer JSON-RPC ID.
        ws.send(Message::Text(
            r#"{"jsonrpc":"2.0","id":-7,"method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"title":"Ask question"},"options":[{"optionId":"proceed_once","name":"Submit"}]}}"#
                .into(),
        ))
        .await
        .expect("send neg perm");

        if let Some(Ok(Message::Text(reply))) = ws.next().await {
            let v: Value = serde_json::from_str(reply.as_str()).expect("valid json");
            let _ = received_tx.send(v).await;
        }
    });

    let events = Arc::new(StdMutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");

    // Wait for first permission request (string ID) and respond.
    let mut first_id = None;
    for _ in 0..40 {
        first_id = events.lock().expect("lock").iter().find_map(|e| match e {
            RedstartEvent::PermissionRequest {
                request_id, title, ..
            } if title == "Run cargo check" => Some(*request_id),
            _ => None,
        });
        if first_id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let first_id = first_id.expect("string-id PermissionRequest received");
    client
        .respond_permission(first_id, Some("allow_once".to_owned()))
        .await
        .expect("respond string permission");

    let first_reply = tokio::time::timeout(Duration::from_secs(1), received_rx.recv())
        .await
        .expect("recv first reply")
        .expect("first reply value");
    assert_eq!(first_reply["id"], "perm-str-1");
    assert_eq!(first_reply["result"]["outcome"]["optionId"], "allow_once");

    // Wait for second permission request (negative int ID) and respond with answers.
    let mut second_id = None;
    for _ in 0..40 {
        second_id = events.lock().expect("lock").iter().find_map(|e| match e {
            RedstartEvent::PermissionRequest {
                request_id, title, ..
            } if title == "Ask question" => Some(*request_id),
            _ => None,
        });
        if second_id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let second_id = second_id.expect("negative-id PermissionRequest received");
    let mut answers = HashMap::new();
    answers.insert("0".to_owned(), "Yes".to_owned());
    client
        .respond_permission_with_answers(second_id, Some("proceed_once".to_owned()), answers)
        .await
        .expect("respond negative permission");

    let second_reply = tokio::time::timeout(Duration::from_secs(1), received_rx.recv())
        .await
        .expect("recv second reply")
        .expect("second reply value");
    assert_eq!(second_reply["id"], -7);
    assert_eq!(second_reply["result"]["answers"]["0"], "Yes");

    // Responding already removed synthetic handles from PermissionIdState; a second reply fails cleanly.
    let duplicate_err = client
        .respond_permission(first_id, Some("allow_once".to_owned()))
        .await
        .expect_err("answered synthetic handle must be removed immediately");
    assert!(matches!(
        duplicate_err,
        RedstartError::RequestFailed { reason } if reason.contains("expired or unknown")
    ));

    client.disconnect().await;
    server_task.await.expect("server task");

    // Stale synthetic handles from the disconnected epoch must remain rejected.
    let stale_err = client
        .respond_permission(second_id, Some("proceed_once".to_owned()))
        .await
        .expect_err("stale synthetic handle must fail after disconnect");
    assert!(matches!(
        stale_err,
        RedstartError::RequestFailed { reason } if reason.contains("expired or unknown")
    ));
}

#[tokio::test]
async fn connect_rejects_cleartext_query_token_and_url_userinfo_even_without_header_token() {
    for url in [
        "ws://10.0.0.5:9123/acp?token=supersecret",
        "ws://10.0.0.5:9123/acp?foo=1&%74oken=supersecret",
        "WS://example.com:9123/acp?TOKEN=supersecret",
    ] {
        for tok in [None, Some(String::new())] {
            let events = Arc::new(StdMutex::new(Vec::new()));
            let client =
                RedstartClient::new(url.to_owned(), tok, Box::new(RecordingListener { events }));
            let err = client
                .connect()
                .await
                .expect_err("must reject embedded ?token= over non-loopback ws://");
            assert!(
                matches!(err, RedstartError::InvalidUrl { ref reason } if reason.contains("unencrypted ws://")),
                "unexpected error for {url}: {err:?}"
            );
        }
    }

    for url in [
        "ws://user:pass@10.0.0.5:9123/acp",
        "ws://127.0.0.1@10.0.0.5:9123/acp",
        "wss://user:pass@host.ts.net/acp",
    ] {
        let events = Arc::new(StdMutex::new(Vec::new()));
        let client =
            RedstartClient::new(url.to_owned(), None, Box::new(RecordingListener { events }));
        let err = client
            .connect()
            .await
            .expect_err("must reject URL userinfo (@)");
        assert!(
            matches!(err, RedstartError::InvalidUrl { ref reason } if reason.contains("userinfo")),
            "unexpected error for {url}: {err:?}"
        );
    }
}
