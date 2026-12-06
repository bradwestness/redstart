use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use tokio::net::TcpListener;

struct Collector {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for Collector {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock").push(event);
    }
}

const PHASE2_MOCK_SCRIPT: &str = r#"
import json, sys
session_seq = 0
for raw in sys.stdin:
    raw = raw.strip()
    if not raw: continue
    msg = json.loads(raw)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        print(json.dumps({
            "jsonrpc":"2.0","id":rid,
            "result":{
                "protocolVersion":1,
                "agentInfo":{"name":"phase2-agy-mock","version":"1.0"},
                "agentCapabilities":{
                    "loadSession":True,
                    "_meta":{"antigravity":{"systemPrompt":{"append":True}}}
                }
            }
        }), flush=True)
    elif m == "session/new":
        session_seq += 1
        sid = f"p2-{session_seq}"
        if session_seq == 1:
            append = msg["params"]["_meta"]["antigravity"]["systemPrompt"]["append"]
            assert append == "Be concise.", f"unexpected systemPrompt append: {append}"
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":sid}}), flush=True)
        if session_seq == 1:
            print(json.dumps({
                "jsonrpc":"2.0","method":"session/update",
                "params":{"sessionId":sid,"update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"compact","description":"Compact context"}]}}
            }), flush=True)
    elif m == "session/load":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{}}), flush=True)
    elif m == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        assert txt == "/compact", f"expected /compact fallback, got {txt}"
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;

async fn wait_for_events(
    events: &Arc<Mutex<Vec<RedstartEvent>>>,
    predicate: impl Fn(&[RedstartEvent]) -> bool,
) -> Vec<RedstartEvent> {
    let mut snapshot = Vec::new();
    for _ in 0..120 {
        snapshot.clone_from(&events.lock().expect("lock"));
        if predicate(&snapshot) {
            return snapshot;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    snapshot
}

#[tokio::test]
async fn phase2_session_compact_system_prompt_and_inline_commands_end_to_end() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            PHASE2_MOCK_SCRIPT.to_owned(),
        ],
        None,
    );
    let registry = AgentRegistry::single("phase2", "Phase 2", agent.clone());
    let state = AppState {
        registry,
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("db");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp/phase2"),
        None,
        Box::new(Collector {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");

    let init_val: serde_json::Value =
        serde_json::from_str(&client.initialize().await.expect("init")).expect("json");
    let exts = init_val["result"]["_meta"]["redstart"]["extensions"]
        .as_array()
        .expect("extensions");
    for ext in ["session_compact", "system_prompt", "inline_commands"] {
        assert!(exts.iter().any(|v| v == ext), "missing extension {ext}");
    }

    // 1. system_prompt append maps onto antigravity append hook & primes cached commands.
    let sid1 = client
        .new_session_with_system_prompt(
            "/tmp".to_owned(),
            Vec::new(),
            Vec::new(),
            Some("Be concise.".to_owned()),
        )
        .await
        .expect("new session 1");
    let _ = wait_for_events(&events, |evs| {
        evs.iter().any(|e| {
            matches!(
                e,
                RedstartEvent::AvailableCommands { commands, .. } if commands.iter().any(|c| c.name == "/compact")
            )
        })
    })
    .await;

    // 2. Subsequent session/load gets inline availableCommands + replayComplete=true.
    events.lock().expect("lock").clear();
    let load_raw = client
        .load_session(sid1.clone(), "/tmp".to_owned())
        .await
        .expect("load session");
    let load_val: serde_json::Value = serde_json::from_str(&load_raw).expect("load json");
    assert_eq!(
        load_val["result"]["_meta"]["redstart"]["replayComplete"],
        true
    );
    assert_eq!(
        load_val["result"]["availableCommands"][0]["name"],
        "compact"
    );
    let load_evs = wait_for_events(&events, |evs| {
        evs.iter().any(|e| {
            matches!(
                e,
                RedstartEvent::AvailableCommands { commands, .. } if commands.iter().any(|c| c.name == "/compact")
            )
        })
    })
    .await;
    assert!(load_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::AvailableCommands { commands, .. } if commands.iter().any(|c| c.name == "/compact")
    )));

    // 3. session/compact translates to /compact on v1 agents and emits SessionCompacted.
    client.compact_session(sid1.clone()).await.expect("compact");
    let compact_evs = wait_for_events(&events, |evs| {
        evs.iter().any(|e| {
            matches!(
                e,
                RedstartEvent::SessionCompacted { session_id, .. } if session_id == &sid1
            )
        })
    })
    .await;
    assert!(compact_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::SessionCompacted { session_id, .. } if session_id == &sid1
    )));

    client.disconnect().await;
    agent.shutdown();
}
