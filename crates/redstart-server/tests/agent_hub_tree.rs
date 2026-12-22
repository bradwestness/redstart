use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::db_session_lineage::record_session_lineage;
use redstart_server::pty_registry::PtySessionRegistry;
use redstart_server::pty_routes::build_router_with_db_and_pty_registry;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_dag_store::{NewDagChild, park_parent_for_children};
use redstart_server::run_store::{
    create_agent_run, finish_agent_run, get_agent_run, mark_run_interrupted, record_run_checkpoint,
};
use redstart_server::run_types::{
    DagJoinPolicy, NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus,
};
use redstart_server::server::AppState;
use redstart_server::turn_telemetry_store::{TurnTelemetryRecord, insert_turn_telemetry};
use serde_json::{Value, json};
use tower::ServiceExt;

const TEST_TOKEN: &str = "agent-hub-test-token-1234";

fn mock_acp_command() -> (String, Vec<String>) {
    let script = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"fork-child-live"}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
  esac
done
"#;
    ("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])
}

async fn setup_hub_app() -> (axum::Router, ServerDb, std::path::PathBuf) {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let dir = std::env::temp_dir().join(format!(
        "redstart-agent-hub-test-{}-{hex}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let (cmd, args) = mock_acp_command();
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock Agent".to_owned(),
            command: cmd,
            args,
            cwd: Some(dir.clone()),
        }],
        false,
        Some(dir.clone()),
    );
    let state = AppState {
        registry,
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router =
        build_router_with_db_and_pty_registry(state, db.clone(), PtySessionRegistry::new());
    (router, db, dir)
}

async fn send_req(
    app: &axum::Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let req = if let Some(val) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .expect("req")
    } else {
        builder.body(Body::empty()).expect("req")
    };
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn agent_hub_unifies_lineage_dag_telemetry_and_supports_fork_steer_cancel() {
    let (app, db, dir) = setup_hub_app().await;
    let cwd = dir.to_string_lossy().into_owned();

    // Seed root session, forked child lineage, turn_telemetry, and a WaitingChildren DAG with 2 children.
    db.upsert_meta("sess-root", None, None, Some("Root Session"), Some(&cwd))
        .await
        .expect("upsert root");
    db.record_session_agent("sess-root", "mock")
        .await
        .expect("agent");
    db.upsert_meta("sess-fork-1", None, None, Some("Refactor Fork"), Some(&cwd))
        .await
        .expect("upsert fork");
    record_session_lineage(db.pool(), "sess-fork-1", "sess-root", "fork")
        .await
        .expect("lineage");

    insert_turn_telemetry(
        db.pool(),
        TurnTelemetryRecord {
            id: 0,
            session_id: "sess-root".to_owned(),
            turn_index: 1,
            agent_id: Some("mock".to_owned()),
            model_id: Some("claude-sonnet-4".to_owned()),
            stop_reason: Some("end_turn".to_owned()),
            started_at_ms: 1000,
            completed_at_ms: 3500,
            ttft_ms: Some(250),
            duration_ms: 2500,
            thinking_ms: 500,
            streaming_ms: 1500,
            tool_ms: 500,
            tool_count: 3,
            input_tokens: Some(1200),
            output_tokens: 800,
            thought_tokens: 100,
            cached_read_tokens: None,
            cached_write_tokens: None,
            cost_amount: None,
            cost_currency: None,
            is_estimated: false,
            active_tps_x10: Some(450),
            e2e_tps_x10: Some(320),
            sparkline_tps_x10: Vec::new(),
        },
    )
    .await
    .expect("telemetry");

    let parent_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-fork-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Audit Fanout".to_owned()),
            prompt_text: "Audit security".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "mcp".to_owned(),
        },
    )
    .await
    .expect("create parent run");
    let parent_run_id = parent_run.run_id.clone();
    park_parent_for_children(
        db.pool(),
        &parent_run_id,
        Some(1),
        DagJoinPolicy::All,
        Some(2),
        Some("dag:audit"),
        &[
            NewDagChild {
                child_id: "run-child-1".to_owned(),
                host_id: Some("gpu-box".to_owned()),
                agent_id: "claude".to_owned(),
                role: Some("security".to_owned()),
                worktree_path: None,
                blackboard_key: Some("dag:audit:1".to_owned()),
            },
            NewDagChild {
                child_id: "run-child-2".to_owned(),
                host_id: None,
                agent_id: "codex".to_owned(),
                role: Some("tests".to_owned()),
                worktree_path: None,
                blackboard_key: Some("dag:audit:2".to_owned()),
            },
        ],
    )
    .await
    .expect("park parent");

    // 1. Unauthenticated request is rejected.
    let (unauth_st, _) = send_req(&app, Method::GET, "/api/agent-hub", None, None).await;
    assert_eq!(unauth_st, StatusCode::UNAUTHORIZED);

    // 2. Authenticated GET /api/agent-hub returns unified tree with semantic rail + telemetry.
    let (st, body) = send_req(&app, Method::GET, "/api/agent-hub", Some(TEST_TOKEN), None).await;
    assert_eq!(st, StatusCode::OK);
    let snap: Value = serde_json::from_str(&body).expect("json");
    let nodes = snap["nodes"].as_array().expect("nodes array");
    assert_eq!(nodes.len(), 5);
    assert_eq!(snap["counts"]["dag_runs"], json!(3));
    assert_eq!(snap["counts"]["waiting_children"], json!(1));
    assert_eq!(snap["counts"]["forks"], json!(1));
    let root = nodes
        .iter()
        .find(|n| n["node_id"] == json!("session:sess-root"))
        .expect("root node");
    assert_eq!(root["telemetry"]["model_id"], json!("claude-sonnet-4"));
    assert_eq!(root["telemetry"]["turns"], json!(1));
    let parent_node_id = format!("run:{parent_run_id}");
    let parent_run_node = nodes
        .iter()
        .find(|n| n["node_id"] == json!(parent_node_id))
        .expect("parent run node");
    assert_eq!(parent_run_node["actions"]["can_wake_dag"], json!(true));
    assert_eq!(parent_run_node["actions"]["can_cancel"], json!(true));

    // 3. HTMX partial renders semantic SVG rail and action buttons without raw glyphs.
    let (html_st, html) = send_req(
        &app,
        Method::GET,
        "/partials/agent-hub?filter=all&session_id=sess-root",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(html_st, StatusCode::OK);
    assert!(html.contains("rs-hub-rail-svg"));
    assert!(html.contains("Resume Early"));
    assert!(html.contains("claude-sonnet-4"));

    // 4. POST /api/agent-hub/fork creates a linked fork and appears under sess-root.
    let (fork_st, fork_body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/fork",
        Some(TEST_TOKEN),
        Some(json!({ "session_id": "sess-root", "agent_id": "mock", "cwd": cwd })),
    )
    .await;
    assert_eq!(fork_st, StatusCode::OK, "fork failed: {fork_body}");
    let fork_val: Value = serde_json::from_str(&fork_body).expect("fork json");
    assert_eq!(fork_val["session_id"], json!("fork-child-live"));
    assert_eq!(fork_val["parent_session_id"], json!("sess-root"));

    // 5. POST /api/agent-hub/steer enqueues/steers a follow-up prompt.
    let (steer_st, steer_body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/steer",
        Some(TEST_TOKEN),
        Some(json!({ "session_id": "sess-root", "agent_id": "mock", "cwd": cwd, "text": "Prioritize tests" })),
    )
    .await;
    assert_eq!(steer_st, StatusCode::OK, "steer failed: {steer_body}");
    let steer_val: Value = serde_json::from_str(&steer_body).expect("steer json");
    assert_eq!(steer_val["ok"], json!(true));

    // 6. POST /api/agent-hub/cancel cancels the waiting DAG run.
    let (cancel_st, cancel_body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/cancel",
        Some(TEST_TOKEN),
        Some(json!({ "run_id": parent_run_id })),
    )
    .await;
    assert_eq!(cancel_st, StatusCode::OK, "cancel failed: {cancel_body}");
    let cancel_val: Value = serde_json::from_str(&cancel_body).expect("cancel json");
    assert_eq!(cancel_val["cancelled_run"], json!(true));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn agent_hub_cancel_running_run_preempts_session_and_respects_explicit_agent_id() {
    let (app, db, dir) = setup_hub_app().await;
    let cwd = dir.to_string_lossy().into_owned();

    // Start the mock agent by forking once so it is running in the registry.
    let (fork_st, fork_body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/fork",
        Some(TEST_TOKEN),
        Some(json!({ "session_id": "seed-sess", "agent_id": "mock", "cwd": cwd })),
    )
    .await;
    assert_eq!(fork_st, StatusCode::OK, "seed fork failed: {fork_body}");

    let running_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-running-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Active Durable Run".to_owned()),
            prompt_text: "Run checks".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create running run");
    assert_eq!(running_run.status, RunStatus::Running);

    // 1. Agent Hub advertises can_cancel = true for the Running durable run.
    let (st, snap_body) =
        send_req(&app, Method::GET, "/api/agent-hub", Some(TEST_TOKEN), None).await;
    assert_eq!(st, StatusCode::OK);
    let snap: Value = serde_json::from_str(&snap_body).expect("json");
    let run_node_id = format!("run:{}", running_run.run_id);
    let run_node = snap["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["node_id"] == json!(run_node_id))
        .expect("running run node");
    assert_eq!(run_node["actions"]["can_cancel"], json!(true));

    // 2. Cancelling a Running durable run succeeds (200 OK, not 409 Conflict) and cancels both run & session.
    let (cancel_st, cancel_body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/cancel",
        Some(TEST_TOKEN),
        Some(json!({
            "run_id": running_run.run_id,
            "session_id": "sess-running-1",
            "agent_id": "mock",
        })),
    )
    .await;
    assert_eq!(
        cancel_st,
        StatusCode::OK,
        "cancelling Running run failed: {cancel_body}"
    );
    let cancel_val: Value = serde_json::from_str(&cancel_body).expect("cancel json");
    assert_eq!(cancel_val["cancelled_run"], json!(true));
    assert_eq!(cancel_val["cancelled_session"], json!(true));

    let persisted = get_agent_run(db.pool(), &running_run.run_id)
        .await
        .expect("get run")
        .expect("run exists");
    assert_eq!(persisted.status, RunStatus::Cancelled);

    // 3. Explicit unknown/non-running agent_id must NOT fall back to the default running agent.
    let (miss_st, miss_body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/cancel",
        Some(TEST_TOKEN),
        Some(json!({
            "session_id": "sess-other",
            "agent_id": "nonexistent-agent",
        })),
    )
    .await;
    assert_eq!(miss_st, StatusCode::OK);
    let miss_val: Value = serde_json::from_str(&miss_body).expect("miss json");
    assert_eq!(miss_val["cancelled_session"], json!(false));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn agent_hub_only_advertises_can_rewind_retry_for_interrupted_runs() {
    let (app, db, dir) = setup_hub_app().await;
    let cwd = dir.to_string_lossy().into_owned();

    let failed_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-failed".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Failed Run".to_owned()),
            prompt_text: "Build".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create failed run");
    record_run_checkpoint(
        db.pool(),
        &failed_run.run_id,
        true,
        "refs/redstart/checkpoints/pre-failed",
        "deadbeef",
    )
    .await
    .expect("checkpoint failed");
    finish_agent_run(db.pool(), &failed_run.run_id, RunStatus::Failed, "boom")
        .await
        .expect("mark failed");

    let interrupted_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-interrupted".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Interrupted Run".to_owned()),
            prompt_text: "Test".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create interrupted run");
    record_run_checkpoint(
        db.pool(),
        &interrupted_run.run_id,
        true,
        "refs/redstart/checkpoints/pre-interrupted",
        "cafebabe",
    )
    .await
    .expect("checkpoint interrupted");
    mark_run_interrupted(db.pool(), &interrupted_run.run_id, "server restarted")
        .await
        .expect("mark interrupted");

    let (st, body) = send_req(&app, Method::GET, "/api/agent-hub", Some(TEST_TOKEN), None).await;
    assert_eq!(st, StatusCode::OK);
    let snap: Value = serde_json::from_str(&body).expect("json");
    let nodes = snap["nodes"].as_array().expect("nodes");

    let failed_node = nodes
        .iter()
        .find(|n| n["node_id"] == json!(format!("run:{}", failed_run.run_id)))
        .expect("failed node");
    assert_eq!(
        failed_node["actions"]["can_rewind_retry"],
        json!(false),
        "Failed runs must not advertise can_rewind_retry"
    );

    let interrupted_node = nodes
        .iter()
        .find(|n| n["node_id"] == json!(format!("run:{}", interrupted_run.run_id)))
        .expect("interrupted node");
    assert_eq!(
        interrupted_node["actions"]["can_rewind_retry"],
        json!(true),
        "Interrupted runs with pre-turn checkpoint should advertise can_rewind_retry"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn agent_hub_folds_ordinary_turns_and_deduplicates_live_session_runs() {
    let (app, db, dir) = setup_hub_app().await;
    let cwd = dir.to_string_lossy().into_owned();

    db.upsert_meta(
        "sess-rolling",
        None,
        None,
        Some("Rolling Session"),
        Some(&cwd),
    )
    .await
    .expect("upsert session");
    db.record_session_agent("sess-rolling", "mock")
        .await
        .expect("record agent");

    // Seed 3 historical Completed/Cancelled single-turn runs + 1 currently Running single-turn run.
    for (idx, status) in [
        (1, RunStatus::Completed),
        (2, RunStatus::Cancelled),
        (3, RunStatus::Completed),
    ] {
        let past = create_agent_run(
            db.pool(),
            &NewAgentRun {
                session_id: "sess-rolling".to_owned(),
                agent_id: "mock".to_owned(),
                cwd: cwd.clone(),
                worktree_path: None,
                title: Some("Rolling Session".to_owned()),
                prompt_text: format!("past turn {idx}"),
                recovery_policy: RecoveryPolicy::Ask,
                isolation_mode: RunIsolationMode::None,
                source: "interactive".to_owned(),
            },
        )
        .await
        .expect("create past run");
        finish_agent_run(db.pool(), &past.run_id, status, "done")
            .await
            .expect("finish past run");
    }

    let live_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-rolling".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Rolling Session".to_owned()),
            prompt_text: "live turn".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create live run");
    redstart_server::run_store_steps::append_run_step(
        db.pool(),
        &live_run.run_id,
        "plan_update",
        "Editing lib.rs",
        None,
        None,
    )
    .await
    .expect("update progress");

    let (st, body) = send_req(&app, Method::GET, "/api/agent-hub", Some(TEST_TOKEN), None).await;
    assert_eq!(st, StatusCode::OK);
    let snap: Value = serde_json::from_str(&body).expect("json");
    let nodes = snap["nodes"].as_array().expect("nodes");

    // Only the single Session row should appear (no duplicate Running child and no 3 historical turns).
    assert_eq!(
        nodes.len(),
        1,
        "ordinary single-turn runs must not clutter tree: {nodes:?}"
    );
    assert_eq!(snap["counts"]["active"], json!(1));
    assert_eq!(snap["counts"]["dag_runs"], json!(0));
    assert_eq!(nodes[0]["node_id"], json!("session:sess-rolling"));
    assert_eq!(nodes[0]["status"], json!("active_turn"));
    assert_eq!(nodes[0]["run_id"], json!(live_run.run_id));
    assert!(
        nodes[0]["subtitle"]
            .as_str()
            .is_some_and(|s| s.contains("Editing lib.rs")),
        "live step should fold into session subtitle: {:?}",
        nodes[0]["subtitle"]
    );
    assert_eq!(nodes[0]["actions"]["can_cancel"], json!(true));
    assert_eq!(nodes[0]["actions"]["can_steer"], json!(true));

    let _ = std::fs::remove_dir_all(&dir);
}
