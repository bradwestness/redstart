use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::db::ServerDb;
use redstart_server::db_maintenance::{RetentionPolicy, run_db_maintenance};
use redstart_server::indexer::spawn_indexer_with_runtime;
use redstart_server::push_dispatch::PushDispatcher;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_checkpoints::{capture_hidden_checkpoint, rewind_to_checkpoint};
use redstart_server::run_coord::{DurableRunCoordinator, RunActionError, StartDurableRunRequest};
use redstart_server::run_store::{
    NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, create_agent_run, finish_agent_run,
    finish_agent_run_for_attempt, get_agent_run, list_agent_runs, list_checkpoint_pruning_context,
    list_run_steps, mark_run_interrupted, mark_run_interrupted_for_attempt,
    mark_session_runs_interrupted, record_run_checkpoint, transition_interrupted_run,
    update_run_diff_summary,
};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::json;
use tokio::sync::{OnceCell, broadcast};
use tower::ServiceExt;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "redstart-durable-r1-reg-{}-{seq}",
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

fn run_git_sync(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Redstart Test")
        .env("GIT_AUTHOR_EMAIL", "test@redstart.local")
        .env("GIT_COMMITTER_NAME", "Redstart Test")
        .env("GIT_COMMITTER_EMAIL", "test@redstart.local")
        .output()
        .expect("git command executes");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_temp_git_repo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    run_git_sync(dir.path(), &["init", "-q"]);
    std::fs::write(dir.path().join("app.txt"), "v1\n").expect("write app.txt");
    std::fs::write(dir.path().join("replace_me"), "original-file\n").expect("write replace_me");
    std::fs::write(dir.path().join("empty_conflict"), "original-empty\n")
        .expect("write empty_conflict");
    std::fs::create_dir_all(dir.path().join("packages/api")).expect("mkdir api");
    std::fs::write(dir.path().join("packages/api/lib.rs"), "pub fn a() {}\n").expect("write api");
    run_git_sync(dir.path(), &["add", "."]);
    run_git_sync(dir.path(), &["commit", "-q", "-m", "initial"]);
    dir
}

fn make_coord(db: ServerDb, registry: AgentRegistry) -> DurableRunCoordinator {
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db);
    let (tx, _rx) = broadcast::channel::<String>(32);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    DurableRunCoordinator::new(db_cell, registry, tx, push)
}

#[tokio::test]
async fn single_run_failure_does_not_clobber_healthy_sibling_run_on_same_agent() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("iso.db"))
        .await
        .expect("open db");
    let run_healthy = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-healthy".to_owned(),
            agent_id: "claude".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Healthy turn".to_owned()),
            prompt_text: "Keep running".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create healthy");
    let run_failing = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-failing".to_owned(),
            agent_id: "claude".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Failing rewind".to_owned()),
            prompt_text: "Will fail".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create failing");
    record_run_checkpoint(
        db.pool(),
        &run_failing.run_id,
        true,
        &format!("refs/redstart/checkpoints/{}/missing", run_failing.run_id),
        "deadbeef",
    )
    .await
    .expect("record fake checkpoint");
    let marked = mark_run_interrupted(db.pool(), &run_failing.run_id, "Crashed")
        .await
        .expect("mark failing")
        .expect("marked");
    assert_eq!(marked.run_id, run_failing.run_id);

    // Healthy sibling must still be Running.
    let sibling = get_agent_run(db.pool(), &run_healthy.run_id)
        .await
        .expect("get healthy")
        .expect("exists");
    assert_eq!(sibling.status, RunStatus::Running);

    // Triggering rewind_and_retry_run against the non-git dir fails rewind_to_checkpoint,
    // which must ONLY interrupt `run_failing` and leave `run_healthy` untouched.
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "claude".to_owned(),
            label: "Claude".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let coord = make_coord(db.clone(), registry);
    let err = coord.rewind_and_retry_run(&run_failing.run_id).await;
    assert!(err.is_err());

    let sibling_after = get_agent_run(db.pool(), &run_healthy.run_id)
        .await
        .expect("get healthy")
        .expect("exists");
    assert_eq!(sibling_after.status, RunStatus::Running);
    let failed_after = get_agent_run(db.pool(), &run_failing.run_id)
        .await
        .expect("get failing")
        .expect("exists");
    assert_eq!(failed_after.status, RunStatus::Interrupted);
}

#[tokio::test]
async fn boot_reconciliation_does_not_sweep_post_startup_runs() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("boot.db"))
        .await
        .expect("open db");

    // Pre-boot stranded run persisted before coordinator startup.
    let pre_boot = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-pre-boot".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Pre-boot".to_owned()),
            prompt_text: "Before restart".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create pre-boot");

    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        Some(dir.path().to_path_buf()),
    );
    let coord = make_coord(db.clone(), registry);
    coord.spawn_boot_reconciliation();

    // Immediately start a post-boot turn in the exact same millisecond.
    coord
        .on_turn_started(&db, "sess-post-boot", Some("mock"), "Fresh turn")
        .await;

    let pre_after = get_agent_run(db.pool(), &pre_boot.run_id)
        .await
        .expect("get pre")
        .expect("exists");
    assert_eq!(pre_after.status, RunStatus::Interrupted);

    let post_runs =
        redstart_server::run_store::list_agent_runs(db.pool(), None, Some("sess-post-boot"), 4)
            .await
            .expect("list post");
    assert_eq!(post_runs.len(), 1);
    assert_eq!(post_runs[0].status, RunStatus::Running);
    // Also verifies RUN-CWD-FALLBACK-04: resolved default_cwd instead of ".".
    assert_eq!(post_runs[0].cwd, dir.path().to_string_lossy());
}

#[tokio::test]
async fn rewind_blocks_when_active_turn_is_in_parent_repo_root() {
    let repo = init_temp_git_repo();
    let api_dir = repo.path().join("packages/api");
    let cp = capture_hidden_checkpoint(&api_dir, "run-parent-guard", "pre")
        .await
        .expect("capture")
        .expect("checkpoint");

    let db = ServerDb::open(&repo.path().join(".git/test-parent.db"))
        .await
        .expect("open db");
    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-subdir".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: api_dir.to_string_lossy().into_owned(),
            worktree_path: None,
            title: None,
            prompt_text: "Edit api".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create");
    record_run_checkpoint(
        db.pool(),
        &run.run_id,
        true,
        &cp.checkpoint_ref,
        &cp.commit_sha,
    )
    .await
    .expect("record ckpt");
    mark_run_interrupted(db.pool(), &run.run_id, "crashed")
        .await
        .expect("mark interrupted");

    // Simulate an active turn whose session_meta.cwd is the parent repo root.
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), "sleep 30".to_owned()],
            cwd: Some(repo.path().to_path_buf()),
        }],
        false,
        Some(repo.path().to_path_buf()),
    );
    let handle = registry.default_agent();
    assert!(handle.wait_until_running(Duration::from_secs(3)).await);
    let _active_guard = handle
        .try_begin_dispatch_reservation("sess-parent-active")
        .expect("reserve active turn");
    db.upsert_meta(
        "sess-parent-active",
        None,
        Some(false),
        Some("Parent turn"),
        Some(&repo.path().to_string_lossy()),
    )
    .await
    .expect("upsert meta");

    let coord = make_coord(db.clone(), registry.clone());
    let err = coord
        .rewind_and_retry_run(&run.run_id)
        .await
        .expect_err("rewind must be blocked by active turn in parent repo root");
    assert!(
        matches!(err, RunActionError::Conflict(_)),
        "expected Conflict, got {err:?}"
    );
    registry.shutdown_all();
}

#[tokio::test]
async fn rewind_clears_file_replaced_by_directory_and_empty_blocking_dir() {
    let repo = init_temp_git_repo();
    let root = repo.path();
    let cp = capture_hidden_checkpoint(root, "run-dir-conflict", "pre")
        .await
        .expect("capture")
        .expect("checkpoint");

    // Replace files with directories (one containing nested files, one empty nested dir).
    std::fs::remove_file(root.join("replace_me")).expect("rm file");
    std::fs::create_dir_all(root.join("replace_me/nested")).expect("mkdir nested");
    std::fs::write(root.join("replace_me/nested/garbage.txt"), "junk\n").expect("write junk");
    std::fs::remove_file(root.join("empty_conflict")).expect("rm empty_conflict");
    std::fs::create_dir_all(root.join("empty_conflict/sub")).expect("mkdir empty_conflict");

    rewind_to_checkpoint(root, "run-dir-conflict", &cp.checkpoint_ref)
        .await
        .expect("rewind succeeds despite file->directory replacements");

    assert_eq!(
        std::fs::read_to_string(root.join("replace_me")).expect("read replace_me"),
        "original-file\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("empty_conflict")).expect("read empty_conflict"),
        "original-empty\n"
    );
}

#[tokio::test]
async fn worktree_is_cleaned_up_if_create_agent_run_fails() {
    let repo = init_temp_git_repo();
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    // Drop agent_runs table so create_agent_run deterministically fails after create_worktree.
    sqlx::query("DROP TABLE agent_runs")
        .execute(db.pool())
        .await
        .expect("drop agent_runs");

    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        Some(repo.path().to_path_buf()),
    );
    let coord = make_coord(db, registry);
    let req = StartDurableRunRequest {
        prompt: "Run in isolated worktree".to_owned(),
        agent_id: Some("mock".to_owned()),
        cwd: Some(repo.path().to_string_lossy().into_owned()),
        title: None,
        recovery_policy: None,
        isolate_worktree: true,
        branch: Some("redstart/leak-check".to_owned()),
        base_ref: None,
    };

    let res = coord.start_background_run(&req, repo.path()).await;
    assert!(
        matches!(res, Err(RunActionError::Internal(_))),
        "expected Internal error, got {res:?}"
    );

    let wt_list = run_git_sync(repo.path(), &["worktree", "list", "--porcelain"]);
    assert!(
        !wt_list.contains("leak-check"),
        "worktree should be cleaned up on create_agent_run failure, got: {wt_list}"
    );
    let branches = run_git_sync(repo.path(), &["branch", "--list", "redstart/leak-check"]);
    assert!(
        branches.trim().is_empty(),
        "worktree branch should be deleted on failure, got: {branches}"
    );
}

#[tokio::test]
async fn retention_prunes_old_terminal_runs_and_orders_checkpoint_cwds_recency_first() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("prune.db"))
        .await
        .expect("open db");

    // Create 135 stale worktree runs (old) + 1 fresh active repo run.
    let old_ms = 1_000_000_000_000_i64;
    for i in 0..135 {
        let r = create_agent_run(
            db.pool(),
            &NewAgentRun {
                session_id: format!("sess-old-{i}"),
                agent_id: "mock".to_owned(),
                cwd: format!("/nonexistent/worktree-{i}"),
                worktree_path: Some(format!("/nonexistent/worktree-{i}")),
                title: None,
                prompt_text: "old".to_owned(),
                recovery_policy: RecoveryPolicy::Ask,
                isolation_mode: RunIsolationMode::Worktree,
                source: "background".to_owned(),
            },
        )
        .await
        .expect("create old");
        finish_agent_run(db.pool(), &r.run_id, RunStatus::Completed, "done")
            .await
            .expect("finish");
        sqlx::query(
            "UPDATE agent_runs SET pre_turn_checkpoint_ref = ?, updated_at = ?, completed_at = ? WHERE run_id = ?",
        )
        .bind(format!("refs/redstart/checkpoints/{}/pre", r.run_id))
        .bind(old_ms + i)
        .bind(old_ms + i)
        .bind(&r.run_id)
        .execute(db.pool())
        .await
        .expect("backdate");
    }

    let fresh = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-active-keep".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: None,
            prompt_text: "active".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create fresh");
    record_run_checkpoint(
        db.pool(),
        &fresh.run_id,
        true,
        &format!("refs/redstart/checkpoints/{}/pre", fresh.run_id),
        "abc123",
    )
    .await
    .expect("ckpt fresh");
    mark_run_interrupted(db.pool(), &fresh.run_id, "crashed")
        .await
        .expect("interrupt fresh");

    // Ordering puts the most recently updated cwd first (not starved by 135 older worktrees).
    let (cwds, protected) = list_checkpoint_pruning_context(db.pool())
        .await
        .expect("pruning context");
    assert_eq!(
        cwds.first().map(String::as_str),
        Some(dir.path().to_string_lossy().as_ref())
    );
    assert!(protected.contains(&format!("refs/redstart/checkpoints/{}/pre", fresh.run_id)));

    // Maintenance prunes old terminal runs and their steps while preserving interrupted runs.
    let policy = RetentionPolicy {
        raw_json_retention_days: 30,
        session_retention_days: 30,
        upload_retention_days: 30,
        sweep_interval_secs: 86_400,
    };
    let now_secs = 2_000_000_000_i64;
    let report = run_db_maintenance(&db, &policy, &std::collections::HashSet::new(), now_secs)
        .await
        .expect("maintenance");
    assert_eq!(report.pruned_runs, 135);

    let kept = get_agent_run(db.pool(), &fresh.run_id)
        .await
        .expect("get fresh")
        .expect("interrupted run preserved");
    assert_eq!(kept.status, RunStatus::Interrupted);
    let kept_steps = list_run_steps(db.pool(), &fresh.run_id)
        .await
        .expect("steps");
    assert!(kept_steps.len() >= 2);
    let total_steps: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM run_steps")
        .fetch_one(db.pool())
        .await
        .expect("count steps");
    assert_eq!(total_steps, i64::try_from(kept_steps.len()).unwrap_or(0));
}

fn write_mock_acp_script(dir: &Path) -> PathBuf {
    let marker = dir.join("crashed-once.marker");
    let script = dir.join("mock_acp.py");
    std::fs::write(
        &script,
        format!(
            r#"import json, os, sys
marker = {marker:?}
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        resp = {{"jsonrpc":"2.0","id":mid,"result":{{"protocolVersion":1,"agentCapabilities":{{}}}}}}
    elif method == "session/new":
        resp = {{"jsonrpc":"2.0","id":mid,"result":{{"sessionId":"sess-mock-1"}}}}
    elif method == "session/load":
        resp = {{"jsonrpc":"2.0","id":mid,"result":{{}}}}
    elif method == "session/prompt":
        text = msg.get("params", {{}}).get("prompt", [{{}}])[0].get("text", "")
        if "CANCEL_ME" in text:
            resp = {{"jsonrpc":"2.0","id":mid,"result":{{"stopReason":"cancelled"}}}}
        elif "CRASH_ONCE" in text and not os.path.exists(marker):
            with open(marker, "w") as f:
                f.write("1")
            sys.exit(1)
        else:
            resp = {{"jsonrpc":"2.0","id":mid,"result":{{"stopReason":"end_turn"}}}}
    else:
        continue
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
            marker = marker.to_string_lossy().as_ref()
        ),
    )
    .expect("write mock script");
    script
}

async fn wait_for_run_status(
    db: &ServerDb,
    run_id: &str,
    expected: RunStatus,
    timeout: Duration,
) -> redstart_server::run_store::AgentRunRecord {
    let deadline = Instant::now() + timeout;
    loop {
        let cur = get_agent_run(db.pool(), run_id)
            .await
            .expect("get")
            .expect("exists");
        if cur.status == expected {
            return cur;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected:?}; last state: {cur:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn cancelled_background_run_is_not_misclassified_and_auto_recovery_survives_backoff() {
    let dir = TempDir::new().expect("tempdir");
    let script = write_mock_acp_script(dir.path());
    let db = ServerDb::open(&dir.path().join("auto.db"))
        .await
        .expect("open db");
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "python3".to_owned(),
            args: vec!["-u".to_owned(), script.to_string_lossy().into_owned()],
            cwd: Some(dir.path().to_path_buf()),
        }],
        false,
        Some(dir.path().to_path_buf()),
    );
    let coord = make_coord(db.clone(), registry.clone());

    let cancelled_run = coord
        .start_background_run(
            &StartDurableRunRequest {
                prompt: "Please CANCEL_ME".to_owned(),
                agent_id: Some("mock".to_owned()),
                cwd: Some(dir.path().to_string_lossy().into_owned()),
                title: Some("Cancel check".to_owned()),
                recovery_policy: Some("ask".to_owned()),
                isolate_worktree: false,
                branch: None,
                base_ref: None,
            },
            dir.path(),
        )
        .await
        .expect("start cancel run");
    wait_for_run_status(
        &db,
        &cancelled_run.run_id,
        RunStatus::Cancelled,
        Duration::from_secs(8),
    )
    .await;

    let auto_run = coord
        .start_background_run(
            &StartDurableRunRequest {
                prompt: "Please CRASH_ONCE then succeed".to_owned(),
                agent_id: Some("mock".to_owned()),
                cwd: Some(dir.path().to_string_lossy().into_owned()),
                title: Some("Auto crash recovery".to_owned()),
                recovery_policy: Some("auto".to_owned()),
                isolate_worktree: false,
                branch: None,
                base_ref: None,
            },
            dir.path(),
        )
        .await
        .expect("start auto run");
    let done = wait_for_run_status(
        &db,
        &auto_run.run_id,
        RunStatus::Completed,
        Duration::from_secs(12),
    )
    .await;
    assert_eq!(done.attempt_count, 2);

    registry.shutdown_all();
}

async fn seed_interrupted_fleet_run(dir: &Path) -> (ServerDb, String, axum::Router) {
    let db = ServerDb::open(&dir.join("fleet-run.db"))
        .await
        .expect("open db");
    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-fleet-run".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.to_string_lossy().into_owned(),
            worktree_path: Some("/tmp/wt-fleet".to_owned()),
            title: Some("Fleet Interrupted".to_owned()),
            prompt_text: "Ship feature".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::Worktree,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create run");
    record_run_checkpoint(
        db.pool(),
        &run.run_id,
        true,
        &format!("refs/redstart/checkpoints/{}/pre", run.run_id),
        "abc123",
    )
    .await
    .expect("ckpt");
    mark_run_interrupted(db.pool(), &run.run_id, "Server restarted")
        .await
        .expect("interrupt");
    update_run_diff_summary(db.pool(), &run.run_id, Some("2 files changed"))
        .await
        .expect("diff");
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let state = AppState {
        registry,
        token: Some(Arc::new("fleet-tok".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router = build_router_with_db(state, db.clone());
    (db, run.run_id, router)
}

#[tokio::test]
async fn fleet_all_hosts_inbox_renders_and_executes_interrupted_run_actions() {
    let dir = TempDir::new().expect("tempdir");
    let (db, run_id, router) = seed_interrupted_fleet_run(dir.path()).await;

    let html_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/partials/fleet/inbox")
                .header(header::AUTHORIZATION, "Bearer fleet-tok")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(html_resp.status(), StatusCode::OK);
    let html_body = String::from_utf8(
        axum::body::to_bytes(html_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes")
            .to_vec(),
    )
    .expect("utf8");
    assert!(html_body.contains("/partials/fleet/inbox/run"));
    assert!(html_body.contains("Resume"));
    assert!(html_body.contains("Rewind &amp; Retry"));
    assert!(html_body.contains("Cancel"));
    assert!(html_body.contains("2 files changed"));
    assert!(html_body.contains("worktree"));
    assert!(!html_body.contains("Mark read"));

    let bad_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/fleet/inbox/run")
                .header(header::AUTHORIZATION, "Bearer fleet-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({
                        "host_id": "self",
                        "run_id": run_id,
                        "action": "bogus"
                    }))
                    .expect("json"),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    let cancel_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/partials/fleet/inbox/run")
                .header(header::AUTHORIZATION, "Bearer fleet-tok")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "host_id=self&run_id={run_id}&action=cancel"
                )))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    let cancel_html = String::from_utf8(
        axum::body::to_bytes(cancel_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes")
            .to_vec(),
    )
    .expect("utf8");
    assert!(cancel_html.contains("Cancelled interrupted run."));

    let final_run = get_agent_run(db.pool(), &run_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(final_run.status, RunStatus::Cancelled);
}

#[cfg(unix)]
#[tokio::test]
async fn rewind_refuses_intermediate_directory_symlinks_and_preserves_outside_targets() {
    use std::os::unix::fs::symlink;

    // Case A: checkpoint tree contains `build/sub/out`, then `build` becomes an ignored symlink
    // pointing to an external directory containing an empty `sub/out` dir and a sentinel file.
    let repo = init_temp_git_repo();
    let outside = TempDir::new().expect("outside dir");
    std::fs::create_dir_all(outside.path().join("sub/out")).expect("outside sub/out");
    std::fs::write(outside.path().join("sub/keep.txt"), "precious\n").expect("write keep");

    std::fs::create_dir_all(repo.path().join("build/sub")).expect("mkdir build/sub");
    std::fs::write(repo.path().join("build/sub/out"), "artifact\n").expect("write out");
    run_git_sync(repo.path(), &["add", "build/sub/out"]);
    run_git_sync(repo.path(), &["commit", "-q", "-m", "add build/sub/out"]);

    let cp_a = capture_hidden_checkpoint(repo.path(), "run-symlink-tree", "pre")
        .await
        .expect("capture")
        .expect("checkpoint");

    std::fs::remove_dir_all(repo.path().join("build")).expect("rm build");
    std::fs::write(repo.path().join(".gitignore"), "build\n").expect("write gitignore");
    symlink(outside.path(), repo.path().join("build")).expect("symlink build -> outside");

    let err = rewind_to_checkpoint(repo.path(), "run-symlink-tree", &cp_a.checkpoint_ref)
        .await
        .expect_err("rewind must refuse intermediate symlink ancestor");
    assert!(
        err.to_string().contains("symlink ancestor"),
        "unexpected error: {err}"
    );
    assert!(
        outside.path().join("sub/out").is_dir(),
        "outside empty dir must not be deleted through intermediate symlink"
    );
    assert_eq!(
        std::fs::read_to_string(outside.path().join("sub/keep.txt")).expect("read keep"),
        "precious\n"
    );

    // Case B: a tracked file added AFTER the checkpoint sits under a directory later replaced by
    // an ignored symlink pointing outside `repo_root`; remove_contained_file must NOT traverse it.
    let repo_b = init_temp_git_repo();
    let outside_b = TempDir::new().expect("outside_b dir");
    std::fs::create_dir_all(outside_b.path().join("sub")).expect("outside_b sub");
    std::fs::write(outside_b.path().join("sub/extra.txt"), "do-not-delete\n")
        .expect("write outside_b extra");

    let cp_b = capture_hidden_checkpoint(repo_b.path(), "run-symlink-tracked", "pre")
        .await
        .expect("capture b")
        .expect("checkpoint b");

    std::fs::create_dir_all(repo_b.path().join("ext/sub")).expect("mkdir ext/sub");
    std::fs::write(repo_b.path().join("ext/sub/extra.txt"), "staged\n").expect("write staged");
    run_git_sync(repo_b.path(), &["add", "ext/sub/extra.txt"]);
    std::fs::remove_dir_all(repo_b.path().join("ext")).expect("rm ext");
    std::fs::write(repo_b.path().join(".gitignore"), "ext\n").expect("gitignore ext");
    symlink(outside_b.path(), repo_b.path().join("ext")).expect("symlink ext -> outside_b");

    rewind_to_checkpoint(repo_b.path(), "run-symlink-tracked", &cp_b.checkpoint_ref)
        .await
        .expect("rewind b succeeds without traversing outside_b");
    assert_eq!(
        std::fs::read_to_string(outside_b.path().join("sub/extra.txt")).expect("read outside_b"),
        "do-not-delete\n"
    );
}

#[tokio::test]
async fn stale_attempt_fencing_and_child_exited_do_not_clobber_resumed_runs() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("attempt-fence.db"))
        .await
        .expect("open db");

    // 1. Background run at attempt 1 must not be interrupted by mark_session_runs_interrupted.
    let bg = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-bg-fence".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("BG Fence".to_owned()),
            prompt_text: "run bg".to_owned(),
            recovery_policy: RecoveryPolicy::Auto,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("create bg");
    let by_session = mark_session_runs_interrupted(db.pool(), "sess-bg-fence", "child exit")
        .await
        .expect("session interrupt");
    assert!(
        by_session.is_empty(),
        "ChildExited must not interrupt background runs managed by run_exec"
    );

    // Interrupt attempt 1 with matching attempt fence, then resume to attempt 2.
    let interrupted = mark_run_interrupted_for_attempt(db.pool(), &bg.run_id, Some(1), "crashed")
        .await
        .expect("interrupt a1")
        .expect("row interrupted");
    assert_eq!(interrupted.attempt_count, 1);

    let resumed = transition_interrupted_run(
        db.pool(),
        &bg.run_id,
        RunStatus::Running,
        "resumed",
        "Resumed",
    )
    .await
    .expect("resume")
    .expect("row resumed");
    assert_eq!(resumed.attempt_count, 2);

    // Stale attempt 1 handlers must NOT clobber running attempt 2.
    assert!(
        mark_run_interrupted_for_attempt(db.pool(), &bg.run_id, Some(1), "stale crash")
            .await
            .expect("stale interrupt")
            .is_none()
    );
    assert!(
        !finish_agent_run_for_attempt(db.pool(), &bg.run_id, Some(1), RunStatus::Failed, "stale")
            .await
            .expect("stale finish")
    );
    let still_running = get_agent_run(db.pool(), &bg.run_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(still_running.status, RunStatus::Running);
    assert_eq!(still_running.attempt_count, 2);

    // 2. Interactive run at attempt 1 IS interrupted by ChildExited, while resumed attempt 2 is NOT.
    let interactive = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-int-fence".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Interactive Fence".to_owned()),
            prompt_text: "run interactive".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create interactive");
    let first_interrupt = mark_session_runs_interrupted(db.pool(), "sess-int-fence", "child exit")
        .await
        .expect("interrupt interactive a1");
    assert_eq!(first_interrupt.len(), 1);
    assert_eq!(first_interrupt[0].run_id, interactive.run_id);

    transition_interrupted_run(
        db.pool(),
        &interactive.run_id,
        RunStatus::Running,
        "resumed",
        "Resumed interactive",
    )
    .await
    .expect("resume interactive")
    .expect("resumed row");
    let second_interrupt = mark_session_runs_interrupted(db.pool(), "sess-int-fence", "stale exit")
        .await
        .expect("stale session interrupt");
    assert!(
        second_interrupt.is_empty(),
        "ChildExited must not clobber resumed attempt_count=2 interactive runs"
    );
}

#[tokio::test]
async fn auto_recovery_with_live_indexer_does_not_self_interrupt_on_child_exit() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("live-indexer-auto.db"))
        .await
        .expect("open db");
    let script = write_mock_acp_script(dir.path());
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "python3".to_owned(),
            args: vec!["-u".to_owned(), script.to_string_lossy().into_owned()],
            cwd: Some(dir.path().to_path_buf()),
        }],
        false,
        Some(dir.path().to_path_buf()),
    );
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (tx, _rx) = broadcast::channel::<String>(32);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let coord =
        DurableRunCoordinator::new(Arc::clone(&db_cell), registry.clone(), tx.clone(), push);
    let indexer = spawn_indexer_with_runtime(db_cell, tx, None, None, Some(coord.clone()));
    registry.attach_indexer(&indexer);

    let auto_run = coord
        .start_background_run(
            &StartDurableRunRequest {
                prompt: "Please CRASH_ONCE with live indexer".to_owned(),
                agent_id: Some("mock".to_owned()),
                cwd: Some(dir.path().to_string_lossy().into_owned()),
                title: Some("Live Indexer Auto Recovery".to_owned()),
                recovery_policy: Some("auto".to_owned()),
                isolate_worktree: false,
                branch: None,
                base_ref: None,
            },
            dir.path(),
        )
        .await
        .expect("start auto run");
    let done = wait_for_run_status(
        &db,
        &auto_run.run_id,
        RunStatus::Completed,
        Duration::from_secs(12),
    )
    .await;
    assert_eq!(done.attempt_count, 2);
    indexer.flush().await;
    let after_barrier = get_agent_run(db.pool(), &auto_run.run_id)
        .await
        .expect("get after barrier")
        .expect("exists");
    assert_eq!(after_barrier.status, RunStatus::Completed);
    registry.shutdown_all();
}

#[tokio::test]
async fn turn_one_on_non_default_agent_records_actual_agent_id_in_agent_runs() {
    let dir = TempDir::new().expect("tempdir");
    let script = write_mock_acp_script(dir.path());
    let db = ServerDb::open(&dir.path().join("agent-attr.db"))
        .await
        .expect("open db");
    let registry = AgentRegistry::from_specs(
        vec![
            AgentSpec {
                id: "agy".to_owned(),
                label: "AGY".to_owned(),
                command: "python3".to_owned(),
                args: vec!["-u".to_owned(), script.to_string_lossy().into_owned()],
                cwd: Some(dir.path().to_path_buf()),
            },
            AgentSpec {
                id: "claude".to_owned(),
                label: "Claude".to_owned(),
                command: "python3".to_owned(),
                args: vec!["-u".to_owned(), script.to_string_lossy().into_owned()],
                cwd: Some(dir.path().to_path_buf()),
            },
        ],
        false,
        Some(dir.path().to_path_buf()),
    );
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (tx, _rx) = broadcast::channel::<String>(32);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let coord =
        DurableRunCoordinator::new(Arc::clone(&db_cell), registry.clone(), tx.clone(), push);
    let indexer = spawn_indexer_with_runtime(db_cell, tx, None, None, Some(coord.clone()));
    registry.attach_indexer(&indexer);

    let claude = registry.get_or_spawn("claude").expect("spawn claude");
    assert!(claude.wait_until_running(Duration::from_secs(5)).await);

    // Send Turn 1 directly on the secondary agent (`claude`) without any prior `/open` call.
    claude
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "turn1-prompt",
                "method": "session/prompt",
                "params": {
                    "sessionId": "sess-claude-turn1",
                    "prompt": [{"type": "text", "text": "Hello from secondary agent"}]
                }
            })
            .to_string(),
        )
        .await
        .expect("send turn 1 prompt");

    let deadline = Instant::now() + Duration::from_secs(5);
    let recorded = loop {
        indexer.flush().await;
        let runs = list_agent_runs(db.pool(), None, Some("sess-claude-turn1"), 4)
            .await
            .expect("list runs");
        if let Some(first) = runs.into_iter().next() {
            break first;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for Turn 1 agent_runs row"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        recorded.agent_id, "claude",
        "Turn 1 on non-default agent must record actual agent_id, not default `agy`"
    );

    // Fallback check: when `on_turn_started` receives `agent_id = None`, it must consult
    // `session_meta.agent_id` before falling back to `registry.default_id()`.
    db.record_session_agent("sess-meta-claude", "claude")
        .await
        .expect("record session agent");
    coord
        .on_turn_started(&db, "sess-meta-claude", None, "Fallback check")
        .await;
    let fallback_runs = list_agent_runs(db.pool(), None, Some("sess-meta-claude"), 4)
        .await
        .expect("list fallback runs");
    assert_eq!(fallback_runs.len(), 1);
    assert_eq!(fallback_runs[0].agent_id, "claude");

    registry.shutdown_all();
}
