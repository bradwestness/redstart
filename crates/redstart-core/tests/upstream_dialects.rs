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
        elif dialect == "qwen":
            result["configOptions"] = [
                {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]},
                {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "llama-primary", "options": [{"value": "llama-primary", "name": "llama-primary"}, {"value": "llama-fast", "name": "llama-fast"}]},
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

    elif method == "qwen/settings/setCoreValue":
        p = msg.get("params", {})
        if p.get("key") == "fastModel" and p.get("scope") in ("user", "workspace"):
            send({"jsonrpc": "2.0", "id": req_id, "result": {"merged": {"values": {"fastModel": p.get("value", "")}}}})
        else:
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32602, "message": "Invalid setCoreValue params"}})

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
    let init_json = client.initialize().await.expect("initialize");
    let init_v: serde_json::Value = serde_json::from_str(&init_json).expect("init json");
    assert_eq!(init_v["result"]["_meta"]["redstart"]["canonicalVersion"], 1);
    assert_eq!(init_v["result"]["_meta"]["redstart"]["normalized"], true);
    assert_eq!(
        init_v["result"]["_meta"]["redstart"]["extensions"],
        serde_json::json!(["fast_model"])
    );
    (agent, client, events)
}

#[tokio::test]
async fn upstream_dialect_gemini_host_normalizes_config_and_legacy_set_fallback() {
    let (agent, client, events) = spawn_upstream_mock("gemini").await;
    let sid = client
        .new_session("/tmp".to_owned())
        .await
        .expect("gemini new");
    client
        .set_config_option(sid.clone(), "mode".to_owned(), "plan".to_owned())
        .await
        .expect("gemini host set_mode fallback");
    client
        .set_config_option(sid, "model".to_owned(), "gemini-2.5-flash".to_owned())
        .await
        .expect("gemini host set_model fallback");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let evs = events.lock().expect("lock").clone();
    assert!(evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "mode" && o.current_value == "plan")
                && options.iter().any(|o| o.id == "model" && o.current_value == "gemini-2.5-flash")
    )));
    client.disconnect().await;
    agent.shutdown();
}

#[tokio::test]
async fn upstream_dialect_claude_and_codex_normalize_mode_usage_and_v2_config() {
    // Claude: relative "." cwd canonicalizes, current_mode_update -> config_option_update, integer resetsAt.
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
    assert!(evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "mode" && o.current_value == "plan")
    )));
    assert!(evs.iter().any(|e| matches!(
        e,
        RedstartEvent::UsageUpdated { rate_limit_resets_at: Some(r), .. } if r == "1700000000"
    )));
    client.disconnect().await;
    agent.shutdown();

    // Codex: v2 configId + boolean config option normalized cleanly.
    let (agent, client, events) = spawn_upstream_mock("codex").await;
    let _ = client
        .new_session("/tmp".to_owned())
        .await
        .expect("codex new");
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    let evs = events.lock().expect("lock").clone();
    assert!(evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "fast_mode" && o.options.len() == 2)
    )));
    client.disconnect().await;
    agent.shutdown();
}

#[tokio::test]
async fn upstream_dialect_opencode_and_goose_normalize_permissions_errors_and_vendor_rpcs() {
    // OpenCode: relative "." cwd canonicalizes + id=0 permission request works.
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

    // Goose: plain-string error.data promoted into error.message + _goose/* auto-replied by host.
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
    assert!(evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "mode" && o.current_value == "plan")
    )));
    assert!(
        !evs.iter().any(
            |e| matches!(e, RedstartEvent::RawNotification { json } if json.contains("_goose/"))
        )
    );
    client.disconnect().await;
    agent.shutdown();
}

#[tokio::test]
async fn upstream_dialect_qwen_fast_model_redstart_extension() {
    let (agent, client, events) = spawn_upstream_mock("qwen").await;
    let sid = client
        .new_session("/tmp".to_owned())
        .await
        .expect("qwen new");
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    let init_evs = events.lock().expect("lock").clone();
    assert!(init_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "fast_model"
                && o.category.as_deref() == Some("_redstart_fast_model")
                && o.options.iter().any(|c| c.value == "__default__")
                && o.options.iter().any(|c| c.value == "llama-fast"))
    )));

    // Selecting "llama-fast" translates on host into qwen/settings/setCoreValue and emits canonical configOptions.
    client
        .set_config_option(
            sid.clone(),
            "fast_model".to_owned(),
            "llama-fast".to_owned(),
        )
        .await
        .expect("qwen fast_model set");
    client
        .set_config_option(sid, "fast_model".to_owned(), "__default__".to_owned())
        .await
        .expect("qwen fast_model reset to auto");
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    let all_evs = events.lock().expect("lock").clone();
    assert!(all_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "fast_model" && o.current_value == "llama-fast")
    )));
    assert!(all_evs.iter().any(|e| matches!(
        e,
        RedstartEvent::ConfigOptionsUpdated { options }
            if options.iter().any(|o| o.id == "fast_model" && o.current_value == "__default__")
    )));

    client.disconnect().await;
    agent.shutdown();
}
