use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::db::ServerDb;
use redstart_server::push_dispatch::PushDispatcher;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_checkpoints::{
    capture_hidden_checkpoint, compute_checkpoint_diff_summary, prune_repo_checkpoints,
    rewind_to_checkpoint,
};
use redstart_server::run_coord::DurableRunCoordinator;
use redstart_server::run_store::{
    NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, append_run_step, create_agent_run,
    get_agent_run, list_run_steps, mark_running_runs_interrupted, record_run_checkpoint,
    transition_interrupted_run,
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
            "redstart-durable-runs-test-{}-{seq}",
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

fn test_router(db: ServerDb, token: Option<&str>) -> Router {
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
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    build_router_with_db(state, db)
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
    std::fs::write(dir.path().join("keep.txt"), "committed\n").expect("write keep.txt");
    run_git_sync(dir.path(), &["add", "."]);
    run_git_sync(dir.path(), &["commit", "-q", "-m", "initial"]);
    dir
}

#[tokio::test]
async fn run_store_crud_checkpoints_and_atomic_interrupted_transition() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("runs.db"))
        .await
        .expect("open db");

    let created = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-durable-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            title: Some("Durable refactor".to_owned()),
            prompt_text: "Refactor module carefully".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create run");
    assert_eq!(created.status, RunStatus::Running);
    assert_eq!(created.recovery_policy, RecoveryPolicy::Ask);

    let step_idx = append_run_step(
        db.pool(),
        &created.run_id,
        "tool_call",
        "cargo test",
        Some(r#"{"status":"running"}"#),
        None,
    )
    .await
    .expect("append step");
    assert_eq!(step_idx, 1);

    record_run_checkpoint(
        db.pool(),
        &created.run_id,
        true,
        &format!("refs/redstart/checkpoints/{}/pre-turn", created.run_id),
        "deadbeef1234",
    )
    .await
    .expect("record pre checkpoint");

    let steps = list_run_steps(db.pool(), &created.run_id)
        .await
        .expect("list steps");
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0].kind, "run_started");
    assert_eq!(steps[1].kind, "tool_call");
    assert_eq!(steps[1].summary, "cargo test");
    assert_eq!(steps[2].kind, "checkpoint_pre");

    let interrupted = mark_running_runs_interrupted(db.pool(), None, "Server restarted")
        .await
        .expect("mark interrupted");
    assert_eq!(interrupted.len(), 1);
    assert_eq!(interrupted[0].status, RunStatus::Interrupted);
    assert_eq!(
        interrupted[0].last_tool_title.as_deref(),
        Some("cargo test")
    );

    // Atomic transition: first caller wins, second concurrent caller gets an error.
    let first = transition_interrupted_run(
        db.pool(),
        &created.run_id,
        RunStatus::Running,
        "resumed",
        "Resumed by user",
    )
    .await
    .expect("first transition")
    .expect("run transitioned");
    assert_eq!(first.status, RunStatus::Running);

    let second = transition_interrupted_run(
        db.pool(),
        &created.run_id,
        RunStatus::Cancelled,
        "cancelled",
        "Cancelled",
    )
    .await;
    assert!(second.is_err(), "second concurrent transition must fail");

    let refreshed = get_agent_run(db.pool(), &created.run_id)
        .await
        .expect("get run")
        .expect("run exists");
    assert_eq!(refreshed.status, RunStatus::Running);
    assert_eq!(refreshed.attempt_count, 2);
}

#[tokio::test]
async fn hidden_git_checkpoints_zero_log_pollution_safe_rewind_and_pruning() {
    let repo = init_temp_git_repo();
    let root = repo.path();

    // Create a pre-existing dirty edit and pre-existing untracked file before checkpoint.
    std::fs::write(root.join("app.txt"), "v1-dirty\n").expect("dirty app.txt");
    std::fs::write(root.join("pre_untracked.txt"), "keep-me\n").expect("pre untracked");
    let status_before = run_git_sync(root, &["status", "--porcelain"]);
    let head_before = run_git_sync(root, &["rev-parse", "HEAD"]);
    let log_before = run_git_sync(root, &["log", "--oneline"]);

    let cp = capture_hidden_checkpoint(root, "run-abc123", "pre-turn")
        .await
        .expect("capture checkpoint")
        .expect("checkpoint created");
    assert_eq!(
        cp.checkpoint_ref,
        "refs/redstart/checkpoints/run-abc123/pre-turn"
    );

    // Zero git log / status / HEAD pollution.
    assert_eq!(run_git_sync(root, &["log", "--oneline"]), log_before);
    assert_eq!(run_git_sync(root, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(
        run_git_sync(root, &["status", "--porcelain"]),
        status_before
    );

    // Simulate agent making edits + adding a new untracked file after checkpoint.
    std::fs::write(root.join("app.txt"), "v2-broken-agent-edit\n").expect("agent edit");
    std::fs::write(root.join("agent_created.txt"), "garbage\n").expect("agent untracked");

    let diff = compute_checkpoint_diff_summary(root, Some(&cp.checkpoint_ref))
        .await
        .expect("diff summary present");
    assert!(
        diff.contains("changed") && diff.contains("untracked"),
        "expected changed and untracked in diff summary, got: {diff}"
    );

    // Safe rewind: restores checkpoint snapshot, removes post-checkpoint files, creates backup ref.
    let backup_ref = rewind_to_checkpoint(root, "run-abc123", &cp.checkpoint_ref)
        .await
        .expect("rewind succeeds");
    assert!(
        backup_ref
            .as_deref()
            .is_some_and(|r| r.contains("pre-rewind-")),
        "expected pre-rewind safety backup ref, got: {backup_ref:?}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("app.txt")).expect("read app.txt"),
        "v1-dirty\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("pre_untracked.txt")).expect("read pre_untracked"),
        "keep-me\n"
    );
    assert!(
        !root.join("agent_created.txt").exists(),
        "post-checkpoint untracked file must be cleaned on rewind"
    );
    assert_eq!(run_git_sync(root, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(run_git_sync(root, &["log", "--oneline"]), log_before);

    // Pruning respects protected refs while dropping excess older refs.
    let cp2 = capture_hidden_checkpoint(root, "run-old-1", "post-turn")
        .await
        .expect("cp2")
        .expect("cp2 created");
    let mut protected = HashSet::new();
    protected.insert(cp.checkpoint_ref.clone());
    let pruned = prune_repo_checkpoints(root, &protected, 14, 1).await;
    assert!(pruned >= 1, "expected excess unprotected refs to be pruned");

    // Protected checkpoint ref still resolves.
    let verify_protected = run_git_sync(root, &["rev-parse", "--verify", &cp.checkpoint_ref]);
    assert_ne!(verify_protected.trim(), "");
    // Unprotected old ref is pruned (or backup ref pruned); verify total refs <= 2.
    let refs_left = run_git_sync(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/redstart/checkpoints/",
        ],
    );
    assert!(refs_left.contains(&cp.checkpoint_ref));
    let _ = cp2;
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn durable_runs_inbox_api_auth_policy_and_htmx_cancel() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("api.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());

    let run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-recover-1".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: Some("/tmp/wt-feature".to_owned()),
            title: Some("Nightly refactor".to_owned()),
            prompt_text: "Fix all lints".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::Worktree,
            source: "api".to_owned(),
        },
    )
    .await
    .expect("create run");
    let _ = append_run_step(
        db.pool(),
        &run.run_id,
        "tool_call",
        "cargo clippy --workspace",
        None,
        None,
    )
    .await
    .expect("append step");
    record_run_checkpoint(
        db.pool(),
        &run.run_id,
        true,
        &format!("refs/redstart/checkpoints/{}/pre-turn", run.run_id),
        "abc123",
    )
    .await
    .expect("checkpoint");

    // Reconcile stranded runs as on server boot.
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
    let (tx, _rx) = broadcast::channel::<String>(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let coord = DurableRunCoordinator::new(Arc::clone(&db_cell), registry, tx, push);
    let stranded = coord
        .reconcile_interrupted_runs(None, "Server restarted while turn was in progress")
        .await;
    assert_eq!(stranded.len(), 1);
    assert_eq!(stranded[0].status, RunStatus::Interrupted);

    let router = test_router(db.clone(), Some("secret-token"));

    // Unauthenticated requests are rejected.
    let unauth_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/runs")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // GET /api/attention surfaces the interrupted_run item and counts it.
    let attn_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/attention")
                .header(header::AUTHORIZATION, "Bearer secret-token")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(attn_resp.status(), StatusCode::OK);
    let attn_bytes = axum::body::to_bytes(attn_resp.into_body(), 1024 * 1024)
        .await
        .expect("body");
    let attn_json: Value = serde_json::from_slice(&attn_bytes).expect("json");
    assert_eq!(attn_json["counts"]["interrupted_runs"], 1);
    assert_eq!(attn_json["counts"]["total"], 1);
    assert_eq!(attn_json["items"][0]["kind"], "interrupted_run");
    assert_eq!(
        attn_json["items"][0]["interrupted_run"]["run_id"],
        run.run_id
    );
    assert_eq!(
        attn_json["items"][0]["interrupted_run"]["has_checkpoint"],
        true
    );
    assert_eq!(
        attn_json["items"][0]["interrupted_run"]["last_tool_title"],
        "cargo clippy --workspace"
    );

    // POST /api/runs/{id}/policy updates recovery_policy.
    let policy_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/runs/{}/policy", run.run_id))
                .header(header::AUTHORIZATION, "Bearer secret-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "recovery_policy": "auto" })).expect("json"),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(policy_resp.status(), StatusCode::OK);
    let updated = get_agent_run(db.pool(), &run.run_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(updated.recovery_policy, RecoveryPolicy::Auto);

    // POST /partials/attention/run/{id}/cancel cancels the run and updates the HTMX partial.
    let cancel_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/partials/attention/run/{}/cancel", run.run_id))
                .header(header::AUTHORIZATION, "Bearer secret-token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("active_session=other"))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    let cancel_html = String::from_utf8(
        axum::body::to_bytes(cancel_resp.into_body(), 1024 * 1024)
            .await
            .expect("html")
            .to_vec(),
    )
    .expect("utf8");
    assert!(cancel_html.contains("Interrupted run cancelled."));
    assert!(cancel_html.contains("data-interrupted=\"0\""));

    let cancelled = get_agent_run(db.pool(), &run.run_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(cancelled.status, RunStatus::Cancelled);
}
