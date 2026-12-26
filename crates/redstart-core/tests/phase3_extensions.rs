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

const PHASE3_MOCK_SCRIPT: &str = r#"
import json, sys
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
                "agentInfo":{"name":"phase3-mock","version":"1.0"},
                "agentCapabilities":{"loadSession":True,"auth":{"logout":{}}},
                "authMethods":[{"id":"oauth-personal","name":"Google OAuth","description":"Sign in"}]
            }
        }), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"p3-1"}}), flush=True)
    elif m == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if txt == "trigger-auth-err":
            print(json.dumps({"jsonrpc":"2.0","id":rid,"error":{"code":-32000,"message":"Authentication required"}}), flush=True)
            continue
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"p3-1","update":{"sessionUpdate":"tool_call","toolCallId":"sa-1","title":"invoke_subagent","status":"in_progress","rawInput":{"Role":"Codebase Researcher","TypeName":"research","Prompt":"Inspect protocol"}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"p3-1","update":{"sessionUpdate":"tool_call","toolCallId":"child-1","title":"read_file","status":"completed","_meta":{"parentToolUseId":"sa-1"}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"p3-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"sa-1","status":"completed","rawOutput":{"summary":"Protocol audit complete"}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
    elif m == "authenticate":
        assert msg["params"]["methodId"] == "oauth-personal"
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"authenticated":True}}), flush=True)
    elif m == "_redstart/viewing_session":
        raise SystemExit("host must consume _redstart/viewing_session locally")
    elif m == "auth/logout":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{}}), flush=True)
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
async fn phase3_subagents_and_auth_lifecycle_end_to_end() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            PHASE3_MOCK_SCRIPT.to_owned(),
        ],
        None,
    );
    let registry = AgentRegistry::single("phase3", "Phase 3", agent.clone());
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
        format!("ws://{addr}/acp/phase3"),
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
    assert!(exts.iter().any(|v| v == "subagents"));
    assert!(exts.iter().any(|v| v == "auth_lifecycle"));
    assert_eq!(
        init_val["result"]["_meta"]["redstart"]["auth"]["supportsLogout"],
        true
    );

    let caps = init_val["result"]["_meta"]["redstart"]["capabilities"]
        .as_array()
        .expect("capabilities");
    assert!(caps.iter().any(|v| v == "client_session_lease"));

    let sid = client.new_session("/tmp".to_owned()).await.expect("new");
    client
        .notify_viewing_session(Some(sid.clone()))
        .await
        .expect("notify viewing session");
    client.send_ping().await.expect("ping after lease");
    client
        .send_prompt(sid.clone(), "audit".to_owned())
        .await
        .expect("prompt");
    assert!(
        client
            .send_prompt(sid, "trigger-auth-err".to_owned())
            .await
            .is_err()
    );

    let auth_resp = client
        .authenticate("oauth-personal".to_owned())
        .await
        .expect("auth");
    assert!(auth_resp.contains("authenticated"));
    client.logout().await.expect("logout");

    let all_evs = wait_for_events(&events, |evs| {
        evs.iter().any(|e| matches!(e, RedstartEvent::AuthCapabilitiesUpdated { supports_logout: true, .. }))
            && evs.iter().any(|e| matches!(e, RedstartEvent::SubagentUpdated { subagent_id, status, .. } if subagent_id == "sa-1" && status == "completed"))
            && evs.iter().any(|e| matches!(e, RedstartEvent::AuthRequired { .. }))
    })
    .await;
    assert!(all_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::AuthCapabilitiesUpdated { supports_logout: true, methods }
            if methods.iter().any(|m| m.id == "oauth-personal")
    )));
    assert!(all_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::SubagentUpdated { subagent_id, role, status, tool_count, .. }
            if subagent_id == "sa-1" && role == "Codebase Researcher" && status == "completed" && *tool_count == 1
    )));
    assert!(all_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::AuthRequired { methods, .. }
            if methods.iter().any(|m| m.id == "oauth-personal")
    )));

    client
        .notify_viewing_session(None)
        .await
        .expect("clear viewing session");
    client.send_ping().await.expect("ping after clear");
    client.disconnect().await;
    agent.shutdown();
}
