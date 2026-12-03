use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener, parse_pairing_uri};
use redstart_server::agent::AgentHandle;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router};
use tokio::net::TcpListener;

struct RecordingListener {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for RecordingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock events").push(event);
    }
}

#[test]
fn parses_pairing_uri_across_uniffi_export() {
    let parsed = parse_pairing_uri(
        "redstart://connect?url=wss%3A%2F%2Fbazzite.ts.net%2Facp&name=bazzite&cwd=%2Frepos",
    )
    .expect("valid pairing uri");
    assert_eq!(parsed.url, "wss://bazzite.ts.net/acp");
    assert_eq!(parsed.name.as_deref(), Some("bazzite"));
    assert_eq!(parsed.cwd.as_deref(), Some("/repos"));
}

const MOCK_ACP_SCRIPT: &str = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "Mock ACP", "version": "0.2.0"}
            }
        }), flush=True)
    elif method == "session/list":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessions": [{"sessionId": "sess-1", "title": "Blog work", "cwd": "/repos"}]
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-42"}
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [{"name": "/plan", "description": "Create a plan"}]
                }
            }
        }), flush=True)
    elif method == "session/prompt":
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "plan",
                    "entries": [{"content": "Run tests", "status": "in_progress"}]
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-1",
                    "title": "cargo test",
                    "kind": "execute",
                    "status": "in_progress"
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": 777,
            "method": "session/request_permission",
            "params": {
                "sessionId": "sess-42",
                "toolCall": {"title": "Run cargo test"},
                "options": [{"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"}]
            }
        }), flush=True)
        perm_reply = json.loads(sys.stdin.readline())
        assert perm_reply["id"] == 777
        assert perm_reply["result"]["outcome"]["optionId"] == "allow_once"
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "All tests passed!"}
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }), flush=True)
"#;

#[tokio::test]
async fn client_handles_sessions_tools_plans_commands_and_permissions() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), MOCK_ACP_SCRIPT.to_owned()],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("mock", "Mock ACP", agent.clone()),
        token: Some(Arc::new("top-secret".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(state)).await;
    });

    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        Some("top-secret".to_owned()),
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );

    client.connect().await.expect("connect");
    client.send_ping().await.expect("ping");
    let _ = client.initialize().await.expect("initialize");

    let sessions = client.list_sessions_parsed().await.expect("list sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "sess-1");

    let session_id = client
        .new_session("/repos".to_owned())
        .await
        .expect("new_session");
    assert_eq!(session_id, "sess-42");

    // Kick off prompt concurrently and reply to permission request when it arrives.
    let client_for_prompt = Arc::clone(&client);
    let prompt_task = tokio::spawn(async move {
        client_for_prompt
            .send_prompt(session_id, "run tests".to_owned())
            .await
    });

    // Wait briefly for PermissionRequest event, then approve it.
    let mut approved = false;
    for _ in 0..40 {
        let maybe_req_id = {
            let guard = events.lock().expect("lock");
            guard.iter().find_map(|e| match e {
                RedstartEvent::PermissionRequest { request_id, .. } => Some(*request_id),
                _ => None,
            })
        };
        if let Some(req_id) = maybe_req_id {
            client
                .respond_permission(req_id, Some("allow_once".to_owned()))
                .await
                .expect("respond permission");
            approved = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(approved, "should have received permission request");

    let _ = prompt_task.await.expect("join").expect("prompt ok");
    client
        .cancel_turn("sess-42".to_owned())
        .await
        .expect("cancel");

    client.disconnect().await;
    agent.shutdown();

    let recorded = events.lock().expect("events");
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::AvailableCommands { commands, .. }
        if commands.iter().any(|c| c.name == "/plan")
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::PlanUpdate { steps, .. }
        if steps.len() == 1 && steps[0].content == "Run tests"
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::ToolCall { tool_call_id, title, .. }
        if tool_call_id == "tc-1" && title == "cargo test"
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::TextDelta { text, .. } if text == "All tests passed!"
    )));
}

const STRICT_INIT_ACP_SCRIPT: &str = r#"
import sys, json
initialized = False
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        if initialized:
            print(json.dumps({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32000, "message": "already initialized"}
            }), flush=True)
        else:
            initialized = True
            print(json.dumps({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": {"name": "Strict ACP", "version": "1.0.0"}
                }
            }), flush=True)
"#;

#[tokio::test]
async fn server_caches_initialize_for_strict_single_init_agents() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            STRICT_INIT_ACP_SCRIPT.to_owned(),
        ],
        None,
    );

    let state = AppState {
        registry: AgentRegistry::single("strict", "Strict ACP", agent.clone()),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(state)).await;
    });

    // First client initializes the strict agent.
    let events1 = Arc::new(Mutex::new(Vec::new()));
    let client1 = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events1),
        }),
    );
    client1.connect().await.expect("client1 connect");
    let info1 = client1.initialize().await.expect("client1 initialize");
    assert!(info1.contains("Strict ACP"));
    client1.disconnect().await;

    // Second client reconnects and calls initialize again; server serves cached result
    // without re-sending initialize to the strict child process.
    let events2 = Arc::new(Mutex::new(Vec::new()));
    let client2 = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events2),
        }),
    );
    client2.connect().await.expect("client2 connect");
    let info2 = client2.initialize().await.expect("client2 initialize");
    assert!(info2.contains("Strict ACP"));
    assert!(info2.contains("1.0.0"));

    client2.disconnect().await;
    agent.shutdown();
}
