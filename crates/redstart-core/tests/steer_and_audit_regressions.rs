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

#[tokio::test]
async fn preempted_reload_aborts_prompt_immediately_as_cancelled_and_escaped_spoof_id_rejected() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let script = r#"
import json, sys, time
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0", "id": rid,
            "result": {"protocolVersion": 1, "agentInfo": {"name": "reload-stall", "version": "1.0"}, "agentCapabilities": {"loadSession": True}}
        }) + "\n")
        sys.stdout.flush()
    elif m == "session/prompt":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0", "id": rid,
            "error": {"code": -32000, "message": "Session not found"}
        }) + "\n")
        sys.stdout.flush()
    elif m == "session/load":
        # Deliberately hang so only preemption can unblock reload recovery promptly.
        time.sleep(30.0)
"#;
    let (ws_url, agent, _db) = spawn_server_with_py_agent(script).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("ws connect");

    // 1. Escaped JSON key attempting to spoof reserved internal ID must be rejected with -32600.
    ws.send(Message::Text(
        r#"{"jsonrpc":"2.0","\u0069d":"qprompt-99-0","method":"_noop"}"#.into(),
    ))
    .await
    .expect("send spoof");
    let spoof_reply = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(Message::Text(txt))) = ws.next().await {
            if let Ok(v) = serde_json::from_str::<Value>(&txt)
                && v.get("id").and_then(Value::as_str) == Some("qprompt-99-0")
            {
                return v;
            }
        }
        panic!("ws closed before spoof reply");
    })
    .await
    .expect("spoof reply timeout");
    assert_eq!(spoof_reply["error"]["code"], -32600);

    // 2. Client prompt hitting SessionNotFound -> stalled session/load, then preempted by
    //    session/cancel must abort immediately (< 3s, not 20s) with stopReason=cancelled.
    let started = tokio::time::Instant::now();
    ws.send(Message::Text(
        json!({
            "jsonrpc": "2.0",
            "id": 77,
            "method": "session/prompt",
            "params": {
                "sessionId": "s-reload-preempt",
                "prompt": [{"type": "text", "text": "hello"}]
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .expect("send prompt");

    // Wait until prompt recovery enters session/load before cancelling via escaped method.
    for _ in 0..80 {
        if agent.is_loading_session("s-reload-preempt") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        agent.is_loading_session("s-reload-preempt"),
        "prompt recovery should enter session/load before cancel"
    );
    ws.send(Message::Text(
        r#"{"jsonrpc":"2.0","method":"session\/cancel","params":{"sessionId":"s-reload-preempt"}}"#
            .into(),
    ))
    .await
    .expect("send escaped cancel");

    let prompt_reply = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(Message::Text(txt))) = ws.next().await {
            if let Ok(v) = serde_json::from_str::<Value>(&txt)
                && v.get("id") == Some(&json!(77))
            {
                return v;
            }
        }
        panic!("ws closed before prompt reply");
    })
    .await
    .expect("preempted reload must abort quickly instead of hanging 20s");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(
        prompt_reply["result"]["stopReason"], "cancelled",
        "preempted reload must return cancelled, not stale error: {prompt_reply}"
    );
    assert!(prompt_reply.get("error").is_none());

    agent.shutdown();
}

const MOCK_OMP_NATIVE_STEER_PY: &str = r#"
import json, sys, threading

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

active = {}
lock = threading.Lock()

def run_hold(rid, sid, evt):
    evt.wait(10.0)
    with lock:
        active.pop(sid, None)
    emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})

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
            "result": {"protocolVersion": 1, "agentCapabilities": {}, "_meta": {"steering": {"supported": True}}}
        })
    elif m == "session/new":
        emit({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s-omp"}})
    elif m == "session/prompt":
        sid = p.get("sessionId")
        text = " ".join(b.get("text", "") for b in p.get("prompt", []) if b.get("type") == "text")
        if "hold" in text:
            evt = threading.Event()
            with lock:
                active[sid] = evt
            threading.Thread(target=run_hold, args=(rid, sid, evt), daemon=True).start()
        else:
            emit({
                "jsonrpc": "2.0", "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Fallback prompt ran: " + text}}
                }
            })
            emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif m == "_session/steering":
        sid = p.get("sessionId")
        text = " ".join(b.get("text", "") for b in p.get("prompt", []) if b.get("type") == "text")
        if "inject-ok" in text:
            emit({"jsonrpc": "2.0", "id": rid, "result": {"outcome": "injected", "queue": "steering"}})
        elif "fail-now" in text:
            emit({"jsonrpc": "2.0", "id": rid, "result": {"outcome": "failed", "reason": "Injection rejected by omp"}})
        elif "race-end" in text:
            with lock:
                evt = active.get(sid)
            if evt is not None:
                evt.set()
            emit({"jsonrpc": "2.0", "id": rid, "result": {"outcome": "promptRequired", "queue": "steering"}})
"#;

#[tokio::test]
async fn omp_native_steering_handles_injected_failed_and_prompt_required_outcomes() {
    let (ws_url, agent, _db) = spawn_server_with_py_agent(MOCK_OMP_NATIVE_STEER_PY).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(RedstartClient::new(
        ws_url,
        None,
        Box::new(EventCollector {
            events: Arc::clone(&events),
        }),
    ));
    client.connect().await.expect("connect");
    client.initialize().await.expect("init");
    assert!(
        agent.supports_native_steering(),
        "omp top-level _meta.steering must enable native steering"
    );
    let sid = client.new_session("/tmp".to_owned()).await.expect("new");

    // Start a held turn and wait until its session/prompt is committed to child stdin.
    let c0 = Arc::clone(&client);
    let sid0 = sid.clone();
    let t0 = tokio::spawn(async move {
        let _ = c0.send_prompt(sid0, "hold-turn".to_owned()).await;
    });
    wait_for_active_turn(&agent, &sid, true).await;

    // 1. `outcome: "injected"` returns stopReason: "steered".
    let ok_resp = client
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "inject-ok".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("injected steer should succeed");
    let ok_val: Value = serde_json::from_str(&ok_resp).expect("json");
    assert_eq!(ok_val["result"]["stopReason"], "steered");

    // 2. `outcome: "failed"` surfaces an error instead of silently claiming "steered".
    let fail_err = client
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "fail-now".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect_err("failed native steer must return an error");
    assert!(
        fail_err.to_string().contains("Injection rejected by omp"),
        "unexpected error: {fail_err}"
    );

    // 3. `outcome: "promptRequired"` transparently falls back to `session/prompt`.
    let race_resp = client
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "race-end".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("promptRequired fallback should complete");
    let race_val: Value = serde_json::from_str(&race_resp).expect("json");
    assert_eq!(race_val["result"]["stopReason"], "end_turn");
    let saw_fallback = events.lock().expect("lock").iter().any(|ev| {
        matches!(ev, RedstartEvent::TextDelta { text, .. } if text.contains("Fallback prompt ran: race-end"))
    });
    assert!(saw_fallback, "expected fallback session/prompt output");
    let _ = tokio::time::timeout(Duration::from_secs(4), t0).await;

    client.disconnect().await;
    agent.shutdown();
}

const MOCK_OMP_STEER_RACE_PY: &str = r#"
import json, sys, threading, time

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

active = {}
pending_cancel_steer = {}
lock = threading.Lock()

def run_hold(rid, sid, st):
    st["evt"].wait(10.0)
    with lock:
        active.pop(sid, None)
    emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": st["reason"]}})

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
            "result": {"protocolVersion": 1, "agentCapabilities": {}, "_meta": {"steering": {"supported": True}}}
        })
    elif m == "session/new":
        emit({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s-race"}})
    elif m == "session/cancel":
        sid = p.get("sessionId")
        with lock:
            st = active.get(sid)
            steer_id = pending_cancel_steer.pop(sid, None)
        if st is not None:
            st["reason"] = "cancelled"
        if steer_id is not None:
            emit({"jsonrpc": "2.0", "id": steer_id, "result": {"outcome": "promptRequired", "queue": "steering"}})
        if st is not None:
            st["evt"].set()
    elif m == "session/prompt":
        sid = p.get("sessionId")
        text = " ".join(b.get("text", "") for b in p.get("prompt", []) if b.get("type") == "text")
        with lock:
            busy = sid in active
        if busy:
            emit({"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": "Session is busy"}})
            continue
        if "hold" in text:
            st = {"evt": threading.Event(), "reason": "end_turn"}
            with lock:
                active[sid] = st
            threading.Thread(target=run_hold, args=(rid, sid, st), daemon=True).start()
        else:
            emit({
                "jsonrpc": "2.0", "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "RAN:" + text}}
                }
            })
            emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif m == "_session/steering":
        sid = p.get("sessionId")
        text = " ".join(b.get("text", "") for b in p.get("prompt", []) if b.get("type") == "text")
        if "wait-cancel" in text:
            with lock:
                pending_cancel_steer[sid] = rid
        elif "gap-check" in text:
            with lock:
                st = active.pop(sid, None)
            def finish_then_require(steer_id, old_st):
                if old_st is not None:
                    old_st["reason"] = "end_turn"
                    old_st["evt"].set()
                time.sleep(0.15)
                emit({"jsonrpc": "2.0", "id": steer_id, "result": {"outcome": "promptRequired", "queue": "steering"}})
            threading.Thread(target=finish_then_require, args=(rid, st), daemon=True).start()
"#;

async fn wait_for_active_turn(agent: &AgentHandle, sid: &str, want_active: bool) {
    for _ in 0..120 {
        let matched = if want_active {
            agent.has_in_flight_prompts(sid)
        } else {
            !agent.has_active_turn(sid)
        };
        if matched {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    if want_active {
        assert!(agent.has_in_flight_prompts(sid));
    } else {
        assert!(!agent.has_active_turn(sid));
    }
}

#[tokio::test]
async fn omp_native_steer_cancel_aborts_prompt_required_fallback() {
    let (ws_url, agent, _db) = spawn_server_with_py_agent(MOCK_OMP_STEER_RACE_PY).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(RedstartClient::new(
        ws_url,
        None,
        Box::new(EventCollector {
            events: Arc::clone(&events),
        }),
    ));
    client.connect().await.expect("connect");
    client.initialize().await.expect("init");
    let sid = client.new_session("/tmp".to_owned()).await.expect("new");

    let c0 = Arc::clone(&client);
    let sid0 = sid.clone();
    let t0 = tokio::spawn(async move { c0.send_prompt(sid0, "hold-a".to_owned()).await });
    wait_for_active_turn(&agent, &sid, true).await;

    let c1 = Arc::clone(&client);
    let sid1 = sid.clone();
    let steer_task = tokio::spawn(async move {
        c1.send_prompt_with_queue_mode_and_cwd(
            sid1,
            "wait-cancel-steer".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
    });
    for _ in 0..120 {
        if agent
            .active_turns()
            .iter()
            .any(|t| t.session_id == sid && t.label.contains("Steering"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    client.cancel_turn(sid.clone()).await.expect("cancel");

    let steer_resp = tokio::time::timeout(Duration::from_secs(4), steer_task)
        .await
        .expect("steer must settle after cancel")
        .expect("join")
        .expect("cancelled steer should return JSON-RPC result");
    let steer_val: Value = serde_json::from_str(&steer_resp).expect("json");
    assert_eq!(steer_val["result"]["stopReason"], "cancelled");
    let _ = tokio::time::timeout(Duration::from_secs(4), t0).await;

    let ran_after_cancel = events.lock().expect("lock").iter().any(|ev| {
        matches!(ev, RedstartEvent::TextDelta { text, .. } if text.contains("RAN:wait-cancel-steer"))
    });
    assert!(
        !ran_after_cancel,
        "preempted native steer must NOT execute as a new session/prompt after session/cancel"
    );
    wait_for_active_turn(&agent, &sid, false).await;

    client.disconnect().await;
    agent.shutdown();
}

#[tokio::test]
async fn omp_native_steer_prompt_required_blocks_queued_prompt_jump() {
    let (ws_url, agent, _db) = spawn_server_with_py_agent(MOCK_OMP_STEER_RACE_PY).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(RedstartClient::new(
        ws_url,
        None,
        Box::new(EventCollector {
            events: Arc::clone(&events),
        }),
    ));
    client.connect().await.expect("connect");
    client.initialize().await.expect("init");
    let sid = client.new_session("/tmp".to_owned()).await.expect("new");

    let c2 = Arc::clone(&client);
    let sid2 = sid.clone();
    let t2 = tokio::spawn(async move { c2.send_prompt(sid2, "hold-b".to_owned()).await });
    wait_for_active_turn(&agent, &sid, true).await;

    let q_resp = client
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "queued-second".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("queue".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("enqueue Q1");
    let q_val: Value = serde_json::from_str(&q_resp).expect("json");
    assert_eq!(q_val["result"]["stopReason"], "queued");

    let gap_resp = client
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "gap-check".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("gap-check steer must complete via fallback prompt");
    let gap_val: Value = serde_json::from_str(&gap_resp).expect("json");
    assert_eq!(gap_val["result"]["stopReason"], "end_turn");
    let _ = tokio::time::timeout(Duration::from_secs(4), t2).await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let ran_q1 = events.lock().expect("lock").iter().any(|ev| {
            matches!(ev, RedstartEvent::TextDelta { text, .. } if text.contains("RAN:queued-second"))
        });
        if ran_q1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "queued follow-up prompt never drained; events: {:?}",
            events.lock().expect("lock")
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let deltas: Vec<String> = events
        .lock()
        .expect("lock")
        .iter()
        .filter_map(|ev| match ev {
            RedstartEvent::TextDelta { text, .. } if text.starts_with("RAN:") => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec!["RAN:gap-check".to_owned(), "RAN:queued-second".to_owned()],
        "native steer fallback must run strictly before queued follow-up prompt"
    );

    client.disconnect().await;
    agent.shutdown();
}

const MOCK_OMP_FALLBACK_CRASH_PY: &str = r#"
import json, sys, threading

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

active = {}
lock = threading.Lock()

def run_hold(rid, sid, evt):
    evt.wait(10.0)
    with lock:
        active.pop(sid, None)
    emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})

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
            "result": {"protocolVersion": 1, "agentCapabilities": {}, "_meta": {"steering": {"supported": True}}}
        })
    elif m == "session/new":
        emit({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s-crash"}})
    elif m == "session/prompt":
        sid = p.get("sessionId")
        text = " ".join(b.get("text", "") for b in p.get("prompt", []) if b.get("type") == "text")
        if "hold" in text:
            evt = threading.Event()
            with lock:
                active[sid] = evt
            threading.Thread(target=run_hold, args=(rid, sid, evt), daemon=True).start()
        elif "crash-fallback" in text:
            sys.exit(1)
        else:
            emit({
                "jsonrpc": "2.0", "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "OK:" + text}}
                }
            })
            emit({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif m == "_session/steering":
        sid = p.get("sessionId")
        with lock:
            evt = active.get(sid)
        if evt is not None:
            evt.set()
        emit({"jsonrpc": "2.0", "id": rid, "result": {"outcome": "promptRequired", "queue": "steering"}})
"#;

#[tokio::test]
async fn omp_native_steer_fallback_crash_settles_client_rpc_and_reservation_uses_v1_steer() {
    let (ws_url, agent, _db) = spawn_server_with_py_agent(MOCK_OMP_FALLBACK_CRASH_PY).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(RedstartClient::new(
        ws_url,
        None,
        Box::new(EventCollector {
            events: Arc::clone(&events),
        }),
    ));
    client.connect().await.expect("connect");
    client.initialize().await.expect("init");
    assert!(agent.supports_native_steering());
    let sid = client.new_session("/tmp".to_owned()).await.expect("new");

    // 1. Reservation-only turn (empty prompt_ids): native steer must NOT overtake via
    // `_session/steering`; it must fall through to v1 steer preemption and run cleanly.
    let (_preempt_gen, mut preempt_rx) = agent.subscribe_preempt(&sid);
    let reservation = agent.begin_transition(&sid, false);
    let steer_resp = client
        .send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "during-reservation".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        )
        .await
        .expect("v1 steer during reservation must succeed");
    let steer_val: Value = serde_json::from_str(&steer_resp).expect("json");
    assert_eq!(steer_val["result"]["stopReason"], "steered");
    assert_eq!(
        steer_val["result"]["_meta"]["redstart"]["extension"],
        "steer"
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(2), preempt_rx.changed())
            .await
            .is_ok(),
        "v1 steer fallback must preempt the starting/reloading turn"
    );
    drop(reservation);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    loop {
        if events.lock().expect("lock").iter().any(|ev| {
            matches!(ev, RedstartEvent::TextDelta { text, .. } if text.contains("OK:during-reservation"))
        }) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "v1 steer prompt never ran"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    wait_for_active_turn(&agent, &sid, false).await;

    // 2. Child crashes while executing promptRequired fallback session/prompt -> client RPC must
    // settle immediately with "Agent connection interrupted" instead of hanging forever.
    let c0 = Arc::clone(&client);
    let sid0 = sid.clone();
    let t0 = tokio::spawn(async move { c0.send_prompt(sid0, "hold-crash".to_owned()).await });
    wait_for_active_turn(&agent, &sid, true).await;

    let crash_err = tokio::time::timeout(
        Duration::from_secs(5),
        client.send_prompt_with_queue_mode_and_cwd(
            sid.clone(),
            "crash-fallback".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("steer".to_owned()),
            Some("/tmp".to_owned()),
        ),
    )
    .await
    .expect("client RPC must not hang when child crashes during promptRequired fallback")
    .expect_err("crashed fallback prompt must return an error");
    assert!(
        crash_err
            .to_string()
            .contains("Agent connection interrupted"),
        "expected interrupted error, got: {crash_err}"
    );
    let _ = tokio::time::timeout(Duration::from_secs(3), t0).await;

    client.disconnect().await;
    agent.shutdown();
}
