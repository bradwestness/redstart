use super::*;
use crate::agent::AgentHandle;
use crate::db::ServerDb;
use crate::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use crate::host_identity::generate_host_id;
use crate::mcp::handle_mcp_request;
use crate::push_dispatch::PushDispatcher;
use crate::registry::{AgentRegistry, AgentSpec};
use crate::run_coord::DurableRunCoordinator;
use crate::run_store::list_agent_runs;
use crate::run_waits::DurableWaitCoordinator;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use tokio::sync::{OnceCell, broadcast};

#[cfg(unix)]
fn test_registry_with_script(script: &str) -> AgentRegistry {
    let handle = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    AgentRegistry::single("mock", "Mock", handle)
}

#[cfg(unix)]
#[tokio::test]
async fn delegate_prompt_rejects_active_session_and_wait_false_commits_prompt_first() {
    let script = r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"sessionId":"sess-bg-1"}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      sleep 0.25
      printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn"}}\n' "$id"
      ;;
  esac
done"#;
    let registry = test_registry_with_script(script);
    let (tx, _rx) = broadcast::channel(8);
    let cwd = std::env::temp_dir();
    let ctx = McpContext {
        default_cwd: &cwd,
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: None,
        scheduler: None,
        registry: Some(&registry),
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: None,
        correlation: None,
        mesh: None,
        lsp: None,
        vdisplay: None,
    };

    // Start async delegated turn: prompt must already be in flight on return.
    let started_json = handle_delegate_prompt(
        &json!({"agent_id": "mock", "prompt": "do work", "wait": false}),
        &cwd,
        &ctx,
    )
    .await
    .expect("async delegate start");
    let parsed: Value = serde_json::from_str(&started_json).expect("json");
    assert_eq!(parsed["status"], "started");
    let sid = parsed["session_id"].as_str().expect("sid");
    assert!(
        registry.default_agent().has_active_turn(sid),
        "wait=false must have active turn recorded before returning started"
    );

    // Delegating to that same active session must be rejected immediately (no deadlock!).
    let err = handle_delegate_prompt(
        &json!({"agent_id": "mock", "session_id": sid, "prompt": "re-enter", "wait": true}),
        &cwd,
        &ctx,
    )
    .await
    .expect_err("must reject busy session");
    assert!(err.contains("busy"), "got: {err}");

    // Wait for background turn to finish cleanly before shutting down.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while registry.default_agent().has_active_turn(sid) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for background turn"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    registry.shutdown_all();
}

#[cfg(unix)]
#[tokio::test]
async fn delegate_prompt_rejects_when_sync_semaphore_is_saturated() {
    let script = "cat >/dev/null";
    let registry = test_registry_with_script(script);
    let (tx, _rx) = broadcast::channel(8);
    let cwd = std::env::temp_dir();
    let ctx = McpContext {
        default_cwd: &cwd,
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: None,
        scheduler: None,
        registry: Some(&registry),
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: None,
        correlation: None,
        mesh: None,
        lsp: None,
        vdisplay: None,
    };

    let mut held = Vec::new();
    while let Ok(p) = Arc::clone(&SYNC_DELEGATE_SEMAPHORE).try_acquire_owned() {
        held.push(p);
    }
    let err = handle_delegate_prompt(
        &json!({"agent_id": "mock", "prompt": "blocked", "wait": true}),
        &cwd,
        &ctx,
    )
    .await
    .expect_err("must reject when sync semaphore saturated");
    assert!(err.contains("too many concurrent synchronous delegated prompts"));
    drop(held);
    registry.shutdown_all();
}

type CapturedMcpLog = Arc<Mutex<Vec<(Option<String>, Value)>>>;

struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", generate_host_id()));
        std::fs::create_dir_all(&path).expect("create tempdir");
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn spawn_mock_peer_mcp() -> (
    std::net::SocketAddr,
    CapturedMcpLog,
    tokio::task::JoinHandle<()>,
) {
    let captured: CapturedMcpLog = Arc::new(Mutex::new(Vec::new()));
    let app =
        Router::new()
            .route(
                "/mcp",
                post(
                    |State(log): State<CapturedMcpLog>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        let hop = headers
                            .get("x-redstart-fleet-hop")
                            .and_then(|v| v.to_str().ok())
                            .map(ToOwned::to_owned);
                        log.lock().unwrap().push((hop, body));
                        let tool_text = json!({
                            "status": "started",
                            "durable": true,
                            "run_id": "run-remote-gpu-1",
                            "agent_id": "codex",
                            "cwd": "/remote/gpu-repo"
                        })
                        .to_string();
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "result": {
                                "content": [{ "type": "text", "text": tool_text }],
                                "isError": false
                            }
                        }))
                    },
                ),
            )
            .with_state(Arc::clone(&captured));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock peer");
    let peer_addr = listener.local_addr().expect("peer addr");
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (peer_addr, captured, server_task)
}

async fn register_gpu_box_peer(db: &ServerDb, peer_addr: std::net::SocketAddr) {
    upsert_fleet_peer(
        db.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-gpu".to_owned()),
            pairing_uri: None,
            name: Some("gpu-box".to_owned()),
            url: Some(format!("http://{peer_addr}")),
            token: Some("tok-gpu".to_owned()),
            clear_token: false,
            host_id: Some("gpu-box-id".to_owned()),
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("register gpu-box peer");
}

#[tokio::test]
async fn durable_fire_and_forget_delegate_prompt_forwards_to_remote_host() {
    let (peer_addr, captured, server_task) = spawn_mock_peer_mcp().await;
    let dir = TestDir::new("redstart-delegate-host");
    let db = ServerDb::open(&dir.0.join("delegate_host.db"))
        .await
        .expect("open db");
    register_gpu_box_peer(&db, peer_addr).await;

    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), "cat >/dev/null".to_owned()],
            cwd: Some(dir.0.clone()),
        }],
        false,
        Some(dir.0.clone()),
    );
    let (tx, _rx) = broadcast::channel(8);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push.clone(),
    );
    let waits = DurableWaitCoordinator::spawn(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push,
        runs,
        Arc::new(AtomicUsize::new(0)),
        crate::mcp_context_tokens::McpContextTokenStore::default(),
    );
    let ctx = McpContext {
        default_cwd: &dir.0,
        running_agents: vec![],
        phone_action_tx: &tx,
        db: Some(&db),
        scheduler: None,
        registry: Some(&registry),
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: Some(&waits),
        correlation: None,
        mesh: None,
        lsp: None,
        vdisplay: None,
    };

    // 1. Top-level MCP call_tool forwards durable + wait_for_child=false to remote host.
    let mcp_resp = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {
                "name": "delegate_prompt",
                "arguments": {
                    "prompt": "train eval",
                    "agent_id": "codex",
                    "host": "gpu-box",
                    "durable": true,
                    "wait_for_child": false
                }
            }
        }),
        &ctx,
    )
    .await
    .expect("mcp response");
    assert_eq!(mcp_resp["result"]["isError"], false);
    let parsed: Value =
        serde_json::from_str(mcp_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("json");
    assert_eq!(parsed["run_id"], "run-remote-gpu-1");
    assert_eq!(parsed["cwd"], "/remote/gpu-repo");

    // 2. Direct handle_delegate_prompt caller also forwards remote host when wait_for_child=false.
    let direct_text = handle_delegate_prompt(
        &json!({
            "prompt": "train eval direct",
            "agent_id": "codex",
            "host": "gpu-box",
            "durable": true,
            "wait_for_child": false
        }),
        &dir.0,
        &ctx,
    )
    .await
    .expect("direct forward");
    assert_eq!(
        serde_json::from_str::<Value>(&direct_text).unwrap()["run_id"],
        "run-remote-gpu-1"
    );

    assert_forwarded_fire_and_forget_calls(&captured);
    assert_unknown_and_dag_wait_behavior(&dir.0, &ctx, &captured, &db).await;

    registry.shutdown_all();
    server_task.abort();
}

fn assert_forwarded_fire_and_forget_calls(captured: &CapturedMcpLog) {
    let log = captured.lock().unwrap();
    assert_eq!(log.len(), 2, "both MCP and direct calls must hit peer /mcp");
    for (hop, payload) in log.iter() {
        assert_eq!(hop.as_deref(), Some("1"));
        assert_eq!(payload["params"]["name"], "delegate_prompt");
        assert_eq!(payload["params"]["arguments"]["durable"], true);
        assert_eq!(payload["params"]["arguments"]["wait_for_child"], false);
        assert!(
            payload["params"]["arguments"].get("host").is_none(),
            "forwarded arguments must strip host"
        );
    }
}

async fn assert_unknown_and_dag_wait_behavior(
    cwd: &Path,
    ctx: &McpContext<'_>,
    captured: &CapturedMcpLog,
    db: &ServerDb,
) {
    // 3. Unknown remote host must error cleanly instead of falling back to a local run.
    let unknown_err = handle_delegate_prompt(
        &json!({
            "prompt": "should fail",
            "host": "unknown-box",
            "durable": true,
            "wait_for_child": false
        }),
        cwd,
        ctx,
    )
    .await
    .expect_err("unknown host must fail");
    assert!(
        unknown_err.contains("unknown fleet host"),
        "got: {unknown_err}"
    );

    // 4. wait_for_child=true (default) still skips top-level forwarding so local parent DAG
    //    orchestration runs locally without hitting the remote peer's /mcp.
    let dag_resp = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 43,
            "method": "tools/call",
            "params": {
                "name": "delegate_prompt",
                "arguments": {
                    "prompt": "child dag task",
                    "host": "gpu-box",
                    "durable": true
                }
            }
        }),
        ctx,
    )
    .await
    .expect("mcp response");
    assert_eq!(dag_resp["result"]["isError"], true);
    assert_eq!(
        captured.lock().unwrap().len(),
        2,
        "durable wait_for_child=true must not top-level forward to peer /mcp"
    );

    let local_runs = list_agent_runs(db.pool(), None, None, 50)
        .await
        .expect("list local runs");
    assert!(
        local_runs.is_empty(),
        "remote fire-and-forget durable delegate must not start a local run: {local_runs:?}"
    );
}
