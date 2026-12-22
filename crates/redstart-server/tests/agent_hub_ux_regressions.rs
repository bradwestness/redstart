use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::pty_registry::PtySessionRegistry;
use redstart_server::pty_routes::build_router_with_db_and_pty_registry;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_dag_store::{NewDagChild, park_parent_for_children};
use redstart_server::run_store::{create_agent_run, finish_agent_run, get_agent_run};
use redstart_server::run_types::{
    DagJoinPolicy, NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus,
};
use redstart_server::server::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const TEST_TOKEN: &str = "agent-hub-ux-reg-token";

fn mock_acp_command() -> (String, Vec<String>) {
    let script = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
  esac
done
"#;
    ("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])
}

async fn setup_app() -> (axum::Router, ServerDb, std::path::PathBuf) {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let hex = format!("{:016x}", u64::from_le_bytes(rand));
    let dir = std::env::temp_dir().join(format!(
        "redstart-agent-hub-ux-reg-{}-{hex}",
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
    body: Option<Value>,
) -> (StatusCode, String) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"));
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
async fn stale_folded_run_id_cancel_falls_through_to_newer_active_run_on_session() {
    let (app, db, dir) = setup_app().await;
    let cwd = dir.to_string_lossy().into_owned();
    db.upsert_meta(
        "sess-stale",
        None,
        None,
        Some("Rolling Session"),
        Some(&cwd),
    )
    .await
    .expect("upsert");

    let stale = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-stale".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Turn 1".to_owned()),
            prompt_text: "first".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create stale");
    finish_agent_run(db.pool(), &stale.run_id, RunStatus::Completed, "done")
        .await
        .expect("finish stale");

    let newer = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-stale".to_owned(),
            agent_id: "mock".to_owned(),
            cwd,
            worktree_path: None,
            title: Some("Turn 2".to_owned()),
            prompt_text: "second".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create newer");

    // Client clicks Cancel with the stale folded run_id from an earlier snapshot.
    let (st, body) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/cancel",
        Some(json!({
            "session_id": "sess-stale",
            "run_id": stale.run_id,
            "agent_id": "mock",
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "stale folded run_id must fall through to newer active run: {body}"
    );
    let payload: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(payload["cancelled_run"], json!(true));

    let after = get_agent_run(db.pool(), &newer.run_id)
        .await
        .expect("get newer")
        .expect("exists");
    assert_eq!(after.status, RunStatus::Cancelled);

    // Clicking Cancel again when nothing is active on sess-stale should now return 409 Conflict.
    let (st2, _) = send_req(
        &app,
        Method::POST,
        "/api/agent-hub/cancel",
        Some(json!({
            "session_id": "sess-stale",
            "run_id": stale.run_id,
            "agent_id": "mock",
        })),
    )
    .await;
    assert_eq!(st2, StatusCode::CONFLICT);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn background_pending_archived_and_multi_running_edge_cases_stay_accurate() {
    let (app, db, dir) = setup_app().await;
    let cwd = dir.to_string_lossy().into_owned();

    // 1. Background run whose session_meta ALREADY exists must remain a visible Task in filter=dag.
    db.upsert_meta("sess-bg", None, None, Some("Nightly Audit"), Some(&cwd))
        .await
        .expect("upsert bg");
    let bg_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-bg".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Nightly Audit".to_owned()),
            prompt_text: "audit".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create bg");

    // 2. Starting background run with placeholder pending-* session_id must NOT advertise jump/steer/fork.
    let pending_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "pending-42".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Booting Task".to_owned()),
            prompt_text: "boot".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create pending");

    // 3. Archived session with historical Failed interactive turn must NOT resurrect as a Task.
    db.upsert_meta("sess-arch", None, Some(true), Some("Old Chat"), Some(&cwd))
        .await
        .expect("upsert arch");
    let arch_fail = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-arch".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Old Chat".to_owned()),
            prompt_text: "old fail".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create arch fail");
    finish_agent_run(db.pool(), &arch_fail.run_id, RunStatus::Failed, "err")
        .await
        .expect("fail arch");

    // 4. Visible session with TWO simultaneous Running interactive runs keeps the older one visible.
    db.upsert_meta("sess-dual", None, None, Some("Dual Session"), Some(&cwd))
        .await
        .expect("upsert dual");
    let dual_1 = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-dual".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Turn A".to_owned()),
            prompt_text: "turn a".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("dual 1");
    let dual_2 = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-dual".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.clone(),
            worktree_path: None,
            title: Some("Turn B".to_owned()),
            prompt_text: "turn b".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("dual 2");

    let (st, body) = send_req(&app, Method::GET, "/api/agent-hub?filter=dag", None).await;
    assert_eq!(st, StatusCode::OK);
    let dag_snap: Value = serde_json::from_str(&body).expect("json");
    let dag_nodes = dag_snap["nodes"].as_array().expect("nodes");

    // Background run stays in Tasks tab even though sess-bg has session_meta.
    assert!(
        dag_nodes
            .iter()
            .any(|n| n["node_id"] == json!(format!("run:{}", bg_run.run_id))),
        "running background task must remain visible in filter=dag: {dag_nodes:?}"
    );
    // Pending placeholder session_id suppresses jump/steer/fork and emits null session_id.
    let pending_node = dag_nodes
        .iter()
        .find(|n| n["node_id"] == json!(format!("run:{}", pending_run.run_id)))
        .expect("pending node present");
    assert_eq!(pending_node["session_id"], Value::Null);
    assert_eq!(pending_node["actions"]["can_jump"], json!(false));
    assert_eq!(pending_node["actions"]["can_steer"], json!(false));
    assert_eq!(pending_node["actions"]["can_fork"], json!(false));
    assert_eq!(pending_node["actions"]["can_cancel"], json!(true));

    // Archived interactive failure must NOT resurrect as a Task.
    assert!(
        !dag_nodes
            .iter()
            .any(|n| n["node_id"] == json!(format!("run:{}", arch_fail.run_id))),
        "archived interactive failed turn must not resurrect as a Task: {dag_nodes:?}"
    );

    // One of dual_1/dual_2 is folded onto session:sess-dual; the other remains visible as a run node.
    let (st_all, body_all) = send_req(&app, Method::GET, "/api/agent-hub", None).await;
    assert_eq!(st_all, StatusCode::OK);
    let all_snap: Value = serde_json::from_str(&body_all).expect("json");
    let all_nodes = all_snap["nodes"].as_array().expect("nodes");
    let dual_session = all_nodes
        .iter()
        .find(|n| n["node_id"] == json!("session:sess-dual"))
        .expect("dual session present");
    let folded_id = dual_session["run_id"]
        .as_str()
        .expect("one run folded onto session");
    let other_id = if folded_id == dual_1.run_id {
        &dual_2.run_id
    } else {
        &dual_1.run_id
    };
    assert!(
        all_nodes
            .iter()
            .any(|n| n["node_id"] == json!(format!("run:{other_id}"))),
        "secondary concurrent Running run must remain visible and cancellable: {all_nodes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn worktree_child_keeps_actions_under_cwd_filter_and_65_completed_turns_do_not_evict_waiting_dag()
 {
    let (app, db, dir) = setup_app().await;
    let main_cwd = dir.join("repo-main");
    let wt_cwd = dir.join("repo-wt-child");
    std::fs::create_dir_all(&main_cwd).expect("mkdir main");
    std::fs::create_dir_all(&wt_cwd).expect("mkdir wt");
    let main_cwd_s = main_cwd.to_string_lossy().into_owned();
    let wt_cwd_s = wt_cwd.to_string_lossy().into_owned();

    // Seed a WaitingChildren DAG parent in main_cwd with a local worktree child in wt_cwd.
    let parent = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-parent".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: main_cwd_s.clone(),
            worktree_path: None,
            title: Some("Parent Orchestrator".to_owned()),
            prompt_text: "fan out".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create parent");
    let child = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-child-wt".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: wt_cwd_s.clone(),
            worktree_path: Some(wt_cwd_s.clone()),
            title: Some("Worktree Sub-task".to_owned()),
            prompt_text: "verify".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::Worktree,
            source: "dag_child".to_owned(),
        },
    )
    .await
    .expect("create child");
    park_parent_for_children(
        db.pool(),
        &parent.run_id,
        Some(1),
        DagJoinPolicy::All,
        None,
        None,
        &[NewDagChild {
            child_id: child.run_id.clone(),
            agent_id: "mock".to_owned(),
            role: Some("verifier".to_owned()),
            host_id: None,
            worktree_path: Some(wt_cwd_s.clone()),
            blackboard_key: None,
        }],
    )
    .await
    .expect("park parent");

    // Seed 65 newer Completed interactive turns to exceed MAX_LIST_RUNS (64).
    for i in 0..65 {
        let past = create_agent_run(
            db.pool(),
            &NewAgentRun {
                session_id: "sess-chat".to_owned(),
                agent_id: "mock".to_owned(),
                cwd: main_cwd_s.clone(),
                worktree_path: None,
                title: Some(format!("Chat {i}")),
                prompt_text: format!("msg {i}"),
                recovery_policy: RecoveryPolicy::Ask,
                isolation_mode: RunIsolationMode::None,
                source: "interactive".to_owned(),
            },
        )
        .await
        .expect("create chat");
        finish_agent_run(db.pool(), &past.run_id, RunStatus::Completed, "ok")
            .await
            .expect("finish chat");
    }

    let uri = format!("/api/agent-hub?cwd={main_cwd_s}");
    let (st, body) = send_req(&app, Method::GET, &uri, None).await;
    assert_eq!(st, StatusCode::OK);
    let snap: Value = serde_json::from_str(&body).expect("json");
    let nodes = snap["nodes"].as_array().expect("nodes");

    assert!(
        nodes
            .iter()
            .any(|n| n["node_id"] == json!(format!("run:{}", parent.run_id))),
        "WaitingChildren parent must not be evicted by 65 completed interactive turns: {nodes:?}"
    );
    let child_node = nodes
        .iter()
        .find(|n| n["node_id"] == json!(format!("run:{}", child.run_id)))
        .expect("worktree child must be included under parent's cwd filter");
    assert_eq!(child_node["session_id"], json!("sess-child-wt"));
    assert_eq!(child_node["actions"]["can_jump"], json!(true));
    assert_eq!(child_node["actions"]["can_cancel"], json!(true));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_hub_css_keeps_dialog_transparent_and_card_overflow_bounded() {
    let css = include_str!("../assets/css/13-agent-hub.css");
    assert!(
        css.contains("dialog.rs-agent-hub-dialog {\n  padding: 0;\n  border: none;\n  background: transparent;\n}"),
        "dialog.rs-agent-hub-dialog must stay transparent so Pico full-viewport overlay preserves ::backdrop"
    );
    assert!(
        css.contains("dialog.rs-agent-hub-dialog > article.rs-agent-hub-card"),
        "article.rs-agent-hub-card must own modal sizing and overflow: hidden"
    );
    assert!(
        css.contains("overflow-x: hidden;"),
        "agent hub body must suppress horizontal overflow"
    );
}
