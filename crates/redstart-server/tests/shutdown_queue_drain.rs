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
