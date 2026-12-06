use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::prompt_queue_drain_guard::{
    pause_queue_draining_for_shutdown, wait_for_inflight_requeues,
};
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::Value;
use tower::ServiceExt;

const MOCK_SLEEP_AGENT_PY: &str = r#"
import json, sys, time

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1}}), flush=True)
    elif m == "session/prompt":
        time.sleep(5)
"#;

#[tokio::test]
async fn send_now_returns_503_and_preserves_queued_prompt_after_shutdown_pause() {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            MOCK_SLEEP_AGENT_PY.to_owned(),
        ],
        None,
    );
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let state = AppState {
        registry: registry.clone(),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let app = build_router_with_db(state, db.clone());

    // Pause draining BEFORE enqueueing so drain_loop never pops the prompt.
    pause_queue_draining_for_shutdown();

    let enqueue_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/queue")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"session_id":"s-shutdown","agent_id":"mock","cwd":"/tmp","text":"Keep me safe"}"#,
                ))
                .expect("enqueue req"),
        )
        .await
        .expect("enqueue resp");
    assert_eq!(enqueue_resp.status(), StatusCode::OK);
    let created: Value = serde_json::from_slice(
        &axum::body::to_bytes(enqueue_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    let qid = created["id"].as_str().expect("queue id").to_owned();

    // POST /api/queue/{id}/send-now MUST fail with 503 and leave the row untouched in SQLite.
    let send_now_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/queue/{qid}/send-now"))
                .body(Body::empty())
                .expect("send-now req"),
        )
        .await
        .expect("send-now resp");
    assert_eq!(send_now_resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Verify the row is still present in SQLite via GET /api/queue?session_id=s-shutdown.
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/queue?session_id=s-shutdown")
                .body(Body::empty())
                .expect("list req"),
        )
        .await
        .expect("list resp");
    assert_eq!(list_resp.status(), StatusCode::OK);
    let listed: Value = serde_json::from_slice(
        &axum::body::to_bytes(list_resp.into_body(), 1024 * 1024)
            .await
            .expect("list bytes"),
    )
    .expect("list json");
    let items = listed.as_array().expect("items array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], qid);

    // Shutdown completes immediately without hanging on in-flight requeues.
    registry.shutdown_all();
    wait_for_inflight_requeues(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn bounded_graceful_shutdown_aborts_after_timeout_when_slow_http_request_is_inflight() {
    use axum::Router;
    use axum::routing::get;
    use redstart_server::prompt_queue_drain_guard::serve_with_bounded_graceful_shutdown;
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;

    let (entered_tx, entered_rx) = oneshot::channel::<()>();
    let entered_tx = Arc::new(tokio::sync::Mutex::new(Some(entered_tx)));
    let app = Router::new().route(
        "/slow",
        get({
            let entered_tx = Arc::clone(&entered_tx);
            move || {
                let entered_tx = Arc::clone(&entered_tx);
                async move {
                    if let Some(tx) = entered_tx.lock().await.take() {
                        let _ = tx.send(());
                    }
                    // Simulate a long-lived `POST /mcp` delegate_prompt or stalled stream.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    "never"
                }
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let server_handle = tokio::spawn(async move {
        serve_with_bounded_graceful_shutdown(
            listener,
            app,
            async move {
                let _ = shutdown_rx.await;
            },
            Duration::from_millis(150),
        )
        .await
    });

    // Open a raw HTTP/1.1 connection that enters `/slow` and stays open.
    let mut client = TcpStream::connect(addr).await.expect("connect");
    client
        .write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .expect("write request");
    tokio::time::timeout(Duration::from_secs(2), entered_rx)
        .await
        .expect("handler entered within 2s")
        .expect("entered channel");

    // Signal shutdown while `/slow` is still in flight; bounded drain must finish promptly.
    let started = tokio::time::Instant::now();
    let _ = shutdown_tx.send(());
    let serve_result = tokio::time::timeout(Duration::from_secs(2), server_handle)
        .await
        .expect("bounded graceful shutdown must not wedge on slow HTTP connection")
        .expect("server join");
    assert!(
        serve_result.is_ok(),
        "expected Ok(()) on bounded teardown: {serve_result:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown took unexpectedly long: {:?}",
        started.elapsed()
    );

    // The listening socket must be released so a respawned server can rebind the same port.
    let rebound = TcpListener::bind(addr).await;
    assert!(
        rebound.is_ok(),
        "expected listen port to be released after bounded shutdown: {rebound:?}"
    );
    drop(client);
}

#[tokio::test]
async fn bounded_graceful_shutdown_returns_immediately_when_idle() {
    use axum::Router;
    use redstart_server::prompt_queue_drain_guard::serve_with_bounded_graceful_shutdown;
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_handle = tokio::spawn(async move {
        serve_with_bounded_graceful_shutdown(
            listener,
            Router::new(),
            async move {
                let _ = shutdown_rx.await;
            },
            Duration::from_secs(5),
        )
        .await
    });

    let started = tokio::time::Instant::now();
    let _ = shutdown_tx.send(());
    let res = tokio::time::timeout(Duration::from_secs(1), server_handle)
        .await
        .expect("idle shutdown should complete well before drain timeout")
        .expect("join");
    assert!(res.is_ok());
    assert!(started.elapsed() < Duration::from_secs(1));
}
