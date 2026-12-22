#![allow(clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::agent::AgentHandle;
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
use redstart_server::run_waits_store::{get_durable_wait, park_run_with_wait};
use redstart_server::run_waits_types::{
    DurableHumanResponse, HumanWaitInputKind, NewDurableWait, WaitKind, WaitStatus,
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
            "redstart-waits-r1-reg-{}-{seq}",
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

async fn poll_until<F, Fut>(timeout: Duration, mut pred: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if pred().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn spawn_python_mock_agent(dir: &Path, log_file: &Path, prompt_delay_secs: f64) -> AgentHandle {
    let script = dir.join("mock_acp.py");
    let body = format!(
        r#"import json, sys, time, threading
log_path = {log_path:?}
delay = {delay}
lock = threading.Lock()
def log(obj):
    with lock:
        with open(log_path, "a") as f:
            f.write(json.dumps(obj) + "\n")
def send(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()
def handle_prompt(req_id, sid):
    time.sleep(delay)
    send({{"jsonrpc":"2.0","id":req_id,"result":{{"stopReason":"end_turn"}}}})
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    log(msg)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"protocolVersion":1,"agentCapabilities":{{"loadSession":True,"sessionCapabilities":{{"close":{{}}}}}}}}}})
    elif method == "session/new":
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"sessionId":"sess-mock-new"}}}})
    elif method == "session/load":
        send({{"jsonrpc":"2.0","id":req_id,"result":{{}}}})
    elif method == "session/close":
        send({{"jsonrpc":"2.0","id":req_id,"result":{{}}}})
    elif method == "session/prompt":
        sid = msg.get("params", {{}}).get("sessionId", "")
        threading.Thread(target=handle_prompt, args=(req_id, sid), daemon=True).start()
"#,
        log_path = log_file.to_string_lossy(),
        delay = prompt_delay_secs,
    );
    std::fs::write(&script, body).expect("write script");
    AgentHandle::spawn_with_id(
        Some("mock".to_owned()),
        "python3".to_owned(),
        vec!["-u".to_owned(), script.to_string_lossy().into_owned()],
        Some(dir.to_path_buf()),
    )
}

#[tokio::test]
async fn mcp_correlation_fails_closed_and_ambient_fallback_respects_cwd() {
    let dir = TempDir::new().expect("tempdir");
    let repo_a = dir.path().join("repo-a");
    let repo_b = dir.path().join("repo-b");
    std::fs::create_dir_all(&repo_a).expect("repo_a");
    std::fs::create_dir_all(&repo_b).expect("repo_b");

    let db = ServerDb::open(&dir.path().join("corr.db"))
        .await
        .expect("db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let ctx_tokens = McpContextTokenStore::default();
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        mock_registry(),
        tx.clone(),
        push.clone(),
    )
    .with_ctx_tokens(ctx_tokens.clone());
    let waits = DurableWaitCoordinator::spawn(
        Arc::clone(&db_cell),
        mock_registry(),
        tx.clone(),
        push,
        runs,
        Arc::new(AtomicUsize::new(0)),
        ctx_tokens,
    );

    let run_a = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-a".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: repo_a.to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Run A".to_owned()),
            prompt_text: "Work in A".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run_a");

    // 1. Correlated token referencing missing run_id MUST fail closed even if args.run_id is valid.
    let stale_ctx = McpContext {
        default_cwd: &repo_a,
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: Some(&db),
        scheduler: None,
        registry: None,
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: Some(&waits),
        correlation: Some(McpCorrelationContext {
            run_id: "run-pruned-missing".to_owned(),
            session_id: "sess-gone".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: repo_a.to_string_lossy().into_owned(),
        }),
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let call_with_spoofed_arg = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "sleep_run",
            "arguments": {
                "run_id": run_a.run_id,
                "duration_secs": 30,
                "reason": "Spoofed cross-run park"
            }
        }
    });
    let stale_resp = handle_mcp_request(&call_with_spoofed_arg, &stale_ctx)
        .await
        .expect("resp");
    assert_eq!(
        stale_resp["result"]["isError"], true,
        "missing correlated run must fail closed and never fall through to args.run_id"
    );
    assert_eq!(
        get_agent_run(db.pool(), &run_a.run_id)
            .await
            .expect("get")
            .expect("exists")
            .status,
        RunStatus::Running
    );

    // 2. Un-correlated /mcp ambient fallback must NOT cross-park repo_a from repo_b.
    let cross_cwd_ctx = McpContext {
        default_cwd: &repo_b,
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: Some(&db),
        scheduler: None,
        registry: None,
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: Some(&waits),
        correlation: None,
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let ambient_call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "sleep_run",
            "arguments": { "duration_secs": 30 }
        }
    });
    let cross_resp = handle_mcp_request(&ambient_call, &cross_cwd_ctx)
        .await
        .expect("resp");
    assert_eq!(
        cross_resp["result"]["isError"], true,
        "ambient /mcp fallback must not guess a run in a different workspace cwd"
    );

    // 3. Session-scoped correlation token unambiguously picks sess-b even with 2 runs in repo_a.
    let run_b = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-b".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: repo_a.to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Run B".to_owned()),
            prompt_text: "Work in A too".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run_b");
    let sess_b_ctx = McpContext {
        default_cwd: &repo_a,
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: Some(&db),
        scheduler: None,
        registry: None,
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: None,
        waits: Some(&waits),
        correlation: Some(McpCorrelationContext {
            run_id: String::new(),
            session_id: "sess-b".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: repo_a.to_string_lossy().into_owned(),
        }),
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let sess_b_resp = handle_mcp_request(&ambient_call, &sess_b_ctx)
        .await
        .expect("resp");
    assert_eq!(sess_b_resp["result"]["isError"], false);
    assert_eq!(
        get_agent_run(db.pool(), &run_b.run_id)
            .await
            .expect("get")
            .expect("exists")
            .status,
        RunStatus::Parked
    );
    assert_eq!(
        get_agent_run(db.pool(), &run_a.run_id)
            .await
            .expect("get")
            .expect("exists")
            .status,
        RunStatus::Running
    );
}

#[tokio::test]
async fn boot_reconciliation_completes_before_due_wait_sweep_wakes_pre_reboot_run() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("boot.db"))
        .await
        .expect("db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());

    // Create two runs strictly before coordinator boot_started_at_ms.
    let stranded_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-stranded".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Stranded".to_owned()),
            prompt_text: "Crashed before reboot".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("stranded");
    let parked_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-due-parked".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Due sleep".to_owned()),
            prompt_text: "Wake after reboot".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("parked");
    let past_ms = now_epoch_millis() - 5_000;
    let (wait, _) = park_run_with_wait(
        db.pool(),
        &parked_run.run_id,
        Some(1),
        NewDurableWait {
            kind: WaitKind::Timer,
            title: "Canary timer".to_owned(),
            prompt: "Canary timer".to_owned(),
            input_kind: None,
            options: Vec::new(),
            topic: None,
            resume_hint: None,
            wake_at_ms: Some(past_ms),
        },
    )
    .await
    .expect("park");
    // Backdate created_at so both rows are strictly <= boot_started_at_ms.
    sqlx::query("UPDATE agent_runs SET created_at = ?")
        .bind(past_ms - 10_000)
        .execute(db.pool())
        .await
        .expect("backdate");

    let log_file = dir.path().join("boot_acp.log");
    let handle = spawn_python_mock_agent(dir.path(), &log_file, 0.05);
    assert!(handle.wait_until_running(Duration::from_secs(5)).await);
    let registry = AgentRegistry::single("mock", "Mock", handle);

    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let ctx_tokens = McpContextTokenStore::default();
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push.clone(),
    )
    .with_ctx_tokens(ctx_tokens.clone());
    runs.spawn_boot_reconciliation();
    let waits = DurableWaitCoordinator::spawn(
        Arc::clone(&db_cell),
        registry,
        tx,
        push,
        runs,
        Arc::new(AtomicUsize::new(0)),
        ctx_tokens,
    );

    // Trigger immediate sweep right alongside boot reconciliation.
    let _ = waits.sweep_due_waits_now().await;

    let done = poll_until(Duration::from_secs(5), || {
        let db = db.clone();
        let stranded_id = stranded_run.run_id.clone();
        let parked_id = parked_run.run_id.clone();
        async move {
            let s = get_agent_run(db.pool(), &stranded_id)
                .await
                .ok()
                .flatten()
                .map(|r| r.status);
            let p = get_agent_run(db.pool(), &parked_id)
                .await
                .ok()
                .flatten()
                .map(|r| r.status);
            s == Some(RunStatus::Interrupted) && p == Some(RunStatus::Completed)
        }
    })
    .await;
    assert!(
        done,
        "stranded run must become interrupted while due pre-reboot parked run wakes and completes"
    );
    assert_eq!(
        get_durable_wait(db.pool(), &wait.wait_id)
            .await
            .expect("get wait")
            .expect("exists")
            .status,
        WaitStatus::Resolved
    );
}

#[tokio::test]
async fn early_wake_waits_for_yielding_turn_and_yield_safeguard_never_cancels_woken_turn() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("early_wake.db"))
        .await
        .expect("db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let log_file = dir.path().join("early_wake.log");
    // Prompt takes 350ms so:
    // - Turn 1 is still active when the human responds immediately after park_run.
    // - Turn 2 is still active when yield_grace (150ms) would have fired if unfenced.
    let handle = spawn_python_mock_agent(dir.path(), &log_file, 0.35);
    assert!(handle.wait_until_running(Duration::from_secs(5)).await);
    let registry = AgentRegistry::single("mock", "Mock", handle.clone());

    let (tx, _rx) = broadcast::channel::<String>(32);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let ctx_tokens = McpContextTokenStore::default();
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push.clone(),
    )
    .with_ctx_tokens(ctx_tokens.clone());
    let waits = DurableWaitCoordinator::spawn_with_yield_grace(
        Arc::clone(&db_cell),
        registry,
        tx,
        push,
        runs,
        Arc::new(AtomicUsize::new(1)),
        ctx_tokens,
        Duration::from_millis(150),
    );

    // Initialize the mock agent and start Turn 1 on sess-fast-1.
    handle
        .send_line(
            r#"{"jsonrpc":"2.0","id":"init-1","method":"initialize","params":{"protocolVersion":1}}"#
                .to_owned(),
        )
        .await
        .expect("init");
    assert!(
        poll_until(Duration::from_secs(3), || {
            let h = handle.clone();
            async move { h.supports_session_close() }
        })
        .await
    );
    handle
        .send_line(
            r#"{"jsonrpc":"2.0","id":"p-turn-1","method":"session/prompt","params":{"sessionId":"sess-fast-1","prompt":[{"type":"text","text":"turn 1"}]}}"#
                .to_owned(),
        )
        .await
        .expect("turn 1");
    assert!(
        poll_until(Duration::from_secs(3), || {
            let h = handle.clone();
            async move { h.has_active_turn("sess-fast-1") }
        })
        .await,
        "Turn 1 must be active before parking"
    );

    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-fast-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Fast wake".to_owned()),
            prompt_text: "Park and wake fast".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run");

    let (wait, _) = waits
        .park_run(
            &run.run_id,
            Some(1),
            NewDurableWait {
                kind: WaitKind::Human,
                title: "Approve now".to_owned(),
                prompt: "Proceed?".to_owned(),
                input_kind: Some(HumanWaitInputKind::Confirm),
                options: Vec::new(),
                topic: None,
                resume_hint: None,
                wake_at_ms: None,
            },
        )
        .await
        .expect("park");

    // Respond immediately while Turn 1 is STILL winding down!
    let _ = waits
        .respond_human_wait(
            &wait.wait_id,
            DurableHumanResponse {
                approved: Some(true),
                text: None,
                selected_option: None,
            },
        )
        .await
        .expect("respond");

    // Woken Turn 2 must wait for Turn 1 to finish, execute, and reach Completed (not Interrupted or Cancelled).
    let completed = poll_until(Duration::from_secs(6), || {
        let db = db.clone();
        let rid = run.run_id.clone();
        async move {
            get_agent_run(db.pool(), &rid)
                .await
                .ok()
                .flatten()
                .is_some_and(|r| r.status == RunStatus::Completed)
        }
    })
    .await;
    let final_run = get_agent_run(db.pool(), &run.run_id)
        .await
        .expect("get")
        .expect("exists");
    let log_text = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(
        completed,
        "expected Completed after fast wake, got {final_run:?}\nlog:\n{log_text}"
    );
    assert!(
        !log_text.contains("\"session/cancel\""),
        "yield safeguard must not send unsolicited session/cancel to woken turn; log:\n{log_text}"
    );
}

#[tokio::test]
async fn hibernation_evicts_kept_interactive_session_when_no_clients_connected() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("hibernate.db"))
        .await
        .expect("db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let log_file = dir.path().join("hibernate.log");
    let handle = spawn_python_mock_agent(dir.path(), &log_file, 0.05);
    assert!(handle.wait_until_running(Duration::from_secs(5)).await);

    handle
        .send_line(
            r#"{"jsonrpc":"2.0","id":"init-hib","method":"initialize","params":{"protocolVersion":1}}"#
                .to_owned(),
        )
        .await
        .expect("init");
    assert!(
        poll_until(Duration::from_secs(3), || {
            let h = handle.clone();
            async move { h.supports_session_close() }
        })
        .await
    );

    let registry = AgentRegistry::single("mock", "Mock", handle.clone());
    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let ctx_tokens = McpContextTokenStore::default();
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push.clone(),
    )
    .with_ctx_tokens(ctx_tokens.clone());

    // Load sess-kept-1 in the mock agent and mark it as the interactive `keep` session.
    let mut rx = handle.subscribe();
    handle
        .send_line(
            r#"{"jsonrpc":"2.0","id":"load-hib","method":"session/load","params":{"sessionId":"sess-kept-1","cwd":"/tmp","mcpServers":[]}}"#
                .to_owned(),
        )
        .await
        .expect("load");
    let loaded = tokio::time::timeout(Duration::from_secs(3), async {
        while let Ok(frame) = rx.recv().await {
            if frame.line.contains("\"load-hib\"") {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(loaded, "session/load response must arrive");
    let open_guard = handle.begin_session_open("sess-kept-1");
    handle.finish_session_open(open_guard, true, None);

    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-kept-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Kept interactive sleep".to_owned()),
            prompt_text: "Sleep while user disconnects".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run");

    // With 0 connected clients, parking a kept interactive session must hibernate via session/close.
    let waits_no_clients = DurableWaitCoordinator::spawn_with_yield_grace(
        Arc::clone(&db_cell),
        registry,
        tx,
        push,
        runs,
        Arc::new(AtomicUsize::new(0)),
        ctx_tokens,
        Duration::from_millis(50),
    );
    let (wait, _) = waits_no_clients
        .park_run(
            &run.run_id,
            Some(1),
            NewDurableWait {
                kind: WaitKind::Timer,
                title: "Overnight sleep".to_owned(),
                prompt: "Overnight sleep".to_owned(),
                input_kind: None,
                options: Vec::new(),
                topic: None,
                resume_hint: None,
                wake_at_ms: Some(now_epoch_millis() + 3_600_000),
            },
        )
        .await
        .expect("park");

    let hibernated = poll_until(Duration::from_secs(5), || {
        let db = db.clone();
        let wid = wait.wait_id.clone();
        async move {
            get_durable_wait(db.pool(), &wid)
                .await
                .ok()
                .flatten()
                .is_some_and(|w| w.hibernated)
        }
    })
    .await;
    assert!(
        hibernated,
        "kept interactive session must hibernate and set hibernated=1 when no clients are connected"
    );
    let log_text = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(
        log_text.contains("\"session/close\"") && log_text.contains("\"sess-kept-1\""),
        "expected session/close RPC for sess-kept-1 on hibernation; log:\n{log_text}"
    );
}

#[tokio::test]
async fn rehydration_handoff_preserves_newest_events_under_budget() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("handoff.db"))
        .await
        .expect("db");

    // Insert 16 ~380-byte messages (> 6 KB total, exceeding the 4 KB handoff budget).
    for i in 0..16 {
        let padding = "x".repeat(340);
        db.insert_session_message(
            "sess-budget",
            if i % 2 == 0 { "user" } else { "agent" },
            "",
            &format!("marker-msg-{i:02} {padding}"),
        )
        .await
        .expect("insert msg");
    }

    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-budget".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Long session".to_owned()),
            prompt_text: "Do long task".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run");
    let (wait, _) = park_run_with_wait(
        db.pool(),
        &run.run_id,
        Some(1),
        NewDurableWait {
            kind: WaitKind::Timer,
            title: "Sleep".to_owned(),
            prompt: "Sleep".to_owned(),
            input_kind: None,
            options: Vec::new(),
            topic: None,
            resume_hint: None,
            wake_at_ms: Some(now_epoch_millis() + 60_000),
        },
    )
    .await
    .expect("park");

    let handoff = build_wake_prompt(&db, &run, "sess-budget", &wait, false).await;
    assert!(
        handoff.contains("marker-msg-15"),
        "newest event must be preserved in handoff"
    );
    assert!(
        handoff.contains("marker-msg-14"),
        "recent events must be preserved in handoff"
    );
    assert!(
        !handoff.contains("marker-msg-00"),
        "oldest events should be dropped when exceeding 4 KB budget"
    );
    let pos14 = handoff.find("marker-msg-14").expect("pos14");
    let pos15 = handoff.find("marker-msg-15").expect("pos15");
    assert!(
        pos14 < pos15,
        "retained events must remain ordered oldest to newest"
    );
}

#[tokio::test]
async fn fleet_inbox_renders_and_resolves_parked_waits_over_json_and_htmx() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("fleet_waits.db"))
        .await
        .expect("db");
    let router = test_router(db.clone(), Some("tok-fleet-wait"));
    tokio::time::sleep(Duration::from_millis(5)).await;

    let run_human = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-fw-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Approve prod rollout".to_owned()),
            prompt_text: "Roll out release".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run_human");
    let (human_wait, _) = park_run_with_wait(
        db.pool(),
        &run_human.run_id,
        Some(1),
        NewDurableWait {
            kind: WaitKind::Human,
            title: "Approve rollout".to_owned(),
            prompt: "Deploy to prod?".to_owned(),
            input_kind: Some(HumanWaitInputKind::Confirm),
            options: Vec::new(),
            topic: None,
            resume_hint: None,
            wake_at_ms: Some(now_epoch_millis() + 600_000),
        },
    )
    .await
    .expect("park human");

    let run_timer = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-fw-2".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Canary sleep".to_owned()),
            prompt_text: "Check canary".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run_timer");
    let (timer_wait, _) = park_run_with_wait(
        db.pool(),
        &run_timer.run_id,
        Some(1),
        NewDurableWait {
            kind: WaitKind::Timer,
            title: "Wait 10m for canary".to_owned(),
            prompt: "Wait 10m for canary".to_owned(),
            input_kind: None,
            options: Vec::new(),
            topic: None,
            resume_hint: None,
            wake_at_ms: Some(now_epoch_millis() + 600_000),
        },
    )
    .await
    .expect("park timer");

    // 1. GET /partials/fleet/inbox renders inline actions & countdowns for both parked waits.
    let inbox_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/partials/fleet/inbox")
                .header(header::AUTHORIZATION, "Bearer tok-fleet-wait")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(inbox_resp.status(), StatusCode::OK);
    let html = String::from_utf8(
        axum::body::to_bytes(inbox_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes")
            .to_vec(),
    )
    .expect("utf8");
    assert!(html.contains("/partials/fleet/inbox/wait"));
    assert!(html.contains("Approve"));
    assert!(html.contains("Decline"));
    assert!(html.contains("Wake now"));
    assert!(html.contains("wakes in "));

    // 2. Discover local host_id via GET /api/fleet/inbox.
    let api_inbox_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/fleet/inbox")
                .header(header::AUTHORIZATION, "Bearer tok-fleet-wait")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    let api_inbox: Value = serde_json::from_slice(
        &axum::body::to_bytes(api_inbox_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes"),
    )
    .expect("json");
    let self_host_id = api_inbox["items"][0]["host_id"]
        .as_str()
        .expect("host_id")
        .to_owned();

    // 3. Cancel timer wait via POST /api/fleet/inbox/wait.
    let cancel_json = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/fleet/inbox/wait")
                .header(header::AUTHORIZATION, "Bearer tok-fleet-wait")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "host_id": self_host_id,
                        "wait_id": timer_wait.wait_id,
                        "action": "cancel"
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(cancel_json.status(), StatusCode::OK);
    assert_eq!(
        get_durable_wait(db.pool(), &timer_wait.wait_id)
            .await
            .expect("get")
            .expect("exists")
            .status,
        WaitStatus::Cancelled
    );

    // 4. Approve human wait via HTMX POST /partials/fleet/inbox/wait.
    let form_body = format!(
        "host_id={self_host_id}&wait_id={}&action=respond&approved=true",
        human_wait.wait_id
    );
    let approve_htmx = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/partials/fleet/inbox/wait")
                .header(header::AUTHORIZATION, "Bearer tok-fleet-wait")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(form_body))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(approve_htmx.status(), StatusCode::OK);
    assert_eq!(
        get_durable_wait(db.pool(), &human_wait.wait_id)
            .await
            .expect("get")
            .expect("exists")
            .status,
        WaitStatus::Resolved
    );
}

#[tokio::test]
async fn woken_run_completion_demotes_ctx_token_for_followup_turns_and_close_revokes_it() {
    redstart_server::agent_mcp_inject::set_local_mcp_port(19458);
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("followup_ctx.db"))
        .await
        .expect("db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let log_file = dir.path().join("followup_ctx.log");
    let handle = spawn_python_mock_agent(dir.path(), &log_file, 0.05);
    assert!(handle.wait_until_running(Duration::from_secs(5)).await);

    let ctx_tokens = McpContextTokenStore::default();
    handle.attach_ctx_tokens("mock".to_owned(), ctx_tokens.clone());

    let registry = AgentRegistry::single("mock", "Mock", handle.clone());
    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let runs = DurableRunCoordinator::new(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push.clone(),
    )
    .with_ctx_tokens(ctx_tokens.clone());
    let waits = DurableWaitCoordinator::spawn_with_yield_grace(
        Arc::clone(&db_cell),
        registry.clone(),
        tx.clone(),
        push,
        runs.clone(),
        Arc::new(AtomicUsize::new(1)),
        ctx_tokens.clone(),
        Duration::from_millis(50),
    );

    // 1. Create an interactive run on sess-followup-1, park it, and wake it.
    let first_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-followup-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Interactive wake".to_owned()),
            prompt_text: "Initial prompt".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("first_run");
    let (first_wait, _) = waits
        .park_run(
            &first_run.run_id,
            Some(1),
            NewDurableWait {
                kind: WaitKind::Human,
                title: "Confirm".to_owned(),
                prompt: "Proceed?".to_owned(),
                input_kind: Some(HumanWaitInputKind::Confirm),
                options: Vec::new(),
                topic: None,
                resume_hint: None,
                wake_at_ms: Some(now_epoch_millis() + 600_000),
            },
        )
        .await
        .expect("park");

    waits
        .respond_human_wait(
            &first_wait.wait_id,
            DurableHumanResponse {
                approved: Some(true),
                text: None,
                selected_option: None,
            },
        )
        .await
        .expect("respond");

    // 2. Wait for woken Turn 1 to finish (finish_run -> release_run_binding).
    let completed = poll_until(Duration::from_secs(6), || {
        let db = db.clone();
        let rid = first_run.run_id.clone();
        async move {
            get_agent_run(db.pool(), &rid)
                .await
                .ok()
                .flatten()
                .is_some_and(|r| r.status == RunStatus::Completed)
        }
    })
    .await;
    assert!(completed, "woken first_run must complete");

    // 3. Extract the /mcp/ctx/<tok> URL injected into the woken session/load call.
    let log_text = std::fs::read_to_string(&log_file).expect("read log");
    let injected_tok = log_text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v.get("method").and_then(Value::as_str) == Some("session/load"))
        .filter_map(|v| {
            v["params"]["mcpServers"]
                .as_array()?
                .iter()
                .find(|s| s["name"] == "redstart-server")
                .and_then(|s| s["url"].as_str())
                .and_then(|u| u.rsplit("/mcp/ctx/").next())
                .map(ToOwned::to_owned)
        })
        .next_back()
        .expect("injected /mcp/ctx/<tok> in woken session/load");

    // 4. Token MUST remain valid as a session-scoped token (run_id cleared) after finish_run!
    let demoted_ok = poll_until(Duration::from_secs(3), || {
        let store = ctx_tokens.clone();
        let tok = injected_tok.clone();
        async move { store.resolve(&tok).is_some_and(|c| c.run_id.is_empty()) }
    })
    .await;
    assert!(
        demoted_ok,
        "token must demote to empty run_id after finish_run"
    );
    let demoted = ctx_tokens
        .resolve(&injected_tok)
        .expect("token must remain valid after finish_run for follow-up turns");
    assert_eq!(demoted.run_id, "");
    assert_eq!(demoted.session_id, "sess-followup-1");

    // 5. While idle (no running run on sess-followup-1), wait tools still fail closed.
    let idle_ctx = McpContext {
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
        correlation: Some(demoted),
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let idle_resp = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "sleep_run", "arguments": { "duration_secs": 30 } }
        }),
        &idle_ctx,
    )
    .await
    .expect("resp");
    assert_eq!(idle_resp["result"]["isError"], true);

    // 6. On follow-up Turn 2 in the open session (no new session/load), the same token succeeds!
    let followup_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-followup-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Follow-up turn".to_owned()),
            prompt_text: "Second interactive prompt".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("followup_run");
    let turn2_resp = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "sleep_run", "arguments": { "duration_secs": 60, "reason": "Turn 2 sleep" } }
        }),
        &idle_ctx,
    )
    .await
    .expect("resp");
    assert_ne!(
        turn2_resp["result"]["isError"], true,
        "follow-up turn MCP wait tool must succeed with demoted session token: {turn2_resp}"
    );
    assert_eq!(
        get_agent_run(db.pool(), &followup_run.run_id)
            .await
            .expect("get")
            .expect("exists")
            .status,
        RunStatus::Parked
    );

    // 7. Evicting the session via session/close revokes the session-scoped token cleanly.
    handle
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "close-followup-1",
                "method": "session/close",
                "params": { "sessionId": "sess-followup-1" }
            })
            .to_string(),
        )
        .await
        .expect("close");
    assert!(
        ctx_tokens.resolve(&injected_tok).is_none(),
        "session/close must revoke the evicted session's correlation token"
    );

    handle.shutdown();
}
