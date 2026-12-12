use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use tokio::net::TcpListener;

struct CollectingListener {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for CollectingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock").push(event);
    }
}

/// Parameterized mock ACP server reproducing real-world wire format differences across
/// all discovered ACP agent dialects (`agy`, `qwen`, `claude`, `codex`, `gemini`, `opencode`, `goose`, `omp`).
const DIALECT_MOCK_SCRIPT: &str = r#"
import sys, json

dialect = sys.argv[1]
initialized = False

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
        if dialect == "claude" and initialized:
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32000, "message": "already initialized"}})
            continue
        initialized = True
        # Capabilities mirror live `session/list` + `initialize` probes (Dec 2026): OpenCode 1.19 and
        # Goose 1.62 now load + list; Gemini CLI 0.73 loads but does not implement `session/list`.
        caps = {
            "loadSession": True,
            "sessionCapabilities": {
                "list": None if dialect == "gemini" else {},
                "fork": {} if dialect in ("agy", "claude", "codex", "opencode", "omp") else None,
                "resume": {} if dialect in ("agy", "qwen", "claude", "codex", "opencode", "omp") else None,
                "delete": {} if dialect in ("claude", "codex", "goose") else None,
            },
            "mcpCapabilities": {"http": True, "sse": True} if dialect == "omp" else None,
            "promptCapabilities": {"image": True, "audio": dialect == "agy", "embeddedContext": True},
        }
        result = {
            "protocolVersion": 1,
            "agentInfo": {"name": f"Mock-{dialect}", "version": "1.2.3"},
            "agentCapabilities": caps,
        }
        if dialect == "omp":
            result["_meta"] = {"steering": {"supported": True}}
        elif dialect == "codex":
            result["_meta"] = {"steering": {"supported": True}, "sessionRead": {}}
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": result,
        }
        if dialect == "qwen":
            resp["error"] = None
        send(resp)
        if dialect == "codex":
            # codex-acp 2.13 dual-emits legacy-prefixed and current auth status notifications.
            for m in ("_auth/status_update", "auth/status_update"):
                send({"jsonrpc": "2.0", "method": m, "params": {"status": "authenticated"}})

    elif method == "session/list":
        if dialect == "gemini":
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": "\"Method not found\": session/list"}})
            continue
        if dialect == "codex":
            sessions = [{"sessionId": None, "id": "codex-s1", "title": "Codex Session", "cwd": "/tmp"}]
        else:
            sessions = [{"sessionId": f"{dialect}-s1", "title": f"{dialect} Session", "cwd": "/tmp"}]
        if dialect == "goose":
            sessions[0]["_meta"] = {"sessionType": "user", "messageCount": 2}
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessions": sessions}})

    elif method == "session/load":
        sid = msg["params"]["sessionId"]
        if dialect == "qwen":
            # Reproduce Qwen 0.28.0 rejecting session/load on brand-new empty sessions.
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32023, "message": "Session write ownership could not be verified.", "data": {"errorKind": "session_writer_unavailable"}}})
        else:
            send({"jsonrpc": "2.0", "id": req_id, "result": {}})

    elif method == "session/new":
        sid = f"{dialect}-new-1"
        result = {"sessionId": sid}
        if dialect == "qwen":
            # Qwen 0.28.0 emits configOptions (including unavailable workflow_mode) alongside models/modes.
            result["models"] = {
                "currentModelId": "qwen3-coder",
                "availableModels": [{"modelId": "qwen3-coder", "name": "Qwen 3 Coder"}],
            }
            result["modes"] = {
                "currentModeId": "default",
                "availableModes": [{"id": "default", "name": "Default"}],
            }
            result["configOptions"] = [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "currentValue": "qwen3-coder",
                    "options": [{"value": "qwen3-coder", "name": "Qwen 3 Coder"}],
                },
                {
                    "id": "workflow_mode",
                    "name": "Workflow mode",
                    "currentValue": "off",
                    "options": [{"value": "off", "name": "Off"}, {"value": "on", "name": "On"}],
                    "_meta": {"qwen.workflowMode": {"available": False, "reason": "workflow_unavailable"}},
                },
            ]
        elif dialect == "claude":
            # Grouped ACP SessionConfigSelectGroup shape
            result["configOptions"] = [{
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "claude-sonnet",
                "options": [{
                    "group": "anthropic",
                    "name": "Anthropic",
                    "options": [{"value": "claude-sonnet", "name": "Claude Sonnet"}],
                }],
            }]
        elif dialect == "omp":
            result["configOptions"] = [
                {
                    "id": "mode",
                    "name": "Mode",
                    "category": "mode",
                    "type": "select",
                    "currentValue": "default",
                    "options": [
                        {"value": "default", "name": "Default"},
                        {"value": "plan", "name": "Plan"},
                    ],
                },
                {
                    "id": "thinking",
                    "name": "Thinking",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "off",
                    "options": [
                        {"value": "off", "name": "Off"},
                        {"value": "auto", "name": "Auto"},
                    ],
                },
            ]
        else:
            result["configOptions"] = [{
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": f"{dialect}-pro",
                "options": [{"value": f"{dialect}-pro", "name": f"{dialect} Pro"}],
            }]
        resp = {"jsonrpc": "2.0", "id": req_id, "result": result}
        if dialect == "qwen":
            resp["error"] = None
        send(resp)

    elif method == "session/prompt":
        sid = msg["params"]["sessionId"]
        if dialect in ("agy", "gemini"):
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Analyzing..."}}
                }
            })
        if dialect == "agy":
            # Tool call with structured JSON rawInput (update_steps) and partial tool_call_update
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-steps",
                        "title": "Run update_steps",
                        "kind": "other",
                        "status": "in_progress",
                        "rawInput": {"steps": [{"status": "done", "title": "Check protocol"}]}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-steps",
                        "status": "completed"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "session_info_update", "title": "Updated Title"}
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "usage_update", "used": 1200, "size": 128000}
                }
            })
        if dialect == "omp":
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "available_commands_update",
                        "availableCommands": [{"name": "switch", "description": "Switch model for this session"}],
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "session_info_update", "title": "OMP Session"}
                }
            })
        if dialect == "qwen":
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "available_commands_update",
                        "availableCommands": [{"name": "compact", "description": "Compact context"}],
                        "_meta": {"availableSkills": ["review"], "availableSkillDetails": [{"name": "review", "body": "X" * 40000}]}
                    }
                }
            })
            # Empty agent_message_chunk lifecycle frame + metadata-only tool_call_update + mid-turn drain RPC
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": ""},
                        "_meta": {"executionLifecycle": {"phase": "started"}}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-qwen-life",
                        "_meta": {"toolLifecycle": {"phase": "started"}}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "id": 0,
                "method": "craft/drainMidTurnQueue",
                "params": {"sessionId": sid}
            })
            send({
                "jsonrpc": "2.0",
                "id": 9001,
                "method": "session/request_permission",
                "params": {
                    "sessionId": sid,
                    "options": [{"optionId": "proceed_once", "name": "Submit", "kind": "allow_once"}],
                    "toolCall": {
                        "title": "Ask user",
                        "_meta": {
                            "qwenQuestions": [{
                                "question": "Pick target?",
                                "header": "Target",
                                "multiSelect": None,
                                "multi_select": True,
                                "options": [{"label": "Rust"}, {"label": "Android"}]
                            }]
                        }
                    }
                }
            })
        if dialect == "codex":
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "plan",
                        "entries": [{"content": "Run tests", "status": "completed"}]
                    }
                }
            })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"Hello from {dialect}"}}
            }
        })
        prompt_result = {"stopReason": "max_tokens" if dialect == "gemini" else "end_turn"}
        if dialect == "codex":
            prompt_result["usage"] = {"totalTokens": None, "inputTokens": 350, "contextWindow": None, "size": 64000}
        send({"jsonrpc": "2.0", "id": req_id, "result": prompt_result})
"#;

#[allow(clippy::too_many_lines)]
async fn run_dialect_conformance(dialect: &str) {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            DIALECT_MOCK_SCRIPT.to_owned(),
            dialect.to_owned(),
        ],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single(dialect, format!("Mock {dialect}"), agent.clone()),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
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
    let init = client.initialize().await.expect("initialize");
    assert!(init.contains(&format!("Mock-{dialect}")));

    if dialect == "gemini" {
        // Gemini CLI 0.73 has no `session/list`; listing must fail or return empty, never hang.
        let listed = client.list_sessions_parsed().await;
        let degraded = match &listed {
            Ok(v) => v.is_empty(),
            Err(_) => true,
        };
        assert!(
            degraded,
            "gemini session/list must degrade gracefully: {listed:?}"
        );
    } else {
        let sessions = client.list_sessions_parsed().await.expect("list_sessions");
        assert_eq!(sessions.len(), 1, "dialect {dialect} session list");
        assert_eq!(sessions[0].id, format!("{dialect}-s1"));
    }

    let sid = client
        .new_session("/tmp".to_owned())
        .await
        .expect("new_session");
    assert_eq!(sid, format!("{dialect}-new-1"));

    if dialect == "qwen" {
        // Loading a brand-new empty Qwen session must short-circuit locally rather than hitting -32023.
        let load_json = client
            .load_session(sid.clone(), "/tmp".to_owned())
            .await
            .expect("empty qwen session/load should short-circuit");
        assert!(load_json.contains("_redstartLiveEmpty"));
        let scoped = client
            .list_sessions_for_cwd("/tmp".to_owned())
            .await
            .expect("list_sessions_for_cwd");
        assert_eq!(scoped.len(), 1);
    }

    let _ = client
        .send_prompt(sid.clone(), "Ping".to_owned())
        .await
        .expect("send_prompt");

    // Poll until the FIFO event dispatcher delivers the final prompt completion events.
    let mut captured = Vec::new();
    for _ in 0..120 {
        captured.clone_from(&events.lock().expect("lock"));
        if captured.iter().any(|e| {
            matches!(
                e,
                RedstartEvent::AgentInitialized { name, .. } if name == &format!("Mock-{dialect}")
            )
        }) && captured.iter().any(|e| {
            matches!(
                e,
                RedstartEvent::ConfigOptionsUpdated { options, .. } if !options.is_empty() && !options[0].options.is_empty()
            )
        }) && captured.iter().any(|e| matches!(e, RedstartEvent::TurnFinished { .. }))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        !captured
            .iter()
            .any(|e| matches!(e, RedstartEvent::ProtocolError { .. })),
        "dialect {dialect} produced unexpected ProtocolError: {captured:?}"
    );
    assert!(
        captured.iter().any(|e| matches!(
            e,
            RedstartEvent::AgentInitialized { name, .. } if name == &format!("Mock-{dialect}")
        )),
        "dialect {dialect} missing AgentInitialized"
    );
    assert!(
        captured.iter().any(|e| matches!(
            e,
            RedstartEvent::ConfigOptionsUpdated { options, .. } if !options.is_empty() && !options[0].options.is_empty()
        )),
        "dialect {dialect} failed to parse configOptions / legacy models"
    );
    assert!(
        captured.iter().any(|e| matches!(
            e,
            RedstartEvent::TextDelta { text, .. } if text == &format!("Hello from {dialect}")
        )),
        "dialect {dialect} missing TextDelta"
    );
    assert!(
        captured
            .iter()
            .any(|e| matches!(e, RedstartEvent::TurnFinished { .. })),
        "dialect {dialect} missing TurnFinished"
    );

    match dialect {
        "agy" => {
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::ToolCall { tool_call_id, detail: Some(d), .. }
                    if tool_call_id == "tc-steps" && d.contains("steps:") && !d.starts_with('{')
            )));
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::ToolCall { tool_call_id, title, status, .. }
                    if tool_call_id == "tc-steps" && title.is_empty() && status == "completed"
            )));
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::SessionInfoUpdated { title, .. } if title == "Updated Title"
            )));
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::UsageUpdated {
                    used_tokens: 1200,
                    max_tokens: 128_000,
                    ..
                }
            )));
        }
        "qwen" => {
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::AvailableCommands { commands, .. } if commands.len() == 1 && commands[0].name == "/compact"
            )));
            assert!(
                !captured
                    .iter()
                    .any(|e| matches!(e, RedstartEvent::ToolCall { tool_call_id, .. } if tool_call_id == "tc-qwen-life")),
                "metadata-only tool_call_update should not emit ToolCall"
            );
            assert!(
                !captured
                    .iter()
                    .any(|e| matches!(e, RedstartEvent::ConfigOptionsUpdated { options, .. } if options.iter().any(|o| o.id == "workflow_mode"))),
                "unavailable workflow_mode option should be filtered"
            );
            assert!(
                !captured
                    .iter()
                    .any(|e| matches!(e, RedstartEvent::RawNotification { json } if json.contains("craft/drainMidTurnQueue"))),
                "craft/drainMidTurnQueue should be handled by server with -32601"
            );
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::PermissionRequest { request_id: 9001, questions, .. }
                    if questions.len() == 1 && questions[0].multi_select
            )));
            // Verify responding with structured answers succeeds cleanly.
            let mut ans = HashMap::new();
            ans.insert("0".to_owned(), "Rust, Android".to_owned());
            client
                .respond_permission_with_answers(9001, Some("proceed_once".to_owned()), ans)
                .await
                .expect("respond_permission_with_answers");
        }
        "codex" => {
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::PlanUpdate { steps, .. } if steps.len() == 1 && steps[0].status == "completed"
            )));
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::UsageUpdated {
                    used_tokens: 350,
                    max_tokens: 64_000,
                    ..
                }
            )));
        }
        "gemini" => {
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::ThoughtDelta { text, .. } if text == "Analyzing..."
            )));
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::TurnFinished { stop_reason: Some(r), .. } if r == "max_tokens"
            )));
        }
        "omp" => {
            assert!(
                agent.supports_native_steering(),
                "omp top-level _meta.steering.supported=true should enable native steering"
            );
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::AvailableCommands { commands, .. } if commands.len() == 1 && commands[0].name == "/switch"
            )));
            assert!(captured.iter().any(|e| matches!(
                e,
                RedstartEvent::SessionInfoUpdated { title, .. } if title == "OMP Session"
            )));
        }
        _ => {}
    }

    client.disconnect().await;
    agent.shutdown();
}

#[tokio::test]
async fn all_known_acp_agent_dialects_conform_end_to_end() {
    for dialect in [
        "agy", "qwen", "claude", "codex", "gemini", "opencode", "goose", "omp",
    ] {
        run_dialect_conformance(dialect).await;
    }
}
