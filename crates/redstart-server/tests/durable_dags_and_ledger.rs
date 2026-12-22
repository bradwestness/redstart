use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::post;
use redstart_server::db::ServerDb;
use redstart_server::mcp::{McpContext, handle_mcp_request};
use redstart_server::mcp_context_tokens::McpCorrelationContext;
use redstart_server::mcp_hub_ledger::{
    LedgerClaimOutcome, canonical_json_sha256, claim_or_replay_tool_call,
    extract_tool_call_ledger_key, finalize_tool_ledger_entry, list_mcp_tool_ledger,
};
use redstart_server::mcp_hub_store::{UpsertMcpHubServerRequest, upsert_mcp_hub_server};
use redstart_server::push_dispatch::PushDispatcher;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_coord::DurableRunCoordinator;
use redstart_server::run_dag::build_dag_wake_prompt;
use redstart_server::run_dag_store::{
    MAX_DAG_DEPTH, NewDagChild, check_dag_depth, list_dag_children, park_parent_for_children,
    record_child_settlement_and_check_join, set_run_parent,
};
use redstart_server::run_store::{
    NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, create_agent_run, get_agent_run,
};
use redstart_server::run_types::DagJoinPolicy;
use redstart_server::run_waits::DurableWaitCoordinator;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast};
use tower::ServiceExt;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "redstart-durable-dags-test-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mock_registry() -> AgentRegistry {
    AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    )
}

fn test_router(db: ServerDb, token: Option<&str>) -> Router {
    let state = AppState {
        registry: mock_registry(),
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    build_router_with_db(state, db)
}

async fn new_run(db: &ServerDb, sid: &str, cwd: &Path, title: &str) -> String {
    create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: sid.to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some(title.to_owned()),
            prompt_text: format!("task {title}"),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create run")
    .run_id
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn dag_all_quorum_fail_fast_and_depth_limit() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("dag.db"))
        .await
        .expect("open db");

    // 1. Policy = All: waits until every child settles.
    let parent_all = new_run(&db, "s-all", dir.path(), "Parent All").await;
    let parked = park_parent_for_children(
        db.pool(),
        &parent_all,
        Some(1),
        DagJoinPolicy::All,
        None,
        Some("review-1"),
        &[
            NewDagChild {
                child_id: "run-c1".to_owned(),
                host_id: Some("local".to_owned()),
                agent_id: "claude".to_owned(),
                role: Some("security".to_owned()),
                worktree_path: None,
                blackboard_key: Some("review-1/sec".to_owned()),
            },
            NewDagChild {
                child_id: "run-c2".to_owned(),
                host_id: Some("gpu-box".to_owned()),
                agent_id: "codex".to_owned(),
                role: Some("perf".to_owned()),
                worktree_path: None,
                blackboard_key: Some("review-1/perf".to_owned()),
            },
        ],
    )
    .await
    .expect("park all");
    assert_eq!(parked.status, RunStatus::WaitingChildren);

    let first = record_child_settlement_and_check_join(
        db.pool(),
        "run-c1",
        RunStatus::Completed,
        Some("Security clean"),
        Some("No findings"),
        None,
    )
    .await
    .expect("settle c1");
    assert!(first.is_none(), "policy=all must wait for c2");

    let second = record_child_settlement_and_check_join(
        db.pool(),
        "run-c2",
        RunStatus::Completed,
        Some("Perf clean"),
        Some("O(N) verified"),
        None,
    )
    .await
    .expect("settle c2")
    .expect("parent should join now");
    assert_eq!(second.0.status, RunStatus::Running);
    assert_eq!(second.0.attempt_count, 2);
    assert_eq!(second.1.len(), 2);
    assert_eq!(second.2.as_deref(), Some("review-1"));

    // 2. Policy = Quorum(2 of 3) fail-fast when 2 fail (quorum impossible).
    let parent_q = new_run(&db, "s-q", dir.path(), "Parent Quorum").await;
    park_parent_for_children(
        db.pool(),
        &parent_q,
        Some(1),
        DagJoinPolicy::Quorum,
        Some(2),
        None,
        &[
            NewDagChild {
                child_id: "run-q1".to_owned(),
                host_id: None,
                agent_id: "mock".to_owned(),
                role: None,
                worktree_path: None,
                blackboard_key: None,
            },
            NewDagChild {
                child_id: "run-q2".to_owned(),
                host_id: None,
                agent_id: "mock".to_owned(),
                role: None,
                worktree_path: None,
                blackboard_key: None,
            },
            NewDagChild {
                child_id: "run-q3".to_owned(),
                host_id: None,
                agent_id: "mock".to_owned(),
                role: None,
                worktree_path: None,
                blackboard_key: None,
            },
        ],
    )
    .await
    .expect("park quorum");

    assert!(
        record_child_settlement_and_check_join(
            db.pool(),
            "run-q1",
            RunStatus::Failed,
            Some("timeout"),
            None,
            None,
        )
        .await
        .expect("q1")
        .is_none()
    );
    let fail_fast = record_child_settlement_and_check_join(
        db.pool(),
        "run-q2",
        RunStatus::Failed,
        Some("crash"),
        None,
        None,
    )
    .await
    .expect("q2")
    .expect("quorum=2 of 3 must fail-fast once 2 children fail");
    assert_eq!(fail_fast.0.status, RunStatus::Running);

    // 3. Depth guard rejects chains at MAX_DAG_DEPTH.
    let mut chain: Vec<String> = Vec::new();
    for i in 0..=MAX_DAG_DEPTH {
        let rid = new_run(&db, &format!("s-d-{i}"), dir.path(), &format!("D{i}")).await;
        if let Some(prev) = chain.last() {
            set_run_parent(db.pool(), &rid, prev.as_str())
                .await
                .expect("link parent");
        }
        chain.push(rid);
    }
    let deepest = chain.last().expect("deepest");
    assert!(
        check_dag_depth(db.pool(), deepest.as_str()).await.is_err(),
        "depth >= MAX_DAG_DEPTH must be rejected"
    );
}

#[cfg(unix)]
#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn durable_ask_council_auto_wakes_parent_with_blackboard_artifacts() {
    let dir = TempDir::new().expect("tempdir");
    let wake_log = dir.path().join("wakes.log");
    let script = format!(
        r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","error":{{"code":-32601,"message":"not supported"}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-dag-child"}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' "$line" >> "{}"
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"sess-dag-child","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"CHILD_VERDICT_OK"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"stopReason":"end_turn"}}}}\n' "$id"
      ;;
  esac
done"#,
        wake_log.display()
    );

    let db = ServerDb::open(&dir.path().join("dag-e2e.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), script],
            cwd: Some(dir.path().to_path_buf()),
        }],
        false,
        Some(dir.path().to_path_buf()),
    );
    let (tx, _rx) = broadcast::channel(16);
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
        redstart_server::mcp_context_tokens::McpContextTokenStore::default(),
    );

    let parent_id = new_run(&db, "sess-parent-1", dir.path(), "Architecture Review").await;
    let ctx = McpContext {
        default_cwd: dir.path(),
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: Some(&db),
        scheduler: None,
        registry: Some(&registry),
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: Some(&waits),
        correlation: Some(McpCorrelationContext {
            run_id: parent_id.clone(),
            session_id: "sess-parent-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
        }),
        mesh: None,
        lsp: None,
        vdisplay: None,
    };

    // Post a shared_blackboard artifact under the prefix before joining.
    let bb_req = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "shared_blackboard",
            "arguments": {
                "action": "post", "board": "dag-board", "key": "dag-board/notes",
                "author": "reviewer", "content": "BLACKBOARD_ARTIFACT_42"
            }
        }
    });
    let _ = handle_mcp_request(&bb_req, &ctx).await;

    // Fan out durable ask_council child.
    let council_req = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {
            "name": "ask_council",
            "arguments": {
                "prompt": "Audit this patch",
                "members": [{ "agent_id": "mock", "role": "auditor" }],
                "durable": true,
                "blackboard_prefix": "dag-board"
            }
        }
    });
    let resp = handle_mcp_request(&council_req, &ctx)
        .await
        .expect("council resp");
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("council json text");
    let parsed: Value = serde_json::from_str(text).expect("parse fanout json");
    assert_eq!(parsed["status"], "waiting_children");
    assert_eq!(parsed["parent_run_id"], parent_id);

    // Wait for child to finish and parent wake prompt to be dispatched & complete.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(log) = std::fs::read_to_string(&wake_log)
            && log.contains("Redstart Durable DAG Joined")
            && log.contains("CHILD_VERDICT_OK")
            && log.contains("BLACKBOARD_ARTIFACT_42")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for parent DAG wake prompt"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let children = list_dag_children(db.pool(), &parent_id)
        .await
        .expect("children");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].status, "completed");

    let sample_parent = get_agent_run(db.pool(), &parent_id)
        .await
        .expect("get parent")
        .expect("exists");
    let wake_preview = build_dag_wake_prompt(
        &db,
        &sample_parent,
        "sess-parent-1",
        &children,
        Some("dag-board"),
        true,
    )
    .await;
    assert!(wake_preview.contains("BLACKBOARD_ARTIFACT_42"));
    registry.shutdown_all();
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn dag_inbox_surfacing_remote_callback_and_cancel() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("dag-routes.db"))
        .await
        .expect("open db");
    let app = test_router(db.clone(), Some("dag-secret"));
    // Complete one-time boot reconciliation before parking live post-boot remote children.
    let _ = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/runs/dag/child-settled")
                .header(header::AUTHORIZATION, "Bearer dag-secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "child_id": "run-boot-barrier", "status": "completed" }).to_string(),
                ))
                .expect("barrier req"),
        )
        .await
        .expect("barrier resp");

    let parent_id = new_run(&db, "s-inbox", dir.path(), "Multi-Agent Audit").await;
    park_parent_for_children(
        db.pool(),
        &parent_id,
        Some(1),
        DagJoinPolicy::All,
        None,
        None,
        &[
            NewDagChild {
                child_id: "run-rem-1".to_owned(),
                host_id: Some("peer-a".to_owned()),
                agent_id: "claude".to_owned(),
                role: Some("sec".to_owned()),
                worktree_path: None,
                blackboard_key: None,
            },
            NewDagChild {
                child_id: "run-rem-2".to_owned(),
                host_id: Some("peer-b".to_owned()),
                agent_id: "codex".to_owned(),
                role: Some("perf".to_owned()),
                worktree_path: None,
                blackboard_key: None,
            },
        ],
    )
    .await
    .expect("park");

    // Remote callback settles 1 of 2 children.
    let cb = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/runs/dag/child-settled")
                .header(header::AUTHORIZATION, "Bearer dag-secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "child_id": "run-rem-1",
                        "status": "completed",
                        "summary": "Peer A clean",
                        "reply_excerpt": "All checks green"
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("cb resp");
    assert_eq!(cb.status(), StatusCode::OK);
    let cb_bytes = axum::body::to_bytes(cb.into_body(), 16 * 1024)
        .await
        .expect("bytes");
    let cb_json: Value = serde_json::from_slice(&cb_bytes).expect("json");
    assert_eq!(cb_json["parent_woken"], false);

    // /api/attention & /partials/attention surface "Waiting on sub-agents" + "1/2 sub-agents settled".
    let att = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/attention")
                .header(header::AUTHORIZATION, "Bearer dag-secret")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("att");
    assert_eq!(att.status(), StatusCode::OK);
    let att_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(att.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let item = &att_json["items"][0];
    assert_eq!(item["kind"], "parked_wait");
    assert_eq!(item["parked_wait"]["wait_kind"], "children");
    assert_eq!(item["parked_wait"]["topic"], "1/2 sub-agents settled");

    let html_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/partials/attention")
                .header(header::AUTHORIZATION, "Bearer dag-secret")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("html");
    assert_eq!(html_resp.status(), StatusCode::OK);
    let html_body = String::from_utf8(
        axum::body::to_bytes(html_resp.into_body(), 128 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html_body.contains("Waiting on sub-agents"));
    assert!(html_body.contains("1/2 sub-agents settled"));

    // Unified wait cancel (`dag-<run_id>`) cancels parent and remaining child cleanly.
    let cancel = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/runs/waits/dag-{parent_id}/cancel"))
                .header(header::AUTHORIZATION, "Bearer dag-secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .expect("req"),
        )
        .await
        .expect("cancel");
    assert_eq!(cancel.status(), StatusCode::OK);
    let after = get_agent_run(db.pool(), &parent_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(after.status, RunStatus::Cancelled);
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn mcp_hub_proxy_idempotency_ledger_replays_once_and_rejects_mismatch() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let upstream = Router::new().route(
        "/mcp",
        post(move |body: axum::body::Bytes| {
            let hits_srv = Arc::clone(&hits_srv);
            async move {
                let n = hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let id = req.get("id").cloned().unwrap_or(json!(1));
                axum::Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": format!("mutated-once-{n}") }],
                        "isError": false
                    }
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream).await;
    });

    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("ledger.db"))
        .await
        .expect("open db");
    let saved = upsert_mcp_hub_server(
        db.pool(),
        &UpsertMcpHubServerRequest {
            id: Some("linear-mock".to_owned()),
            name: "Linear Mock".to_owned(),
            catalog_id: None,
            transport: "http".to_owned(),
            endpoint_url: Some(format!("http://{addr}/mcp")),
            stdio_command: None,
            stdio_args: Vec::new(),
            auth_mode: "none".to_owned(),
            bearer_token: None,
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: None,
            clear_credentials: false,
            enabled: Some(true),
            attach_default: None,
            share_with_fleet: Some(false),
            tool_allowlist: None,
            require_approval: None,
        },
    )
    .await
    .expect("upsert server");

    let app = test_router(db.clone(), Some("ledger-secret"));
    let call_body_1 = json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "tools/call",
        "params": {
            "name": "create_issue",
            "arguments": { "title": "Fix race", "priority": 1 }
        }
    });
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/mcp-proxy/{}", saved.id))
                .header(header::HOST, "127.0.0.1:9443")
                .header("x-idempotency-key", "idem-create-1")
                .header("x-redstart-run-id", "run-test-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(call_body_1.to_string()))
                .expect("req1"),
        )
        .await
        .expect("resp1");
    assert_eq!(r1.status(), StatusCode::OK);
    assert!(r1.headers().get("x-redstart-idempotency-replay").is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Retry with same idempotency key & reordered JSON args + new JSON-RPC id=202 -> replayed!
    let call_body_2 = json!({
        "jsonrpc": "2.0",
        "id": 202,
        "method": "tools/call",
        "params": {
            "name": "create_issue",
            "arguments": { "priority": 1, "title": "Fix race" }
        }
    });
    let r2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/mcp-proxy/{}", saved.id))
                .header(header::HOST, "127.0.0.1:9443")
                .header("x-idempotency-key", "idem-create-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(call_body_2.to_string()))
                .expect("req2"),
        )
        .await
        .expect("resp2");
    assert_eq!(r2.status(), StatusCode::OK);
    assert_eq!(
        r2.headers()
            .get("x-redstart-idempotency-replay")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "upstream must not be called twice"
    );
    let r2_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(r2.into_body(), 16 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(r2_json["id"], 202);
    assert_eq!(r2_json["result"]["content"][0]["text"], "mutated-once-1");

    // Reusing same key with different arguments -> args_mismatch error, upstream still hit once.
    let call_body_3 = json!({
        "jsonrpc": "2.0",
        "id": 303,
        "method": "tools/call",
        "params": {
            "name": "create_issue",
            "arguments": { "title": "Different issue", "priority": 2 }
        }
    });
    let r3 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/mcp-proxy/{}", saved.id))
                .header(header::HOST, "127.0.0.1:9443")
                .header("x-idempotency-key", "idem-create-1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(call_body_3.to_string()))
                .expect("req3"),
        )
        .await
        .expect("resp3");
    assert_eq!(
        r3.headers()
            .get("x-redstart-idempotency-conflict")
            .and_then(|v| v.to_str().ok()),
        Some("args_mismatch")
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Audit endpoint returns the ledger entry with replay_count == 1.
    let audit = app
        .oneshot(
            Request::builder()
                .uri("/api/mcp-hub/ledger?run_id=run-test-1")
                .header(header::AUTHORIZATION, "Bearer ledger-secret")
                .body(Body::empty())
                .expect("audit req"),
        )
        .await
        .expect("audit resp");
    assert_eq!(audit.status(), StatusCode::OK);
    let audit_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(audit.into_body(), 32 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(audit_json["entries"][0]["replay_count"], 1);
    assert_eq!(audit_json["entries"][0]["status"], "succeeded");

    // Unit-check in_flight conflict and canonical hash determinism.
    assert_eq!(
        canonical_json_sha256(&json!({"a": 1, "b": 2})),
        canonical_json_sha256(&json!({"b": 2, "a": 1}))
    );
    let mut hdrs = HeaderMap::new();
    hdrs.insert("x-idempotency-key", "inflight-k1".parse().unwrap());
    let key = extract_tool_call_ledger_key(&saved.id, &hdrs, &call_body_1).expect("key");
    let claim_token = match claim_or_replay_tool_call(db.pool(), &key).await.unwrap() {
        LedgerClaimOutcome::Proceed { claim_token } => claim_token,
        other => panic!("expected Proceed, got {other:?}"),
    };
    assert!(matches!(
        claim_or_replay_tool_call(db.pool(), &key).await.unwrap(),
        LedgerClaimOutcome::InFlight
    ));
    assert!(
        finalize_tool_ledger_entry(
            db.pool(),
            &key.idempotency_key,
            &claim_token,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap()
    );
    let entries = list_mcp_tool_ledger(db.pool(), Some(&saved.id), None, 10)
        .await
        .unwrap();
    assert!(entries.len() >= 2);

    srv_handle.abort();
}
