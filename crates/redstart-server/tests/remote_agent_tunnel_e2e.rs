//! Real loopback WebSocket E2E integration tests for:
//! 1. Host A -> Host B multiplexed remote-agent tunnel (`GET /api/fleet/remote-tunnel`)
//!    with auth enforcement and reverse jailed `ws_*` MCP tool execution on Host A's repo.
//! 2. Path-traversal rejection (`../outside.txt`) across the reverse workspace tunnel.
//! 3. v2 Mid-Session Handoff (`POST /api/sessions/{id}/handoff`) preserving dirty working tree
//!    and seeding the target agent with Host A's SQLite transcript + `git diff --stat`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use redstart_server::agent::AgentHandle;
use redstart_server::agent_mcp_inject::set_local_mcp_port;
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{FleetPeerRecord, PeerSource};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::remote_agent_catalog::RemoteAgentSpec;
use redstart_server::remote_tunnel_proto::build_remote_agent_id;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;

const HOST_B_TOKEN: &str = "host-b-secret-token-0123456789abcdef";
const HOST_A_TOKEN: &str = "host-a-secret-token-0123456789abcdef";

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let dir = std::env::temp_dir().join(format!(
        "redstart-remote-e2e-{label}-{}-{hex}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Mock ACP stdio agent written in Python3 that:
/// - Handles `initialize`, `session/new`, `session/prompt`, `session/list`.
/// - On `session/new`, records the injected `redstart-remote-ws` MCP URL.
/// - On `session/prompt` containing `RUN_WS_TOOLS`, invokes `ws_read`, `ws_edit`, `ws_exec`,
///   and a disallowed `ws_read` of `../outside.txt` via real HTTP POST to Host B's loopback MCP!
const MOCK_REMOTE_ACP_PY: &str = r#"
import json, sys, urllib.request

mcp_url = None
sid_counter = 0

def call_mcp(method, params, req_id):
    body = json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params}).encode("utf-8")
    req = urllib.request.Request(mcp_url, data=body, headers={"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    req_id = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}
    if method == "initialize":
        emit({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-remote-agent", "version": "1.0.0"},
                "agentCapabilities": {"loadSession": True, "mcpCapabilities": {"http": True}}
            }
        })
    elif method == "session/new":
        sid_counter += 1
        sid = f"remote-sess-{sid_counter}"
        for srv in params.get("mcpServers") or []:
            if isinstance(srv, dict) and srv.get("name") == "redstart-remote-ws":
                mcp_url = srv.get("url")
        emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid}})
    elif method == "session/list":
        emit({"jsonrpc": "2.0", "id": req_id, "result": {"sessions": []}})
    elif method == "session/prompt":
        sid = params.get("sessionId")
        prompt_text = ""
        for blk in params.get("prompt") or []:
            if isinstance(blk, dict) and blk.get("type") == "text":
                prompt_text += blk.get("text", "")
        summary = "ACK:" + prompt_text[:80]
        if "RUN_WS_TOOLS" in prompt_text and mcp_url:
            r_read = call_mcp("tools/call", {"name": "ws_read", "arguments": {"path": "hello.txt"}}, 10)
            r_edit = call_mcp("tools/call", {"name": "ws_edit", "arguments": {
                "path": "hello.txt", "old_text": "before", "new_text": "after-from-host-b"
            }}, 11)
            r_exec = call_mcp("tools/call", {"name": "ws_exec", "arguments": {"command": "cat hello.txt"}}, 12)
            r_escape = call_mcp("tools/call", {"name": "ws_read", "arguments": {"path": "../outside.txt"}}, 13)
            summary = json.dumps({
                "read_ok": not r_read["result"]["isError"],
                "edit_ok": not r_edit["result"]["isError"],
                "exec_text": r_exec["result"]["content"][0]["text"].strip(),
                "escape_blocked": r_escape["result"]["isError"],
            })
        emit({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": summary}
                }
            }
        })
        emit({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#;

async fn spawn_test_server(router: axum::Router) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    let task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    (port, task)
}

fn init_temp_git_repo(dir: &Path) {
    let _ = std::process::Command::new("git")
        .current_dir(dir)
        .args(["init", "-q"])
        .status();
    let _ = std::process::Command::new("git")
        .current_dir(dir)
        .args(["config", "user.email", "test@redstart.local"])
        .status();
    let _ = std::process::Command::new("git")
        .current_dir(dir)
        .args(["config", "user.name", "Redstart Test"])
        .status();
    std::fs::write(dir.join("hello.txt"), "hello before world\n").expect("write hello.txt");
    let _ = std::process::Command::new("git")
        .current_dir(dir)
        .args(["add", "hello.txt"])
        .status();
    let _ = std::process::Command::new("git")
        .current_dir(dir)
        .args(["commit", "-q", "-m", "init"])
        .status();
}

#[tokio::test]
#[allow(clippy::similar_names, clippy::too_many_lines)]
async fn remote_agent_tunnel_and_mid_session_handoff_e2e() {
    let root_tmp = unique_temp_dir("workspace");
    let repo_a = root_tmp.join("repo-a");
    std::fs::create_dir_all(&repo_a).expect("create repo-a");
    std::fs::write(root_tmp.join("outside.txt"), "top secret\n").expect("write outside");
    init_temp_git_repo(&repo_a);

    let mock_script = root_tmp.join("mock_acp.py");
    std::fs::write(&mock_script, MOCK_REMOTE_ACP_PY).expect("write mock script");

    // 1. Start Host B with a local mock ACP agent.
    let host_b_db = ServerDb::open_in_memory().await.expect("host b db");
    let host_b_registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "claude".to_owned(),
            label: "Claude Code".to_owned(),
            command: "python3".to_owned(),
            args: vec!["-u".to_owned(), mock_script.to_string_lossy().into_owned()],
            cwd: Some(root_tmp.clone()),
        }],
        false,
        Some(root_tmp.clone()),
    );
    let host_b_router = build_router_with_db(
        AppState {
            registry: host_b_registry.clone(),
            token: Some(Arc::new(HOST_B_TOKEN.to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        host_b_db,
    );
    let (host_b_port, host_b_task) = spawn_test_server(host_b_router.clone()).await;
    set_local_mcp_port(host_b_port);

    // 2. Verify unauthenticated and browser-Origin (CSWSH) requests are rejected.
    let unauth_resp = host_b_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/fleet/remote-tunnel?agent=claude")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    let cswsh_resp = host_b_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/fleet/remote-tunnel?agent=claude")
                .header(header::AUTHORIZATION, format!("Bearer {HOST_B_TOKEN}"))
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .expect("cswsh req"),
        )
        .await
        .expect("cswsh resp");
    assert_eq!(cswsh_resp.status(), StatusCode::FORBIDDEN);
    // 3. Configure Host A with a local agent ("qwen") AND a remote peer agent ("claude" on Host B).
    let host_a_db = ServerDb::open_in_memory().await.expect("host a db");
    let host_a_registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "qwen".to_owned(),
            label: "Qwen Local".to_owned(),
            command: "python3".to_owned(),
            args: vec!["-u".to_owned(), mock_script.to_string_lossy().into_owned()],
            cwd: Some(repo_a.clone()),
        }],
        false,
        Some(repo_a.clone()),
    );

    let peer_b = FleetPeerRecord {
        id: "peer-host-b".to_owned(),
        name: "Host B".to_owned(),
        web_url: format!("http://127.0.0.1:{host_b_port}/ui"),
        ws_url: format!("ws://127.0.0.1:{host_b_port}/acp"),
        host_id: Some("host-b".to_owned()),
        tailnet_dns_name: None,
        token: Some(HOST_B_TOKEN.to_owned()),
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 0,
        updated_at: 0,
        source: PeerSource::Manual,
        role: Some("host".to_owned()),
        tailscale_tags: Vec::new(),
    };
    let remote_id = build_remote_agent_id("host-b", "Host B", "claude");
    host_a_registry.sync_remote_agents(vec![RemoteAgentSpec {
        id: remote_id.clone(),
        label: "Claude Code".to_owned(),
        peer: peer_b,
        remote_host_id: "host-b".to_owned(),
        remote_host_name: "Host B".to_owned(),
        remote_agent_id: "claude".to_owned(),
        self_host_id: "host-a".to_owned(),
        self_host_name: "Host A".to_owned(),
        default_cwd: repo_a.clone(),
    }]);

    let host_a_router = build_router_with_db(
        AppState {
            registry: host_a_registry.clone(),
            token: Some(Arc::new(HOST_A_TOKEN.to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        host_a_db.clone(),
    );

    // 4. Spawn remote handle on Host A, create session on repo_a, and execute reverse ws_* tools!
    let remote_handle: AgentHandle = host_a_registry
        .get_or_spawn(&remote_id)
        .expect("spawn remote handle");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while !remote_handle.is_running() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "remote tunnel handle did not become running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let create_resp = host_a_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/sessions/create")
                .header(header::AUTHORIZATION, format!("Bearer {HOST_A_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "agent_id": remote_id, "cwd": repo_a.to_string_lossy() }).to_string(),
                ))
                .expect("create req"),
        )
        .await
        .expect("create resp");
    assert_eq!(create_resp.status(), StatusCode::OK);
    let create_bytes = create_resp
        .into_body()
        .collect()
        .await
        .expect("create body")
        .to_bytes();
    let create_json: Value = serde_json::from_slice(&create_bytes).expect("create json");
    let remote_sid = create_json["session_id"]
        .as_str()
        .expect("session_id")
        .to_owned();

    let mut stdout_rx = remote_handle.subscribe();
    remote_handle
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "e2e-p1",
                "method": "session/prompt",
                "params": {
                    "sessionId": remote_sid,
                    "prompt": [{"type": "text", "text": "RUN_WS_TOOLS"}]
                }
            })
            .to_string(),
        )
        .await
        .expect("send prompt");

    let mut tool_summary: Option<Value> = None;
    let prompt_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < prompt_deadline {
        if let Ok(Ok(frame)) =
            tokio::time::timeout(Duration::from_millis(200), stdout_rx.recv()).await
            && let Ok(val) = serde_json::from_str::<Value>(&frame.line)
            && val.get("method").and_then(Value::as_str) == Some("session/update")
            && let Some(text) = val
                .get("params")
                .and_then(|p| p.get("update"))
                .and_then(|u| u.get("content"))
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            && let Ok(parsed) = serde_json::from_str::<Value>(text)
        {
            tool_summary = Some(parsed);
            break;
        }
    }
    let summary = tool_summary.expect("expected remote agent ws_* tool summary");
    assert_eq!(summary["read_ok"], json!(true));
    assert_eq!(summary["edit_ok"], json!(true));
    assert_eq!(summary["exec_text"], json!("hello after-from-host-b world"));
    assert_eq!(
        summary["escape_blocked"],
        json!(true),
        "path escape ../outside.txt must be blocked by Host A jail"
    );

    // Verify Host A's actual file on disk was edited by Host B's remote agent!
    let disk_after = std::fs::read_to_string(repo_a.join("hello.txt")).expect("read hello.txt");
    assert_eq!(disk_after, "hello after-from-host-b world\n");

    // 5. Verify v2 Mid-Session Handoff from local `qwen` -> remote `claude` on Host A's repo_a!
    host_a_db
        .upsert_meta(
            "local-qwen-sess-1",
            None,
            None,
            Some("Local Qwen Investigation"),
            Some(&repo_a.to_string_lossy()),
        )
        .await
        .expect("upsert local meta");
    host_a_db
        .record_session_agent("local-qwen-sess-1", "qwen")
        .await
        .expect("record local agent");
    host_a_db
        .insert_session_message(
            "local-qwen-sess-1",
            "user",
            "",
            "Investigate why hello.txt changed",
        )
        .await
        .expect("insert user msg");

    let handoff_resp = host_a_router
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/sessions/local-qwen-sess-1/handoff")
                .header(header::AUTHORIZATION, format!("Bearer {HOST_A_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "target_agent_id": remote_id,
                        "source_agent_id": "qwen",
                        "note": "Take over with the bigger model",
                        "auto_send": false
                    })
                    .to_string(),
                ))
                .expect("handoff req"),
        )
        .await
        .expect("handoff resp");
    assert_eq!(handoff_resp.status(), StatusCode::OK);
    let body_bytes = handoff_resp
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let handoff_json: Value = serde_json::from_slice(&body_bytes).expect("parse handoff json");
    assert_eq!(handoff_json["agent_id"], json!(remote_id));
    assert_eq!(handoff_json["remote_host_id"], json!("host-b"));
    assert_eq!(handoff_json["remote_host_name"], json!("Host B"));
    assert_eq!(
        handoff_json["handoff_parent_id"],
        json!("local-qwen-sess-1")
    );
    let seed = handoff_json["seed_prompt"].as_str().unwrap_or("");
    assert!(seed.contains("Investigate why hello.txt changed"));
    assert!(seed.contains("Take over with the bigger model"));
    assert!(seed.contains("hello.txt"));

    host_a_registry.shutdown_all();
    host_b_registry.shutdown_all();
    host_b_task.abort();
    let _ = std::fs::remove_dir_all(&root_tmp);
}
