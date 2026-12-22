use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::db::ServerDb;
use redstart_server::db_attention::now_epoch_millis;
use redstart_server::mcp::{McpContext, handle_mcp_request};
use redstart_server::mcp_context_tokens::{McpContextTokenStore, McpCorrelationContext};
use redstart_server::push_dispatch::PushDispatcher;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_coord::DurableRunCoordinator;
use redstart_server::run_rehydrate::build_wake_prompt;
use redstart_server::run_store::{
    NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, create_agent_run, get_agent_run,
};
use redstart_server::run_waits::DurableWaitCoordinator;
use redstart_server::run_waits_store::{
    claim_wait_for_wake, get_durable_wait, mark_wait_hibernated, park_run_with_wait,
};
use redstart_server::run_waits_types::{
    HumanWaitInputKind, NewDurableWait, WaitKind, WaitStatus, WaitWakePayload,
};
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
            "redstart-durable-waits-test-{}-{seq}",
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

#[tokio::test]
async fn parked_wait_survives_boot_reconciliation_and_prevents_double_wake() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("waits.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());

    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-park-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Deploy prod".to_owned()),
            prompt_text: "Deploy release after confirmation".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create run");

    let (wait, parked_run) = park_run_with_wait(
        db.pool(),
        &run.run_id,
        Some(1),
        NewDurableWait {
            kind: WaitKind::Human,
            title: "Approve production deploy".to_owned(),
            prompt: "Deploy v0.4.0 to production?".to_owned(),
            input_kind: Some(HumanWaitInputKind::Confirm),
            options: Vec::new(),
            topic: None,
            resume_hint: Some("Run deploy script if approved.".to_owned()),
            wake_at_ms: None,
        },
    )
    .await
    .expect("park run");
    assert_eq!(parked_run.status, RunStatus::Parked);
    assert_eq!(wait.status, WaitStatus::Pending);

    // Simulated server reboot reconciliation must leave parked runs intact.
    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let coord = DurableRunCoordinator::new(Arc::clone(&db_cell), mock_registry(), tx, push);
    let stranded = coord
        .reconcile_interrupted_runs(None, "Server restarted")
        .await;
    assert!(
        stranded.is_empty(),
        "parked run must not be marked interrupted"
    );

    let still_parked = get_agent_run(db.pool(), &run.run_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(still_parked.status, RunStatus::Parked);

    // Mark hibernated and verify persistence.
    assert!(
        mark_wait_hibernated(db.pool(), &wait.wait_id, &run.run_id)
            .await
            .expect("hibernate")
    );
    let hib = get_durable_wait(db.pool(), &wait.wait_id)
        .await
        .expect("get wait")
        .expect("wait exists");
    assert!(hib.hibernated);

    // Atomic double-wake guard: first claim succeeds, second fails cleanly.
    let first = claim_wait_for_wake(
        db.pool(),
        &wait.wait_id,
        WaitStatus::Resolved,
        Some(r#"{"source":"human","approved":true}"#),
        "Human approved",
    )
    .await
    .expect("first claim")
    .expect("claimed");
    assert_eq!(first.0.status, WaitStatus::Resolved);
    assert_eq!(first.1.status, RunStatus::Running);
    assert_eq!(first.1.attempt_count, 2);

    let second = claim_wait_for_wake(
        db.pool(),
        &wait.wait_id,
        WaitStatus::Expired,
        None,
        "Timed out",
    )
    .await;
    assert!(
        second.is_err(),
        "second concurrent wake claim must be rejected"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn mcp_park_and_yield_tools_inbox_webhooks_and_htmx_cancel() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("mcp_waits.db"))
        .await
        .expect("open db");
    let router = test_router(db.clone(), Some("tok-phase2"));
    // Ensure created runs have created_at strictly after router boot_cutoff_ms.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let run_human = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-human-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Schema approval".to_owned()),
            prompt_text: "Ask before dropping column".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run_human");
    let run_event = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-event-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Wait for CI".to_owned()),
            prompt_text: "Wait for CI webhook".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run_event");

    // Invalid correlation token is rejected with 401.
    let bad_ctx_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp/ctx/deadbeef")
                .header(header::AUTHORIZATION, "Bearer tok-phase2")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bad_ctx_resp.status(), StatusCode::UNAUTHORIZED);

    // Call wait_for_human via explicit run_id fallback over POST /mcp.
    let call_human = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {
            "name": "wait_for_human",
            "arguments": {
                "run_id": run_human.run_id,
                "title": "Confirm DB migration",
                "prompt": "Apply destructive migration to staging?",
                "input_kind": "choice",
                "options": ["Staging", "Skip"]
            }
        }
    });
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::AUTHORIZATION, "Bearer tok-phase2")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&call_human).expect("json")))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    assert_eq!(body["result"]["isError"], false);
    let tool_json: Value =
        serde_json::from_str(body["result"]["content"][0]["text"].as_str().expect("text"))
            .expect("tool json");
    assert_eq!(tool_json["status"], "parked");
    let human_wait_id = tool_json["wait_id"].as_str().expect("wait_id").to_owned();

    // Call wait_for_event for topic `ci/pr-42`.
    let call_event = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {
            "name": "wait_for_event",
            "arguments": {
                "run_id": run_event.run_id,
                "topic": "ci/pr-42",
                "reason": "Waiting for GitHub Actions"
            }
        }
    });
    let ev_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::AUTHORIZATION, "Bearer tok-phase2")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&call_event).expect("json")))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ev_resp.status(), StatusCode::OK);

    // GET /api/attention surfaces both parked waits and counts only the human wait as waiting_human.
    let attn_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/attention")
                .header(header::AUTHORIZATION, "Bearer tok-phase2")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(attn_resp.status(), StatusCode::OK);
    let attn: Value = serde_json::from_slice(
        &axum::body::to_bytes(attn_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    assert_eq!(attn["counts"]["parked_waits"], 2);
    assert_eq!(attn["counts"]["waiting_human"], 1);

    // Webhook without auth is rejected; authenticated webhook wakes `ci/pr-42`.
    let unauth_hook = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/runs/events/ci/pr-42")
                .body(Body::from(r#"{"passed":true}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth_hook.status(), StatusCode::UNAUTHORIZED);

    let hook = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/runs/events/ci/pr-42")
                .header(header::AUTHORIZATION, "Bearer tok-phase2")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"passed":true}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(hook.status(), StatusCode::OK);
    let hook_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(hook.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    assert_eq!(hook_json["woken_count"], 1);
    assert_eq!(hook_json["run_ids"][0], run_event.run_id);

    // Cancel the human wait via HTMX partial route.
    let cancel_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/partials/attention/wait/{human_wait_id}/cancel"))
                .header(header::AUTHORIZATION, "Bearer tok-phase2")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("active_session=other"))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    let html = String::from_utf8(
        axum::body::to_bytes(cancel_resp.into_body(), 1024 * 1024)
            .await
            .expect("html")
            .to_vec(),
    )
    .expect("utf8");
    assert!(html.contains("Parked run cancelled."));
    assert!(html.contains("data-waiting-human=\"0\""));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn rehydration_handoff_and_correlation_and_timer_sweep() {
    let dir = TempDir::new().expect("tempdir");
    // Init tiny git repo so git diff summary works during handoff synthesis.
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@redstart.local"][..],
        &["config", "user.name", "Redstart Test"][..],
    ] {
        let st = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(args)
            .status()
            .expect("git");
        assert!(st.success());
    }
    std::fs::write(dir.path().join("README.md"), "v1\n").expect("write");
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["add", "."])
            .status()
            .expect("add")
            .success()
    );
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["commit", "-q", "-m", "init"])
            .status()
            .expect("commit")
            .success()
    );
    std::fs::write(dir.path().join("README.md"), "v2-wip\n").expect("dirty");

    let db = ServerDb::open(&dir.path().join("rehydrate.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());

    db.insert_session_message("sess-hib-1", "user", "", "Refactor deployment pipeline")
        .await
        .expect("user msg");
    db.upsert_plan_event(
        "sess-hib-1",
        &json!({
            "entries": [
                { "content": "Run integration tests", "status": "completed" },
                { "content": "Wait for human approval", "status": "in_progress" }
            ]
        })
        .to_string(),
    )
    .await
    .expect("plan");

    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-hib-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Deploy".to_owned()),
            prompt_text: "Refactor deployment pipeline".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run");

    // Park via MCP correlation context without passing run_id in arguments!
    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        mock_registry(),
        tx.clone(),
        push.clone(),
    );
    let ctx_tokens = McpContextTokenStore::default();
    let waits = DurableWaitCoordinator::spawn(
        Arc::clone(&db_cell),
        mock_registry(),
        tx.clone(),
        push,
        runs,
        Arc::new(AtomicUsize::new(0)),
        ctx_tokens.clone(),
    );

    let corr = McpCorrelationContext {
        run_id: run.run_id.clone(),
        session_id: run.session_id.clone(),
        agent_id: run.agent_id.clone(),
        cwd: run.cwd.clone(),
    };
    let mcp_ctx = McpContext {
        default_cwd: dir.path(),
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: Some(&db),
        scheduler: None,
        registry: None,
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: Some(&waits),
        correlation: Some(corr),
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let sleep_call = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": {
            "name": "sleep_run",
            "arguments": {
                "duration_secs": 10,
                "reason": "Waiting for canary bake",
                "resume_hint": "Check error rate after bake."
            }
        }
    });
    let sleep_resp = handle_mcp_request(&sleep_call, &mcp_ctx)
        .await
        .expect("resp");
    assert_eq!(sleep_resp["result"]["isError"], false);
    let sleep_data: Value = serde_json::from_str(
        sleep_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("json");
    let wait_id = sleep_data["wait_id"].as_str().expect("wait_id");

    // Before backdating, the future timer must remain pending.
    let pending_wait = get_durable_wait(db.pool(), wait_id)
        .await
        .expect("get pending")
        .expect("pending exists");
    assert_eq!(pending_wait.status, WaitStatus::Pending);

    // Force wake_at_ms into the past and verify the timer sweeper wakes it.
    // Note: park_run() notifies the background sweeper loop, which may race with
    // sweep_due_waits_now() right after the UPDATE commits; either sweep wins the
    // atomic SQLite claim exactly once, so assert <= 1 manual claim plus the
    // persisted Resolved + source == "timer" state.
    let past = now_epoch_millis() - 5000;
    sqlx::query("UPDATE durable_waits SET wake_at_ms = ? WHERE wait_id = ?")
        .bind(past)
        .bind(wait_id)
        .execute(db.pool())
        .await
        .expect("backdate");
    let manual_woken = waits.sweep_due_waits_now().await;
    assert!(manual_woken <= 1);

    let mut resolved_wait = get_durable_wait(db.pool(), wait_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(resolved_wait.status, WaitStatus::Resolved);
    let timer_payload: WaitWakePayload = serde_json::from_str(
        resolved_wait
            .resolved_payload_json
            .as_deref()
            .expect("timer wake payload"),
    )
    .expect("parse timer payload");
    assert_eq!(timer_payload.source, "timer");
    resolved_wait.resolved_payload_json = Some(
        serde_json::to_string(&WaitWakePayload {
            source: "human".to_owned(),
            approved: Some(true),
            text: Some("Ship it!".to_owned()),
            selected_option: None,
            event_topic: None,
            event_payload: None,
        })
        .expect("json"),
    );

    // Loaded-existing wake prompt stays concise (no SQLite handoff dump).
    let concise = build_wake_prompt(&db, &run, "sess-hib-1", &resolved_wait, true).await;
    assert!(concise.contains("APPROVED"));
    assert!(concise.contains("Ship it!"));
    assert!(concise.contains("Check error rate after bake."));
    assert!(!concise.contains("[Session Rehydration Handoff]"));

    // Fallback handoff prompt (when agent lacks loadSession) includes events, plan, and git diff.
    let handoff = build_wake_prompt(&db, &run, "sess-hib-1", &resolved_wait, false).await;
    assert!(handoff.contains("[Session Rehydration Handoff]"));
    assert!(handoff.contains("Wait for human approval"));
    assert!(handoff.contains("Refactor deployment pipeline"));
    assert!(handoff.contains("Working tree diff since turn start:"));
}
