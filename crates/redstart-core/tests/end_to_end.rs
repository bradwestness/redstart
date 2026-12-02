use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_bridge::agent::AgentHandle;
use redstart_bridge::server::{AppState, build_router};
use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener};
use tokio::net::TcpListener;

struct RecordingListener {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for RecordingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock events").push(event);
    }
}

#[tokio::test]
async fn client_connects_initializes_and_receives_streaming_deltas() {
    let mock_acp = r#"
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
                "agentInfo": {"name": "Mock ACP", "version": "0.1.0"}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-42"}
        }), flush=True)
    elif method == "session/prompt":
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "Hello from Redstart!"}
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }), flush=True)
"#;

    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), mock_acp.to_owned()],
        None,
    );
    let state = AppState {
        agent: agent.clone(),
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
    let session_id = client
        .new_session("/tmp".to_owned())
        .await
        .expect("new_session");
    assert_eq!(session_id, "sess-42");

    let _ = client
        .send_prompt(session_id, "hi".to_owned())
        .await
        .expect("prompt");

    client.disconnect().await;
    agent.shutdown();

    let recorded = events.lock().expect("events");
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::AgentInitialized { name, version }
        if name == "Mock ACP" && version == "0.1.0"
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::TextDelta { session_id, text }
        if session_id == "sess-42" && text == "Hello from Redstart!"
    )));
}
