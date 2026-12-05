use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::Value;
use tower::ServiceExt;

const MOCK_BG_AND_ELICIT_PY: &str = r#"
import json, sys

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True}}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"s-live"}}), flush=True)
    elif m == "session/load":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"unexpectedLoad":True}}), flush=True)
    elif m == "session/prompt":
        sid = msg["params"]["sessionId"]
        text = msg["params"]["prompt"][0]["text"]
        if text == "start-bg":
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"tool_call","toolCallId":"wf-1","name":"run_workflow","title":"Run run_workflow","status":"in_progress"}}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
        elif text == "ask-elicit":
            # Emit elicitation/create and stay blocked awaiting the client's response!
            print(json.dumps({"jsonrpc":"2.0","id":"el-42","method":"elicitation/create","params":{"sessionId":sid,"mode":"form","message":"Pick A or B","requestedSchema":{"type":"object","properties":{"q1":{"type":"string","oneOf":[{"const":"1","title":"A"}]}}}}}), flush=True)
"#;

async fn post_open(app: &axum::Router, sid: &str) -> Value {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/sessions/{sid}/open"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"cwd":"/tmp"}"#))
                .expect("req"),
        )
        .await
        .expect("open resp");
    assert_eq!(resp.status(), StatusCode::OK);
    serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json")
}

#[tokio::test]
async fn open_short_circuits_bg_workflow_and_hydrates_pending_elicitation() {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            MOCK_BG_AND_ELICIT_PY.to_owned(),
        ],
        None,
    );
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let state = AppState {
        registry,
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let app = build_router_with_db(state, db);

    let mut rx = agent.subscribe();
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#
                .to_owned(),
        )
        .await
        .expect("init");
    let _ = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp"}}"#.to_owned(),
        )
        .await
        .expect("new");
    let _ = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;

    // 1. Start a prompt that spawns background `run_workflow` and returns `end_turn` while `wf-1`
    //    is still `in_progress`.
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"s-live","prompt":[{"type":"text","text":"start-bg"}]}}"#
                .to_owned(),
        )
        .await
        .expect("prompt start-bg");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            && frame.line.contains("\"end_turn\"")
        {
            break;
        }
    }

    assert!(
        agent
            .try_handle_active_session_load(
                r#"{"jsonrpc":"2.0","id":44,"method":"session/load","params":{"sessionId":"s-live","cwd":"/tmp"}}"#,
            )
            .is_some(),
        "WS session/load must short-circuit while background run_workflow is in_progress"
    );

    let snap = post_open(&app, "s-live").await;
    assert_eq!(snap["short_circuited"], true);

    // 2. Now emit an active elicitation and confirm `/api/sessions/s-live/open` hydrates it!
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"session/prompt","params":{"sessionId":"s-live","prompt":[{"type":"text","text":"ask-elicit"}]}}"#
                .to_owned(),
        )
        .await
        .expect("prompt ask-elicit");
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline2 {
        if let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            && frame.line.contains("\"elicitation/create\"")
        {
            break;
        }
    }

    let snap2 = post_open(&app, "s-live").await;
    assert_eq!(snap2["short_circuited"], true);
    let pending = snap2["pending_elicitations"]
        .as_array()
        .expect("pending_elicitations array");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["id"], "el-42");

    agent.shutdown();
}
