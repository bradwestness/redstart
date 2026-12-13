//! Integration tests for Track 1C: monotonic host-wide `catalog_rev` stamped on HTTP catalog,
//! fleet, open, and snapshot responses plus `redstart/phone_action` `session_catalog_changed`
//! broadcasts from `AgentSessionActor`, `POST /api/meta`, `POST /api/fleet/sessions/meta`, and
//! `POST /api/sessions/create`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p =
            std::env::temp_dir().join(format!("redstart-catrev-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const MOCK_ACP_SCRIPT: &str = r#"
import sys, json

base_cwd = sys.argv[1] if len(sys.argv) > 1 else "/tmp"
new_counter = 0

def send(obj):
    print(json.dumps(obj), flush=True)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-catrev", "version": "1.0"},
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"list": {}, "close": {}},
                },
            },
        })
    elif method == "session/list":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessions": [
                    {
                        "sessionId": "s-existing-1",
                        "title": "Existing Session",
                        "cwd": base_cwd,
                        "updatedAt": 1700000000,
                    }
                ],
            },
        })
    elif method == "session/new":
        new_counter += 1
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": f"s-created-{new_counter}", "configOptions": []},
        })
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"configOptions": []}})
    elif method == "session/prompt":
        sid = msg.get("params", {}).get("sessionId", "")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "done"},
                },
            },
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
"#;

async fn get_json(router: &axum::Router, uri: &str) -> Value {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("build GET"),
        )
        .await
        .expect("GET response");
    assert_eq!(resp.status(), StatusCode::OK, "GET {uri} failed");
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    serde_json::from_slice(&body).expect("valid json")
}

async fn post_json(router: &axum::Router, uri: &str, payload: &Value) -> Value {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .expect("build POST"),
        )
        .await
        .expect("POST response");
    assert_eq!(resp.status(), StatusCode::OK, "POST {uri} failed");
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    serde_json::from_slice(&body).expect("valid json")
}

async fn recv_catalog_changed(
    rx: &mut broadcast::Receiver<String>,
    expected_reason: &str,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !rem.is_zero(),
            "timed out waiting for session_catalog_changed reason={expected_reason}"
        );
        let raw = tokio::time::timeout(rem, rx.recv())
            .await
            .expect("recv timeout")
            .expect("broadcast open");
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if val.get("method").and_then(Value::as_str) != Some("redstart/phone_action") {
            continue;
        }
        let Some(params) = val.get("params") else {
            continue;
        };
        if params.get("action").and_then(Value::as_str) == Some("session_catalog_changed")
            && params.get("reason").and_then(Value::as_str) == Some(expected_reason)
        {
            return params.clone();
        }
    }
}

async fn recv_ws_catalog_changed<S>(ws: &mut S, expected_reason: &str) -> Value
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !rem.is_zero(),
            "timed out waiting for WS session_catalog_changed reason={expected_reason}"
        );
        let msg = tokio::time::timeout(rem, ws.next())
            .await
            .expect("ws recv timeout")
            .expect("ws stream open")
            .expect("ws frame ok");
        let WsMessage::Text(raw) = msg else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if val.get("method").and_then(Value::as_str) != Some("redstart/phone_action") {
            continue;
        }
        let Some(params) = val.get("params") else {
            continue;
        };
        if params.get("action").and_then(Value::as_str) == Some("session_catalog_changed")
            && params.get("reason").and_then(Value::as_str) == Some(expected_reason)
        {
            return params.clone();
        }
    }
}

#[tokio::test]
async fn catalog_rev_is_monotonic_across_http_endpoints_and_meta_create_pushes() {
    let dir = TestDir::new("http-meta-create");
    let script_path = dir.path().join("mock_acp.py");
    std::fs::write(&script_path, MOCK_ACP_SCRIPT).expect("write mock");

    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec![
            script_path.to_string_lossy().into_owned(),
            dir.path().to_string_lossy().into_owned(),
        ],
        cwd: Some(dir.path().to_path_buf()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let state = AppState {
        registry: registry.clone(),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router = build_router_with_db(state, db);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let srv_router = router.clone();
    let srv_task = tokio::spawn(async move {
        let _ = axum::serve(listener, srv_router).await;
    });
    let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/acp"))
        .await
        .expect("connect WS /acp");
    let (_ws_tx, mut ws_rx) = ws_stream.split();

    // 1. Initial GET endpoints stamp catalog_rev >= 1.
    let cat0 = get_json(&router, "/api/sessions?agent=mock").await;
    let rev0 = cat0["catalog_rev"].as_u64().expect("catalog_rev");
    assert!(rev0 >= 1, "expected catalog_rev >= 1, got {rev0}");

    let all0 = get_json(&router, "/api/sessions/all?limit=20").await;
    assert_eq!(all0["catalog_rev"].as_u64(), Some(rev0));

    let fleet0 = get_json(&router, "/api/fleet/sessions?limit=20").await;
    assert_eq!(fleet0["catalog_rev"].as_u64(), Some(rev0));

    // 2. POST /api/meta bumps catalog_rev and pushes session_catalog_changed(reason=meta_updated).
    let _ = post_json(
        &router,
        "/api/meta",
        &json!({ "session_id": "s-existing-1", "pinned": true, "title": "Pinned Title" }),
    )
    .await;
    let push_meta = recv_ws_catalog_changed(&mut ws_rx, "meta_updated").await;
    let rev_meta = push_meta["rev"].as_u64().expect("meta push rev");
    assert!(rev_meta > rev0, "expected {rev_meta} > {rev0}");
    assert_eq!(push_meta["sessionId"], "s-existing-1");
    assert_eq!(push_meta["session"]["pinned"], true);
    assert_eq!(push_meta["session"]["title"], "Pinned Title");

    let cat1 = get_json(&router, "/api/sessions?agent=mock").await;
    assert!(cat1["catalog_rev"].as_u64().unwrap_or(0) >= rev_meta);

    // 3. POST /api/fleet/sessions/meta (local) bumps catalog_rev and emits meta_updated.
    let _ = post_json(
        &router,
        "/api/fleet/sessions/meta",
        &json!({ "session_id": "s-existing-1", "archived": true }),
    )
    .await;
    let push_fleet_meta = recv_ws_catalog_changed(&mut ws_rx, "meta_updated").await;
    let rev_fleet_meta = push_fleet_meta["rev"].as_u64().expect("fleet meta rev");
    assert!(rev_fleet_meta > rev_meta);
    assert_eq!(push_fleet_meta["session"]["archived"], true);

    // 4. POST /api/sessions/create bumps catalog_rev and emits session_created.
    let created = post_json(
        &router,
        "/api/sessions/create",
        &json!({ "agent_id": "mock", "cwd": dir.path().to_string_lossy(), "title": "Fresh Session" }),
    )
    .await;
    let created_sid = created["session_id"].as_str().expect("session_id");
    let push_created = recv_ws_catalog_changed(&mut ws_rx, "session_created").await;
    let rev_created = push_created["rev"].as_u64().expect("created push rev");
    assert!(rev_created > rev_fleet_meta);
    assert_eq!(push_created["agentId"], "mock");
    assert_eq!(push_created["sessionId"], created_sid);
    assert_eq!(push_created["session"]["live_state"], "live_local");
    assert_eq!(push_created["session"]["title"], "Fresh Session");

    // 5. POST /open and GET /snapshot stamp catalog_rev >= rev_created.
    let opened = post_json(
        &router,
        "/api/sessions/s-existing-1/open",
        &json!({ "agent_id": "mock", "cwd": dir.path().to_string_lossy() }),
    )
    .await;
    let rev_open = opened["catalog_rev"].as_u64().expect("open catalog_rev");
    assert!(rev_open >= rev_created);

    let snap = get_json(&router, "/api/sessions/s-existing-1/snapshot?agent=mock").await;
    let rev_snap = snap["catalog_rev"].as_u64().expect("snapshot catalog_rev");
    assert!(rev_snap >= rev_open);

    srv_task.abort();
    registry.shutdown_all();
}

async fn call_mock_rpc(
    handle: &redstart_server::agent::AgentHandle,
    id: &str,
    method: &str,
    params: Value,
) -> Value {
    handle
        .call_internal_rpc(
            id,
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string(),
            Duration::from_secs(5),
        )
        .await
        .unwrap_or_else(|e| panic!("RPC {method} ({id}) failed: {e}"))
}

#[tokio::test]
async fn agent_session_actor_emits_monotonic_catalog_pushes_for_acp_lifecycle() {
    let dir = TestDir::new("acp-lifecycle");
    let script_path = dir.path().join("mock_acp.py");
    std::fs::write(&script_path, MOCK_ACP_SCRIPT).expect("write mock");

    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec![
            script_path.to_string_lossy().into_owned(),
            dir.path().to_string_lossy().into_owned(),
        ],
        cwd: Some(dir.path().to_path_buf()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(dir.path().to_path_buf()));
    let (phone_tx, mut phone_rx) = broadcast::channel::<String>(256);
    registry.attach_phone_action(&phone_tx);

    let handle = registry.default_agent();
    let init = call_mock_rpc(
        &handle,
        "rs-test-init",
        "initialize",
        json!({"protocolVersion": 1, "clientCapabilities": {}}),
    )
    .await;
    assert!(init.get("result").is_some());

    // 1. User ACP session/new -> emits session_created with rev > 1.
    let new_resp = call_mock_rpc(
        &handle,
        "user-new-1",
        "session/new",
        json!({"cwd": dir.path().to_string_lossy(), "mcpServers": []}),
    )
    .await;
    let sid = new_resp["result"]["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_owned();
    let ev_created = recv_catalog_changed(&mut phone_rx, "session_created").await;
    let rev_created = ev_created["rev"].as_u64().expect("rev_created");
    assert_eq!(ev_created["agentId"], "mock");
    assert_eq!(ev_created["sessionId"], sid);
    assert_eq!(ev_created["session"]["live_state"], "live_local");

    // 2. session/prompt -> emits turn_started then turn_finished with strictly increasing revs.
    let _ = call_mock_rpc(
        &handle,
        "user-prompt-1",
        "session/prompt",
        json!({"sessionId": sid, "prompt": [{"type": "text", "text": "hi"}]}),
    )
    .await;
    let ev_started = recv_catalog_changed(&mut phone_rx, "turn_started").await;
    let rev_started = ev_started["rev"].as_u64().expect("rev_started");
    assert!(rev_started > rev_created);
    assert_eq!(ev_started["sessionId"], sid);
    assert_eq!(ev_started["session"]["live_state"], "active_turn");

    let ev_finished = recv_catalog_changed(&mut phone_rx, "turn_finished").await;
    let rev_finished = ev_finished["rev"].as_u64().expect("rev_finished");
    assert!(rev_finished > rev_started);
    assert_eq!(ev_finished["sessionId"], sid);
    assert_eq!(ev_finished["session"]["live_state"], "live_local");

    // 3. session/close -> emits session_closed with strictly increasing rev.
    let _ = call_mock_rpc(
        &handle,
        "user-close-1",
        "session/close",
        json!({"sessionId": sid}),
    )
    .await;
    let ev_closed = recv_catalog_changed(&mut phone_rx, "session_closed").await;
    let rev_closed = ev_closed["rev"].as_u64().expect("rev_closed");
    assert!(rev_closed > rev_finished);
    assert_eq!(ev_closed["sessionId"], sid);

    // 4. Production dispatch reservation (prompt_queue / scheduler_rpc) followed by session/prompt
    // still broadcasts turn_started once (on reservation) and turn_finished when the guard drops.
    let guard = handle
        .try_begin_dispatch_reservation(&sid)
        .expect("reserve idle session");
    let ev_res_started = recv_catalog_changed(&mut phone_rx, "turn_started").await;
    let rev_res_started = ev_res_started["rev"].as_u64().expect("rev_res_started");
    assert!(rev_res_started > rev_closed);
    assert_eq!(ev_res_started["sessionId"], sid);
    assert_eq!(ev_res_started["session"]["live_state"], "active_turn");

    let _ = call_mock_rpc(
        &handle,
        "sched-prompt-1",
        "session/prompt",
        json!({"sessionId": sid, "prompt": [{"type": "text", "text": "reserved"}]}),
    )
    .await;
    drop(guard);
    let ev_res_finished = recv_catalog_changed(&mut phone_rx, "turn_finished").await;
    let rev_res_finished = ev_res_finished["rev"].as_u64().expect("rev_res_finished");
    assert!(rev_res_finished > rev_res_started);
    assert_eq!(ev_res_finished["sessionId"], sid);

    // Host clock matches or exceeds the last emitted rev.
    assert!(registry.catalog_rev().current() >= rev_res_finished);
    registry.shutdown_all();
}

#[tokio::test]
async fn websocket_session_prompt_with_transition_guard_broadcasts_turn_started() {
    let dir = TestDir::new("ws-prompt-turn-started");
    let script_path = dir.path().join("mock_acp.py");
    std::fs::write(&script_path, MOCK_ACP_SCRIPT).expect("write mock");

    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec![
            script_path.to_string_lossy().into_owned(),
            dir.path().to_string_lossy().into_owned(),
        ],
        cwd: Some(dir.path().to_path_buf()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let state = AppState {
        registry: registry.clone(),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router = build_router_with_db(state, db);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let srv_router = router.clone();
    let srv_task = tokio::spawn(async move {
        let _ = axum::serve(listener, srv_router).await;
    });
    let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/acp"))
        .await
        .expect("connect WS /acp");
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    ws_tx
        .send(WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": 1, "clientCapabilities": {}}
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send initialize");
    let created = post_json(
        &router,
        "/api/sessions/create",
        &json!({ "agent_id": "mock", "cwd": dir.path().to_string_lossy() }),
    )
    .await;
    let sid = created["session_id"]
        .as_str()
        .expect("session_id")
        .to_owned();
    let ev_created = recv_ws_catalog_changed(&mut ws_rx, "session_created").await;
    let rev_created = ev_created["rev"].as_u64().expect("rev_created");

    // Send production WebSocket session/prompt (acquires agent.begin_transition(&sid, false)).
    ws_tx
        .send(WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "session/prompt",
                "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "hello"}]}
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send session/prompt");

    let ev_started = recv_ws_catalog_changed(&mut ws_rx, "turn_started").await;
    let rev_started = ev_started["rev"].as_u64().expect("rev_started");
    assert!(rev_started > rev_created);
    assert_eq!(ev_started["sessionId"], sid);
    assert_eq!(ev_started["session"]["live_state"], "active_turn");

    let ev_finished = recv_ws_catalog_changed(&mut ws_rx, "turn_finished").await;
    let rev_finished = ev_finished["rev"].as_u64().expect("rev_finished");
    assert!(rev_finished > rev_started);
    assert_eq!(ev_finished["sessionId"], sid);
    assert_eq!(ev_finished["session"]["live_state"], "live_local");

    srv_task.abort();
    registry.shutdown_all();
}
