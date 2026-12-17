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

const MOCK_HISTORY_AND_GUARD_PY: &str = r#"
import json, sys

cli_history = [
    ("user_message_chunk", "CLI turn 1"),
    ("agent_message_chunk", "CLI reply 1"),
    ("user_message_chunk", "CLI turn 2"),
    ("agent_message_chunk", "CLI reply 2"),
]
load_count = 0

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
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"s-native"}}), flush=True)
    elif m == "session/load":
        load_count += 1
        sid = msg["params"]["sessionId"]
        if sid == "s-cli":
            for kind, text in cli_history:
                print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"loadCount":load_count}}), flush=True)
    elif m == "session/prompt":
        sid = msg["params"]["sessionId"]
        text = msg["params"]["prompt"][0]["text"]
        if sid == "s-cli":
            reply = f"Reply to {text}"
            cli_history.append(("user_message_chunk", text))
            cli_history.append(("agent_message_chunk", reply))
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":reply}}}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
        elif text == "elicit-cancel":
            print(json.dumps({"jsonrpc":"2.0","id":"el-guard","method":"elicitation/create","params":{"sessionId":sid,"mode":"form","message":"Should clear on cancel"}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"cancelled"}}), flush=True)
        else:
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Native reply"}}}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;

async fn get_snapshot(app: &axum::Router, sid: &str) -> Value {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/sessions/{sid}/snapshot"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("snapshot resp");
    assert_eq!(resp.status(), StatusCode::OK);
    serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json")
}

async fn wait_for_frame(
    rx: &mut tokio::sync::broadcast::Receiver<redstart_server::agent::OutboundFrame>,
    needle: &str,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            && frame.line.contains(needle)
        {
            break;
        }
    }
}

async fn spawn_history_test_app() -> (axum::Router, AgentHandle, ServerDb) {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            MOCK_HISTORY_AND_GUARD_PY.to_owned(),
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
    let app = build_router_with_db(state, db.clone());
    (app, agent, db)
}

#[tokio::test]
async fn open_preserves_pre_redstart_history_across_reopen() {
    let (app, agent, _db) = spawn_history_test_app().await;

    // 1. Open pre-existing CLI session (2 prior turns, 0 rows in SQLite).
    let snap1 = post_open(&app, "s-cli").await;
    assert_eq!(snap1["short_circuited"], false);
    assert_eq!(snap1["items"].as_array().expect("items").len(), 4);

    // 2. Send a Redstart follow-up turn (persisted to SQLite) and reopen.
    let mut rx = agent.subscribe();
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"p-cli-3","method":"session/prompt","params":{"sessionId":"s-cli","prompt":[{"type":"text","text":"Follow-up 3"}]}}"#
                .to_owned(),
        )
        .await
        .expect("prompt cli 3");
    wait_for_frame(&mut rx, "\"p-cli-3\"").await;

    let snap2 = post_open(&app, "s-cli").await;
    assert_eq!(
        snap2["short_circuited"], false,
        "non-native loaded session must not skip session/load and drop pre-Redstart history"
    );
    let items2 = snap2["items"].as_array().expect("items2");
    assert_eq!(items2.len(), 6, "all 3 turns (6 items) must be preserved");
    assert_eq!(items2[0]["body"], "CLI turn 1");
    assert_eq!(items2[4]["body"], "Follow-up 3");

    agent.shutdown();
}

#[tokio::test]
async fn guarded_prompt_clears_pending_elicitation_and_native_open_short_circuits() {
    let (app, agent, db) = spawn_history_test_app().await;
    let mut rx = agent.subscribe();

    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"init-1","method":"initialize","params":{"protocolVersion":1}}"#
                .to_owned(),
        )
        .await
        .expect("init");
    wait_for_frame(&mut rx, "\"init-1\"").await;

    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"new-1","method":"session/new","params":{"cwd":"/tmp"}}"#
                .to_owned(),
        )
        .await
        .expect("new");
    wait_for_frame(&mut rx, "\"new-1\"").await;

    db.upsert_plan_event(
        "s-native",
        r#"[{"content":"Step 1","status":"in_progress"}]"#,
    )
    .await
    .expect("plan");

    // Hold turn_guard (matching WS client prompts in server.rs) across a prompt that emits an
    // elicitation and cancels; pending_elicitations MUST clear afterward.
    let guard = agent.begin_transition("s-native", false);
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"p-el-c","method":"session/prompt","params":{"sessionId":"s-native","prompt":[{"type":"text","text":"elicit-cancel"}]}}"#
                .to_owned(),
        )
        .await
        .expect("elicit-cancel");
    wait_for_frame(&mut rx, "\"p-el-c\"").await;
    drop(guard);

    let snap_native = get_snapshot(&app, "s-native").await;
    assert!(
        snap_native
            .get("pending_elicitations")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "guarded prompt completion must not leak pending_elicitations into snapshot"
    );

    // Native session now has a visible persisted user turn -> open short-circuits cleanly.
    let open_native = post_open(&app, "s-native").await;
    assert_eq!(open_native["short_circuited"], true);
    assert_eq!(open_native["loaded_from_agent"], true);
    assert!(
        !open_native["items"]
            .as_array()
            .expect("native items")
            .is_empty(),
        "short-circuited native session must return persisted timeline items"
    );

    // Snapshot with active_turn preserves live in_progress tool status.
    db.upsert_tool_event(
        "s-active-tool",
        "tc-live",
        Some("Run tests"),
        Some("execute"),
        Some("in_progress"),
        None,
        None,
    )
    .await
    .expect("tool");
    let active_guard = agent.begin_transition("s-active-tool", false);
    let snap_active = get_snapshot(&app, "s-active-tool").await;
    assert!(snap_active["active_turn"].is_object());
    assert_eq!(snap_active["items"][0]["status"], "in_progress");
    drop(active_guard);

    agent.shutdown();
}

#[tokio::test]
async fn indexer_broadcasts_active_turns_changed_on_partial_bg_tool_completion_after_turn_end() {
    use redstart_server::indexer::{IndexEvent, spawn_indexer};
    use tokio::sync::{OnceCell, broadcast};

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db)));
    let (phone_tx, mut phone_rx) = broadcast::channel(32);
    let indexer = spawn_indexer(db_cell, phone_tx);

    // 1. Background workflow starts.
    indexer.send(IndexEvent::Outbound {
        line: serde_json::json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-bg",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-wf-1",
                    "name": "run_workflow",
                    "title": "Run run_workflow",
                    "status": "in_progress"
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    // 2. Foreground turn finishes while background workflow continues.
    indexer.send(IndexEvent::TurnFinished {
        session_id: "s-bg".to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: false,
    });
    // 3. Detached workflow finishes with a partial tool_call_update omitting name/title.
    indexer.send(IndexEvent::Outbound {
        line: serde_json::json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-bg",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-wf-1",
                    "status": "completed"
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.flush().await;

    let mut actions = Vec::new();
    while let Ok(frame) = phone_rx.try_recv() {
        let v: Value = serde_json::from_str(&frame).expect("valid json frame");
        if let Some(a) = v.pointer("/params/action").and_then(Value::as_str) {
            actions.push(a.to_owned());
        }
    }
    assert_eq!(
        actions,
        vec![
            "active_turns_changed",
            "turn_finished",
            "attention_changed",
            "active_turns_changed"
        ],
        "partial terminal tool_call_update for detached background tool must broadcast active_turns_changed"
    );
}

#[tokio::test]
async fn open_and_ws_load_short_circuit_after_idle_timeout_while_prompt_unreplied() {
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
            r#"{"jsonrpc":"2.0","id":"init-unrep","method":"initialize","params":{"protocolVersion":1}}"#
                .to_owned(),
        )
        .await
        .expect("init");
    wait_for_frame(&mut rx, "\"init-unrep\"").await;
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp"}}"#.to_owned(),
        )
        .await
        .expect("new");
    wait_for_frame(&mut rx, "\"s-live\"").await;

    // `ask-elicit` emits a notification and leaves `session/prompt` unreplied.
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"p-unrep","method":"session/prompt","params":{"sessionId":"s-live","prompt":[{"type":"text","text":"ask-elicit"}]}}"#
                .to_owned(),
        )
        .await
        .expect("prompt");
    wait_for_frame(&mut rx, "\"elicitation/create\"").await;

    // Simulate host idle timeout dropping the active turn without an agent reply.
    agent.unregister_pending_prompt("s-live", &serde_json::json!("p-unrep"));
    assert!(!agent.has_active_turn("s-live"));

    assert!(
        agent
            .try_handle_active_session_load(
                r#"{"jsonrpc":"2.0","id":77,"method":"session/load","params":{"sessionId":"s-live","cwd":"/tmp"}}"#,
            )
            .is_some(),
        "WS session/load must still short-circuit while session/prompt is unreplied"
    );
    let snap = post_open(&app, "s-live").await;
    assert_eq!(snap["short_circuited"], true);

    // Explicit session/cancel clears the unreplied-prompt guard.
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-live"}}"#
                .to_owned(),
        )
        .await
        .expect("cancel");
    assert!(
        agent
            .try_handle_active_session_load(
                r#"{"jsonrpc":"2.0","id":78,"method":"session/load","params":{"sessionId":"s-live","cwd":"/tmp"}}"#,
            )
            .is_none(),
        "WS session/load must resume after explicit session/cancel"
    );

    agent.shutdown();
}
