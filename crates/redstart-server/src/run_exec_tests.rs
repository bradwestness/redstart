use super::*;
use crate::agent::OutboundFrame;
use crate::agent_auto_close::AutoCloseCoordinator;
use crate::agent_interactive::{AgentInteractiveTracker, CreatedSessionEvent};
use crate::agent_load_tracker::{
    ClientLoadTracker, is_internal_host_rpc_frame, is_reserved_internal_rpc_id_str,
    reject_reserved_client_rpc_id, validate_client_rpc_metadata,
};

#[test]
fn run_exec_rpc_prefix_is_reserved_filtered_and_isolated_for_bg_auto_close() {
    let prefix = run_exec_rpc_prefix("run-abc", 7);
    assert_eq!(prefix, "rs-run-run-abc-7");

    let mut client_tracker = ClientLoadTracker::default();
    for suffix in ["init", "load", "new", "prompt"] {
        let rpc_id = format!("{prefix}-{suffix}");
        assert!(
            is_reserved_internal_rpc_id_str(&rpc_id),
            "{rpc_id} must be recognized as a reserved host-internal RPC ID"
        );

        let inbound_spoof =
            format!(r#"{{"jsonrpc":"2.0","id":"{rpc_id}","method":"session/list","params":{{}}}}"#);
        assert!(reject_reserved_client_rpc_id(&inbound_spoof).is_some());
        assert!(validate_client_rpc_metadata(&inbound_spoof).is_some());

        let outbound_resp = format!(r#"{{"jsonrpc":"2.0","id":"{rpc_id}","result":{{}}}}"#);
        assert!(is_internal_host_rpc_frame(&outbound_resp));
        let frame = OutboundFrame {
            seq: None,
            line: outbound_resp,
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(
            client_tracker.transform_outbound(&frame).is_none(),
            "internal response for {rpc_id} must not leak to WebSocket clients"
        );
    }

    // Verify session/new under run_exec prefix emits InternalBg and pins via bg_pins without
    // hijacking the interactive user's active session keep.
    let new_id = format!("{prefix}-new");
    let interactive = AgentInteractiveTracker::default();
    let auto_close = AutoCloseCoordinator::default();
    let user_open = auto_close.begin_session_open(None, "s-user-active");
    drop(auto_close.finish_session_open(user_open, true, true, None));
    let mut bg_guard = auto_close.begin_bg_session_create(None, &new_id);

    interactive.observe_stdin_line(&format!(
        r#"{{"jsonrpc":"2.0","id":"{new_id}","method":"session/new","params":{{}}}}"#
    ));
    let created = interactive.observe_stdout_line_with(
        &format!(r#"{{"jsonrpc":"2.0","id":"{new_id}","result":{{"sessionId":"s-bg-run"}}}}"#),
        false,
        |ev| match ev {
            CreatedSessionEvent::InternalBg { req_id, session_id } => {
                assert!(auto_close.pin_bg_created_if_waiting(req_id, session_id));
            }
            CreatedSessionEvent::User(sid) => {
                panic!("run_exec session/new must not emit User({sid})");
            }
        },
    );
    assert_eq!(
        created,
        Some(CreatedSessionEvent::InternalBg {
            req_id: new_id,
            session_id: "s-bg-run".to_owned(),
        })
    );
    assert!(auto_close.is_protected("s-user-active"));
    assert!(auto_close.is_protected("s-bg-run"));
    let (keep, _, _) = auto_close.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-user-active");

    bg_guard.mark_reserved();
    drop(bg_guard);
}

#[cfg(unix)]
struct ExecTestDir(std::path::PathBuf);

#[cfg(unix)]
impl Drop for ExecTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
async fn seed_parent_and_interrupted_child(
    db: &ServerDb,
    cwd: &str,
) -> (AgentRunRecord, AgentRunRecord) {
    use crate::run_dag_store::{NewDagChild, park_parent_for_children, set_run_parent};
    use crate::run_store::{
        NewAgentRun, RecoveryPolicy, RunIsolationMode, create_agent_run, mark_run_interrupted,
    };
    use crate::run_types::DagJoinPolicy;

    let parent = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-parent-dag".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.to_owned(),
            worktree_path: None,
            title: Some("Parent DAG".to_owned()),
            prompt_text: "coordinate child".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("create parent");
    let child = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-child-same".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: cwd.to_owned(),
            worktree_path: None,
            title: Some("Child Run".to_owned()),
            prompt_text: "child work".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "dag_child".to_owned(),
        },
    )
    .await
    .expect("create child");
    set_run_parent(db.pool(), &child.run_id, &parent.run_id)
        .await
        .expect("set parent");
    park_parent_for_children(
        db.pool(),
        &parent.run_id,
        Some(parent.attempt_count),
        DagJoinPolicy::All,
        None,
        None,
        &[NewDagChild {
            child_id: child.run_id.clone(),
            host_id: Some("local".to_owned()),
            agent_id: "mock".to_owned(),
            role: Some("worker".to_owned()),
            worktree_path: None,
            blackboard_key: None,
        }],
    )
    .await
    .expect("park parent");
    mark_run_interrupted(db.pool(), &child.run_id, "simulated pause")
        .await
        .expect("interrupt child");
    (parent, child)
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_dag_child_resuming_same_session_does_not_dispatch_prompt() {
    use crate::host_identity::generate_host_id;

    let dir_path =
        std::env::temp_dir().join(format!("redstart-exec-cancel-{}", generate_host_id()));
    std::fs::create_dir_all(&dir_path).expect("create tempdir");
    let dir = ExecTestDir(dir_path);
    let load_started = dir.0.join("load_started");
    let release_load = dir.0.join("release_load");
    let prompt_dispatched = dir.0.join("prompt_dispatched");
    let script = format!(
        r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      touch "{load_started}"
      while [ ! -f "{release_load}" ]; do sleep 0.02; done
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-child-same"}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' "$line" >> "{prompt_dispatched}"
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"stopReason":"end_turn"}}}}\n' "$id"
      ;;
  esac
done"#,
        load_started = load_started.display(),
        release_load = release_load.display(),
        prompt_dispatched = prompt_dispatched.display(),
    );

    let (db, registry, coord) = setup_mock_exec_env(&dir.0, "cancel_same_sid.db", script).await;

    let cwd_str = dir.0.to_string_lossy().into_owned();
    let (parent, child) = seed_parent_and_interrupted_child(&db, &cwd_str).await;

    // Resume child (attempt_count = 2, keeping session_id = "sess-child-same").
    coord.resume_run(&child.run_id).await.expect("resume child");

    // Wait deterministically until prepare_run_session is inside session/load("sess-child-same").
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !load_started.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for child session/load"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Cancel the waiting_children parent DAG while child has no active turn yet.
    let cancelled_parent = coord
        .cancel_run(&parent.run_id)
        .await
        .expect("cancel parent DAG");
    assert_eq!(cancelled_parent.status, RunStatus::Cancelled);

    // Release session/load returning the exact same session_id ("sess-child-same").
    std::fs::write(&release_load, "go").expect("release load");

    // Wait deterministically until execute_durable_run exits and drops ManagedWakeRunGuard.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while coord
        .managed_wake_runs
        .lock()
        .unwrap()
        .contains_key(&child.run_id)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for cancelled child task to exit"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    assert!(
        !prompt_dispatched.exists(),
        "cancelled DAG child must never dispatch session/prompt after session/load completes"
    );
    assert_eq!(
        get_agent_run(db.pool(), &child.run_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        RunStatus::Cancelled
    );
    registry.shutdown_all();
}

#[cfg(unix)]
async fn setup_mock_exec_env(
    dir: &std::path::Path,
    db_name: &str,
    script: String,
) -> (
    ServerDb,
    crate::registry::AgentRegistry,
    DurableRunCoordinator,
) {
    use crate::push_dispatch::PushDispatcher;
    use crate::registry::{AgentRegistry, AgentSpec};
    use tokio::sync::{OnceCell, broadcast};

    let db = ServerDb::open(&dir.join(db_name)).await.expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), script],
            cwd: Some(dir.to_path_buf()),
        }],
        false,
        Some(dir.to_path_buf()),
    );
    let (tx, _rx) = broadcast::channel(16);
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &tx);
    let coord = DurableRunCoordinator::new(Arc::clone(&db_cell), registry.clone(), tx, push);
    (db, registry, coord)
}

#[cfg(unix)]
#[tokio::test]
async fn dispatch_prepared_run_blocks_static_child_cancelled_after_prepare_and_revokes_token() {
    use crate::host_identity::generate_host_id;

    let dir_path =
        std::env::temp_dir().join(format!("redstart-exec-postprep-{}", generate_host_id()));
    std::fs::create_dir_all(&dir_path).expect("create tempdir");
    let dir = ExecTestDir(dir_path);
    let prompt_dispatched = dir.0.join("prompt_dispatched");
    let script = format!(
        r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-child-same"}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' "$line" >> "{prompt_dispatched}"
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"stopReason":"end_turn"}}}}\n' "$id"
      ;;
  esac
done"#,
        prompt_dispatched = prompt_dispatched.display(),
    );
    let (db, registry, coord) = setup_mock_exec_env(&dir.0, "postprep.db", script).await;
    let cwd_str = dir.0.to_string_lossy().into_owned();
    let (parent, mut child) = seed_parent_and_interrupted_child(&db, &cwd_str).await;
    // Mark child running (as after create_background_run_record or resume_run transition).
    child = crate::run_store::transition_interrupted_run(
        db.pool(),
        &child.run_id,
        RunStatus::Running,
        "resumed",
        "resumed for test",
    )
    .await
    .expect("transition")
    .expect("child");

    let agent = registry.get_or_spawn("mock").expect("spawn mock");
    assert!(agent.wait_until_running(Duration::from_secs(5)).await);
    let prefix = run_exec_rpc_prefix(&child.run_id, next_recovery_seq());
    let prepared = prepare_agent_session(
        &agent,
        Some(&child.session_id),
        &cwd_str,
        &prefix,
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    .expect("prepare session");
    let ctx_token = coord.ctx_tokens.issue(McpCorrelationContext {
        run_id: child.run_id.clone(),
        session_id: prepared.session_id.clone(),
        agent_id: child.agent_id.clone(),
        cwd: cwd_str.clone(),
    });
    assert!(coord.ctx_tokens.resolve(&ctx_token).is_some());

    // Simulate parent DAG cancellation landing during `db.upsert_meta` after `prepare_run_session`
    // already committed `agent_runs.session_id` and updated the token's `session_id`.
    let cancelled = coord.cancel_run(&parent.run_id).await.expect("cancel DAG");
    assert_eq!(cancelled.status, RunStatus::Cancelled);

    dispatch_prepared_run(
        &coord,
        &db,
        &agent,
        &child,
        PreparedRunSession {
            session: prepared,
            active_ctx_token: Some(ctx_token.clone()),
        },
        "must never run",
        &prefix,
    )
    .await;

    assert!(
        !prompt_dispatched.exists(),
        "static DAG child cancelled after prepare_run_session must not dispatch session/prompt"
    );
    assert!(
        coord.ctx_tokens.resolve(&ctx_token).is_none(),
        "cancelled run correlation token must be revoked immediately"
    );
    assert_eq!(
        get_agent_run(db.pool(), &child.run_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        RunStatus::Cancelled
    );
    registry.shutdown_all();
}

#[cfg(unix)]
#[tokio::test]
async fn start_agent_prompt_if_preempt_gen_rejects_preempted_and_cancel_aborts_dispatched() {
    use crate::host_identity::generate_host_id;

    let dir_path =
        std::env::temp_dir().join(format!("redstart-exec-preempt-{}", generate_host_id()));
    std::fs::create_dir_all(&dir_path).expect("create tempdir");
    let dir = ExecTestDir(dir_path);
    let prompt_dispatched = dir.0.join("prompt_dispatched");
    let cancel_received = dir.0.join("cancel_received");
    let script = format!(
        r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-preempt"}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' "$line" >> "{prompt_dispatched}"
      ;;
    *'"method":"session/cancel"'*)
      touch "{cancel_received}"
      ;;
  esac
done"#,
        prompt_dispatched = prompt_dispatched.display(),
        cancel_received = cancel_received.display(),
    );
    let (_db, registry, _coord) = setup_mock_exec_env(&dir.0, "preempt.db", script).await;
    let cwd_str = dir.0.to_string_lossy().into_owned();
    let agent = registry.get_or_spawn("mock").expect("spawn mock");
    assert!(agent.wait_until_running(Duration::from_secs(5)).await);

    // 1. Preemption before stdin commit must reject without sending `session/prompt`.
    let p1 = run_exec_rpc_prefix("preempt-1", next_recovery_seq());
    let prepared1 = prepare_agent_session(
        &agent,
        None,
        &cwd_str,
        &p1,
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    .expect("prepare 1");
    let (preempt_gen, _) = agent.subscribe_preempt(&prepared1.session_id);
    let _ = agent.preempt_session(&prepared1.session_id);
    let err =
        start_agent_prompt_if_preempt_gen(&agent, prepared1, "stale prompt", &p1, preempt_gen)
            .await
            .err()
            .expect("must reject preempted prompt");
    assert_eq!(err, StartPromptError::Preempted);
    assert!(
        !prompt_dispatched.exists(),
        "preempted prompt must never be written to child stdin"
    );

    // 2. Post-dispatch cancel sends `session/cancel` and releases active turn state cleanly.
    let p2 = run_exec_rpc_prefix("preempt-2", next_recovery_seq());
    let prepared2 = prepare_agent_session(
        &agent,
        None,
        &cwd_str,
        &p2,
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    .expect("prepare 2");
    let sid = prepared2.session_id.clone();
    let (gen2, _) = agent.subscribe_preempt(&sid);
    let started = start_agent_prompt_if_preempt_gen(&agent, prepared2, "in-flight", &p2, gen2)
        .await
        .expect("dispatch prompt");
    started.cancel().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !cancel_received.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for session/cancel after post-dispatch abort"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        !agent.has_active_turn(&sid),
        "session must have no lingering active turn after StartedAgentPrompt::cancel"
    );
    registry.shutdown_all();
}
