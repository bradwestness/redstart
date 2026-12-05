use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::net::TcpListener;

struct EventCollector {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for EventCollector {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock").push(event);
    }
}

async fn spawn_server_with_py_agent(py_script: &str) -> (String, AgentHandle, ServerDb) {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), py_script.to_owned()],
        None,
    );
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let state = AppState {
        registry,
        token: None,
        connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        pairing: None,
    };
    let app = build_router_with_db(state, db.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr: SocketAddr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("ws://{addr}/acp"), agent, db)
}

const MOCK_STEER_AGENT_PY: &str = r#"
import json, sys, threading, time

active = {}
lock = threading.Lock()

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def run_slow(req_id, sid, evt):
    # Wait up to 30s for session/cancel; if cancel arrives promptly, reply cancelled.
    cancelled = evt.wait(timeout=30.0)
    with lock:
        active.pop(sid, None)
    if cancelled:
        emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled"}})
    else:
        emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    p = msg.get("params") or {}
    if m == "initialize":
        emit({
            "jsonrpc": "2.0", "id": rid,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-steer", "version": "1.0"},
                "agentCapabilities": {"loadSession": True}
            }
        })
    elif m == "session/new":
        emit({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s-steer"}})
    elif m == "session/cancel":
        sid = p.get("sessionId")
        with lock:
            evt = active.get(sid)
        if evt is not None:
            evt.set()
    elif m == "session/prompt":
        sid = p.get("sessionId")
        text = " ".join(b.get("text", "") for b in p.get("prompt", []) if b.get("type") == "text")
        with lock:
            busy = sid in active
        if busy:
            emit({"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": "Session is busy"}})
            continue
        if "slow" in text:
            evt = threading.Event()
            with lock:
                active[sid] = evt
            threading.Thread(target=run_slow, args=(rid, sid, evt), daemon=True).start()
        else:
            emit({
                "jsonrpc": "2.0", "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Steer handled: " + text}}
                }
            })
            emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
"#;

#[tokio::test]
async fn steer_while_queued_turn_is_active_cancels_immediately_without_session_lock_deadlock() {
    let (ws_url, agent, _db) = spawn_server_with_py_agent(MOCK_STEER_AGENT_PY).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        ws_url,
        None,
        Box::new(EventCollector {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");
    client.initialize().await.expect("init");
    let sid = client.new_session("/tmp".to_owned()).await.expect("new");

    // 1. Start slow Turn 0 normally (to make session active).
    let client_bg = Arc::new(client);
    let c0 = Arc::clone(&client_bg);
    let sid0 = sid.clone();
    let t0 = tokio::spawn(async move {
        let _ = c0.send_prompt(sid0, "turn0-slow".to_owned()).await;
    });
    tokio::time::sleep(Duration::from_millis(250)).await;

    // 2. Steer with Turn 1 ("turn1-slow"), which is dispatched via PromptQueueHandle (holds session_lock!).
    let steer1_resp = client_bg
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "turn1-slow".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("steer 1");
    let steer1_val: Value = serde_json::from_str(&steer1_resp).expect("json");
    assert_eq!(steer1_val["result"]["stopReason"], "steered");

    // Wait for Turn 1 ("turn1-slow") to be actively running inside PromptQueueHandle.
    tokio::time::sleep(Duration::from_millis(450)).await;

    // 3. Send Steer 2 ("pivot-now") WHILE Turn 1 is actively held by PromptQueueHandle!
    // Previously, this deadlocked on session_lock for 600 seconds!
    let start = tokio::time::Instant::now();
    let steer2_resp = client_bg
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "pivot-now".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("steer 2");
    let steer2_val: Value = serde_json::from_str(&steer2_resp).expect("json");
    assert_eq!(steer2_val["result"]["stopReason"], "steered");

    // Wait up to 4 seconds for the agent to receive & reply to "pivot-now".
    let mut saw_reply = false;
    while start.elapsed() < Duration::from_secs(4) {
        {
            let guard = events.lock().expect("lock");
            if guard.iter().any(|ev| {
                matches!(ev, RedstartEvent::TextDelta { text, .. } if text.contains("Steer handled: pivot-now"))
            }) {
                saw_reply = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    assert!(
        saw_reply,
        "Second steer prompt was never delivered to agent within 4s! Events: {:?}",
        events.lock().expect("lock")
    );
    let _ = t0.await;
    client_bg.disconnect().await;
    agent.shutdown();
}

#[tokio::test]
async fn auth_caps_emit_when_empty_and_bad_elicitation_json_returns_error() {
    let script = r#"
import json, sys
for raw in sys.stdin:
    raw = raw.strip()
    if not raw: continue
    msg = json.loads(raw)
    if msg.get("method") == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0", "id": msg["id"],
            "result": {"protocolVersion": 1, "agentInfo": {"name": "plain", "version": "1.0"}, "agentCapabilities": {}}
        }) + "\n")
        sys.stdout.flush()
"#;
    let (ws_url, agent, _db) = spawn_server_with_py_agent(script).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        ws_url,
        None,
        Box::new(EventCollector {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");
    client.initialize().await.expect("init");

    let has_empty_auth_caps = events.lock().expect("lock").iter().any(|ev| {
        matches!(
            ev,
            RedstartEvent::AuthCapabilitiesUpdated {
                supports_logout: false,
                methods,
            } if methods.is_empty()
        )
    });
    assert!(
        has_empty_auth_caps,
        "initialize() must emit AuthCapabilitiesUpdated even when empty so clients clear stale auth UI"
    );

    let err = client
        .respond_elicitation(
            "42".to_owned(),
            "accept".to_owned(),
            Some("not-json".to_owned()),
        )
        .await;
    assert!(
        err.is_err(),
        "malformed elicitation content JSON must return Err"
    );

    let non_obj = client
        .respond_elicitation(
            "42".to_owned(),
            "accept".to_owned(),
            Some("[1,2,3]".to_owned()),
        )
        .await;
    assert!(
        non_obj.is_err(),
        "non-object elicitation content JSON must return Err"
    );

    let _ = json!({});
    client.disconnect().await;
    agent.shutdown();
}
