use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener};
use redstart_server::agent::AgentHandle;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router};
use tokio::net::TcpListener;

struct CollectingListener {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for CollectingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock").push(event);
    }
}

/// Wire-accurate mock reproducing verified upstream quirks from:
/// - `@agentclientprotocol/claude-agent-acp` (v0.115.0)
/// - `@agentclientprotocol/codex-acp` (v2.13.0)
/// - `google-gemini/gemini-cli` (`gemini --acp`)
/// - `anomalyco/opencode` (`opencode acp`)
/// - `block/goose` (`goose acp`)
const UPSTREAM_MOCK_SCRIPT: &str = r#"
import os, sys, json

dialect = sys.argv[1]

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
                "agentInfo": {"name": f"upstream-{dialect}", "version": "1.0.0"},
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {
                        "list": {} if dialect != "gemini" else None,
                        "close": {},
                    },
                    "mcpCapabilities": {"http": True, "sse": True},
                },
            },
        })

    elif method == "session/new":
        cwd = msg.get("params", {}).get("cwd", "")
        if dialect in ("claude", "opencode") and not os.path.isabs(cwd):
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32602, "message": f"cwd must be an absolute path: {cwd}"}})
            continue
        result = {"sessionId": f"{dialect}-s1"}
        if dialect == "gemini":
            result["modes"] = {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}, {"id": "plan", "name": "Plan"}]}
            result["models"] = {"currentModelId": "gemini-2.5-pro", "availableModels": [{"modelId": "gemini-2.5-pro", "name": "Gemini 2.5 Pro"}, {"modelId": "gemini-2.5-flash", "name": "Gemini 2.5 Flash"}]}
        elif dialect == "codex":
            result["configOptions"] = [
                {"configId": "fast_mode", "name": "Fast mode", "type": "boolean", "currentValue": False},
            ]
        else:
            result["configOptions"] = [
                {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]},
            ]
        send({"jsonrpc": "2.0", "id": req_id, "result": result})

    elif method == "session/set_config_option":
        if dialect == "gemini":
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": "Method not found", "data": {"method": "session/set_config_option"}}})
        elif dialect == "goose":
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32603, "message": "Internal error", "data": "Provider model unavailable"}})
        else:
            send({"jsonrpc": "2.0", "id": req_id, "result": {}})

    elif method in ("session/set_mode", "session/set_model"):
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})

    elif method == "session/prompt":
        sid = msg["params"]["sessionId"]
        if dialect == "claude":
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "current_mode_update", "currentModeId": "plan"}}})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "usage_update", "used": 42, "size": 200000, "_meta": {"_claude/rateLimit": {"resetsAt": 1700000000, "status": "allowed_warning", "utilization": 0.9}}}}})
        elif dialect == "goose":
            send({"jsonrpc": "2.0", "id": 7, "method": "_goose/unstable/recipe_params", "params": {"sessionId": sid}})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "current_mode_update", "currentModeId": "plan"}}})
        elif dialect == "opencode":
            send({"jsonrpc": "2.0", "id": 0, "method": "session/request_permission", "params": {"sessionId": sid, "options": [{"optionId": "once", "kind": "allow_once", "name": "Allow once"}], "toolCall": {"title": "Edit src/main.rs"}}})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"OK:{dialect}"}}}})
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#;

async fn spawn_upstream_mock(
    dialect: &str,
) -> (
    AgentHandle,
    Arc<RedstartClient>,
    Arc<Mutex<Vec<RedstartEvent>>>,
) {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            UPSTREAM_MOCK_SCRIPT.to_owned(),
            dialect.to_owned(),
        ],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single(dialect, dialect, agent.clone()),
        token: None,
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
        format!("ws://{addr}/acp/{dialect}"),
        None,
        Box::new(CollectingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");
    client.initialize().await.expect("initialize");
    (agent, client, events)
}

#[tokio::test]
async fn upstream_dialects_handle_legacy_set_mode_relative_cwd_mode_updates_and_vendor_rpcs() {
    // 1. Gemini CLI: legacy modes/models fall back from session/set_config_option to set_mode & set_model.
    {
        let (agent, client, _events) = spawn_upstream_mock("gemini").await;
        let sid = client
            .new_session("/tmp".to_owned())
            .await
            .expect("gemini new");
        client
            .set_config_option(sid.clone(), "mode".to_owned(), "plan".to_owned())
            .await
            .expect("gemini set_mode fallback");
        client
            .set_config_option(sid, "model".to_owned(), "gemini-2.5-flash".to_owned())
            .await
            .expect("gemini set_model fallback");
        client.disconnect().await;
        agent.shutdown();
    }

    // 2. Claude: relative "." cwd canonicalizes to absolute path, current_mode_update + integer resetsAt work.
    {
        let (agent, client, events) = spawn_upstream_mock("claude").await;
        let sid = client
            .new_session(".".to_owned())
            .await
            .expect("claude abs cwd");
        client
            .send_prompt(sid, "hi".to_owned())
            .await
            .expect("claude prompt");
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let evs = events.lock().expect("lock").clone();
        assert!(evs.iter().any(
            |e| matches!(e, RedstartEvent::CurrentModeUpdated { mode_id, .. } if mode_id == "plan")
        ));
        assert!(evs.iter().any(|e| matches!(e, RedstartEvent::UsageUpdated { rate_limit_resets_at: Some(r), .. } if r == "1700000000")));
        client.disconnect().await;
        agent.shutdown();
    }

    // 3. Codex: v2 configId + boolean config option parsed cleanly.
    {
        let (agent, client, events) = spawn_upstream_mock("codex").await;
        let _ = client
            .new_session("/tmp".to_owned())
            .await
            .expect("codex new");
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        let evs = events.lock().expect("lock").clone();
        assert!(evs.iter().any(|e| matches!(e, RedstartEvent::ConfigOptionsUpdated { options } if options.iter().any(|o| o.id == "fast_mode" && o.options.len() == 2))));
        client.disconnect().await;
        agent.shutdown();
    }

    // 4. OpenCode: relative "." cwd canonicalizes + id=0 permission request works.
    {
        let (agent, client, events) = spawn_upstream_mock("opencode").await;
        let sid = client
            .new_session(".".to_owned())
            .await
            .expect("opencode abs cwd");
        client
            .send_prompt(sid, "hi".to_owned())
            .await
            .expect("opencode prompt");
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let evs = events.lock().expect("lock").clone();
        assert!(
            evs.iter()
                .any(|e| matches!(e, RedstartEvent::PermissionRequest { request_id: 0, .. }))
        );
        client.disconnect().await;
        agent.shutdown();
    }

    // 5. Goose: plain-string error.data surfaces clearly + _goose/* agent request handled by server.
    {
        let (agent, client, events) = spawn_upstream_mock("goose").await;
        let sid = client
            .new_session("/tmp".to_owned())
            .await
            .expect("goose new");
        let err = client
            .set_config_option(sid.clone(), "provider".to_owned(), "bad".to_owned())
            .await
            .expect_err("goose error");
        assert!(
            err.to_string().contains("Provider model unavailable"),
            "unexpected err: {err}"
        );
        client
            .send_prompt(sid, "hi".to_owned())
            .await
            .expect("goose prompt");
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let evs = events.lock().expect("lock").clone();
        assert!(evs.iter().any(
            |e| matches!(e, RedstartEvent::CurrentModeUpdated { mode_id, .. } if mode_id == "plan")
        ));
        assert!(!evs.iter().any(
            |e| matches!(e, RedstartEvent::RawNotification { json } if json.contains("_goose/"))
        ));
        client.disconnect().await;
        agent.shutdown();
    }
}
