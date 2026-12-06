use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct CollectingListener {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for CollectingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock").push(event);
    }
}

async fn http_json(addr: SocketAddr, method: &str, path: &str, body: Option<&Value>) -> Value {
    let payload = body.map_or_default(ToString::to_string);
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    let mut stream = TcpStream::connect(addr).await.expect("tcp connect");
    stream.write_all(req.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read");
    let text = String::from_utf8(raw).expect("utf8");
    let (hdr, body_str) = text.split_once("\r\n\r\n").expect("http split");
    assert!(
        hdr.starts_with("HTTP/1.1 200") || hdr.starts_with("HTTP/1.0 200"),
        "unexpected HTTP status: {hdr}\nbody: {body_str}"
    );
    serde_json::from_str(body_str).expect("json body")
}

const MOCK_OFFLOAD_AGENT_PY: &str = r#"
import json, sys

loaded = set()
busy_once = False

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-offload", "version": "1.0.0"},
                "agentCapabilities": {"loadSession": True}
            }
        })
    elif method == "session/list":
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "sessions": [
                    {"sessionId": "sess-old", "title": "Old", "cwd": "/tmp", "updatedAt": "2026-01-01T00:00:00Z"},
                    {"sessionId": "sess-main", "title": "Main", "cwd": "/tmp", "updatedAt": "2026-06-01T00:00:00Z"}
                ]
            }
        })
    elif method == "session/load":
        sid = params.get("sessionId", "sess-main")
        loaded.add(sid)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "Check status"}}}
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-plan",
                    "title": "update_steps",
                    "status": "completed",
                    "rawInput": {"steps": [{"title": "Inspect", "status": "done"}, {"title": "Ship", "status": "in_progress"}]}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-web",
                    "title": "search_web",
                    "status": "completed",
                    "rawInput": {"query": "ACP v2 GA", "domain": "github.com"}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "All green!"}}}
        })
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "configOptions": [
                    {"id": "mode", "name": "Mode", "category": "mode", "currentValue": "default", "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]}
                ]
            }
        })
    elif method == "session/prompt":
        sid = params.get("sessionId", "sess-main")
        if sid not in loaded:
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32000, "message": "Session not found"}})
            continue
        if not busy_once:
            busy_once = True
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32000, "message": "Session is busy, wait for it to finish"}})
            continue
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Recovered cleanly!"}}}
        })
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
"#;

#[tokio::test]
async fn host_offloads_prompt_recovery_catalog_session_open_and_tool_classification() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            MOCK_OFFLOAD_AGENT_PY.to_owned(),
        ],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("mock", "Mock Offload", agent.clone()),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    // 1. Pin "sess-old" via /api/meta and verify GET /api/sessions returns merged & sorted catalog.
    let _ = http_json(
        addr,
        "POST",
        "/api/meta",
        Some(&json!({"session_id": "sess-old", "pinned": true, "title": "Pinned Old"})),
    )
    .await;

    let catalog = http_json(addr, "GET", "/api/sessions", None).await;
    let sessions = catalog["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["session_id"], "sess-old");
    assert_eq!(sessions[0]["pinned"], true);
    assert_eq!(sessions[0]["title"], "Pinned Old");
    assert_eq!(sessions[1]["session_id"], "sess-main");

    // 2. Host-owned POST /api/sessions/{id}/open replays, classifies tools, hides update_steps,
    //    finalizes plan steps, and returns configOptions + replay_seq in one response.
    let snap = http_json(
        addr,
        "POST",
        "/api/sessions/sess-main/open",
        Some(&json!({"cwd": "/tmp", "mcp_servers": []})),
    )
    .await;
    assert_eq!(snap["loaded_from_agent"], true);
    let items = snap["items"].as_array().expect("items");
    assert_eq!(items.len(), 3, "unexpected items: {items:?}");
    assert_eq!(items[1]["ui_card"]["cardType"], "web_search");
    assert_eq!(items[1]["ui_card"]["summary"], "ACP v2 GA");
    let plan = snap["plan"].as_array().expect("plan");
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[1]["status"], "completed");
    assert_eq!(snap["config_options"][0]["id"], "mode");

    // 3. Host-managed prompt recovery: sending a prompt to an unloaded session ("sess-unloaded")
    //    auto-reloads on "Session not found" AND backs off on "Session is busy" transparently!
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(CollectingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");
    let _ = client.initialize().await.expect("init");
    client
        .send_prompt("sess-unloaded".to_owned(), "Hi after restart".to_owned())
        .await
        .expect("host recovered both session-not-found and busy error");
    let mut evs = Vec::new();
    for _ in 0..120 {
        evs.clone_from(&events.lock().expect("lock"));
        if evs.iter().any(|e| {
            matches!(
                e,
                RedstartEvent::TextDelta { text, .. } if text.contains("Recovered cleanly!")
            )
        }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(evs.iter().any(|e| matches!(
        e,
        RedstartEvent::TextDelta { text, .. } if text.contains("Recovered cleanly!")
    )));

    client.disconnect().await;
    agent.shutdown();
}
