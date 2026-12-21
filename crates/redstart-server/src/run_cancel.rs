//! Cancellation paths for [`DurableRunCoordinator`]: waiting DAG parents/children,
//! active (`running`/`parked`) runs, and `interrupted` runs.

use crate::indexer_state::broadcast_attention_changed;
use crate::run_coord::DurableRunCoordinator;
use crate::run_recovery::RunActionError;
use crate::run_store::{AgentRunRecord, RunStatus, row_to_run, select_run_sql, validate_run_id};
use crate::run_types::CancelledDagChild;

impl DurableRunCoordinator {
    /// Cancels/dismisses an `interrupted`, `parked`, `running`, or `waiting_children` durable run
    /// cleanly (cancelling any pending waits and preempting any active ACP turn).
    pub async fn cancel_run(&self, run_id: &str) -> Result<AgentRunRecord, RunActionError> {
        self.cancel_run_detailed(run_id).await.map(|(run, _)| run)
    }

    pub(crate) async fn cancel_run_detailed(
        &self,
        run_id: &str,
    ) -> Result<(AgentRunRecord, bool), RunActionError> {
        self.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let clean_id =
            validate_run_id(run_id).map_err(|e| RunActionError::BadRequest(e.to_string()))?;
        let (cancelled, cancelled_children) = cancel_run_in_db(&db, &clean_id).await?;
        for child in &cancelled_children {
            self.preempt_and_cancel_child(child).await;
        }
        let sent = self.finalize_cancelled_run(&db, &cancelled).await;
        Ok((cancelled, sent))
    }

    async fn preempt_and_cancel_child(&self, child: &CancelledDagChild) {
        self.ctx_tokens.release_run_binding(&child.run_id);
        if let Some(agent) = self.registry.get_running(&child.agent_id) {
            let preempt_gen = agent.preempt_session(&child.session_id);
            if !child.session_id.starts_with("pending-") && agent.has_active_turn(&child.session_id)
            {
                let _ = agent
                    .send_cancel_if_preempt_gen(&child.session_id, preempt_gen)
                    .await;
            }
        }
    }

    async fn finalize_cancelled_run(&self, db: &crate::db::ServerDb, run: &AgentRunRecord) -> bool {
        self.ctx_tokens.release_run_binding(&run.run_id);
        let mut sent_cancel = false;
        if let Some(agent) = self.registry.get_running(&run.agent_id) {
            let preempt_gen = agent.preempt_session(&run.session_id);
            if !run.session_id.is_empty()
                && !run.session_id.starts_with("pending-")
                && agent.has_active_turn(&run.session_id)
            {
                sent_cancel = agent
                    .send_cancel_if_preempt_gen(&run.session_id, preempt_gen)
                    .await;
            }
        }
        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        crate::run_dag::on_child_run_settled(
            self,
            db,
            &run.run_id,
            RunStatus::Cancelled,
            Some("Cancelled by user"),
            None,
            None,
        )
        .await;
        sent_cancel
    }
}

/// Reads and cancels `clean_id` inside a single `BEGIN IMMEDIATE` transaction so concurrent
/// `session_id` assignments (`prepare_run_session`) or status transitions (`running` ->
/// `waiting_children`/`parked`/`interrupted`) are always observed before deciding cancellation.
async fn cancel_run_in_db(
    db: &crate::db::ServerDb,
    clean_id: &str,
) -> Result<(AgentRunRecord, Vec<CancelledDagChild>), RunActionError> {
    let now = crate::db_attention::now_epoch_millis();
    let mut tx = db
        .pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|e| RunActionError::Internal(e.to_string()))?;
    let Some(row) = sqlx::query(select_run_sql("WHERE run_id = ?"))
        .bind(clean_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| RunActionError::Internal(e.to_string()))?
    else {
        return Err(RunActionError::NotFound(format!(
            "run `{clean_id}` not found"
        )));
    };
    let mut run = row_to_run(&row).map_err(|e| RunActionError::Internal(e.to_string()))?;
    let cancelled_children = match run.status {
        RunStatus::WaitingChildren => {
            crate::run_dag_store::cancel_waiting_dag_parent_tx(&mut tx, &mut run, now)
                .await
                .map_err(|e| RunActionError::Internal(e.to_string()))?
        }
        RunStatus::Running | RunStatus::Parked => {
            cancel_active_run_tx(&mut tx, &mut run, now).await?;
            Vec::new()
        }
        RunStatus::Interrupted => {
            crate::run_store_steps::transition_interrupted_run_tx(
                &mut tx,
                &mut run,
                RunStatus::Cancelled,
                "cancelled",
                "Cancelled by user from Needs Attention Inbox",
                now,
            )
            .await
            .map_err(|e| RunActionError::Internal(e.to_string()))?;
            Vec::new()
        }
        RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled => {
            return Err(RunActionError::Conflict(format!(
                "run `{clean_id}` is already {}",
                run.status.as_str()
            )));
        }
    };
    tx.commit()
        .await
        .map_err(|e| RunActionError::Internal(e.to_string()))?;
    Ok((run, cancelled_children))
}

async fn cancel_active_run_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    run: &mut AgentRunRecord,
    now: i64,
) -> Result<(), RunActionError> {
    let expected = run.status.as_str();
    let step_summary = if run.status == RunStatus::Running {
        "Cancelled running run by user"
    } else {
        "Cancelled parked run by user"
    };
    let res = sqlx::query(
        "UPDATE agent_runs SET status = 'cancelled', completed_at = ?, updated_at = ?
         WHERE run_id = ? AND status = ?",
    )
    .bind(now)
    .bind(now)
    .bind(&run.run_id)
    .bind(expected)
    .execute(&mut **tx)
    .await
    .map_err(|e| RunActionError::Internal(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(RunActionError::Conflict(format!(
            "run `{}` is no longer {expected}",
            run.run_id
        )));
    }
    let _ = sqlx::query(
        "UPDATE durable_waits SET status = 'cancelled', resolved_at = ?, updated_at = ?
         WHERE run_id = ? AND status = 'pending'",
    )
    .bind(now)
    .bind(now)
    .bind(&run.run_id)
    .execute(&mut **tx)
    .await;
    let _ = crate::run_store_steps::insert_step_tx(
        tx,
        &run.run_id,
        "cancelled",
        step_summary,
        None,
        None,
        now,
    )
    .await;
    run.status = RunStatus::Cancelled;
    run.completed_at = Some(now);
    run.updated_at = now;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::sync::{OnceCell, broadcast};

    use crate::db::ServerDb;
    use crate::host_identity::generate_host_id;
    use crate::push_dispatch::PushDispatcher;
    use crate::registry::{AgentRegistry, AgentSpec};
    use crate::run_coord::DurableRunCoordinator;
    use crate::run_dag_store::{list_dag_children, set_run_parent};
    use crate::run_store::{
        NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, create_agent_run, get_agent_run,
    };
    use crate::scheduler_rpc::{SessionLoadPolicy, prepare_agent_session, start_agent_prompt};

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn setup_cancel_env(
        dir: &Path,
        db_name: &str,
        script: String,
    ) -> (ServerDb, AgentRegistry, DurableRunCoordinator) {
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
        coord.ensure_boot_reconciled().await;
        (db, registry, coord)
    }

    async fn wait_for_second_checked_out_conn(db: &ServerDb) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let in_use = usize::try_from(db.pool().size())
                .unwrap_or(0)
                .saturating_sub(db.pool().num_idle());
            if in_use >= 2 {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for concurrent cancel transaction to block on BEGIN IMMEDIATE"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn seed_mock_run(
        db: &ServerDb,
        session_id: &str,
        cwd: &str,
        title: &str,
        source: &str,
    ) -> crate::run_store::AgentRunRecord {
        create_agent_run(
            db.pool(),
            &NewAgentRun {
                session_id: session_id.to_owned(),
                agent_id: "mock".to_owned(),
                cwd: cwd.to_owned(),
                worktree_path: None,
                title: Some(title.to_owned()),
                prompt_text: "test task".to_owned(),
                recovery_policy: RecoveryPolicy::Ask,
                isolation_mode: RunIsolationMode::None,
                source: source.to_owned(),
            },
        )
        .await
        .expect("create run")
    }

    #[tokio::test]
    async fn cancel_run_detailed_observes_newly_assigned_session_id_and_cancels_turn() {
        let dir_path =
            std::env::temp_dir().join(format!("redstart-cancel-sid-{}", generate_host_id()));
        std::fs::create_dir_all(&dir_path).expect("create tempdir");
        let dir = TempDirGuard(dir_path);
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
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"real-sid-42"}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*) ;;
    *'"method":"session/cancel"'*)
      printf '%s\n' "$line" >> "{cancel_received}"
      ;;
  esac
done"#,
            cancel_received = cancel_received.display(),
        );

        let (db, registry, coord) = setup_cancel_env(&dir.0, "cancel_sid.db", script).await;
        let cwd = dir.0.to_string_lossy().into_owned();
        let run = seed_mock_run(&db, "pending-1", &cwd, "Pending run", "background").await;

        let agent = registry.get_or_spawn("mock").expect("spawn mock");
        assert!(agent.wait_until_running(Duration::from_secs(5)).await);
        let prepared = prepare_agent_session(
            &agent,
            None,
            &cwd,
            "rs-run-canceltest-1",
            SessionLoadPolicy::FallbackToNew,
        )
        .await
        .expect("prepare session");
        assert_eq!(prepared.session_id, "real-sid-42");
        let _active_turn =
            start_agent_prompt(&agent, prepared, "hold active turn", "rs-run-canceltest-1")
                .await
                .expect("start prompt");
        assert!(agent.has_active_turn("real-sid-42"));

        // Hold SQLite's write lock while simulating `prepare_run_session` assigning `real-sid-42`.
        let mut writer_tx = db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .expect("begin writer tx");
        let coord_clone = coord.clone();
        let run_id = run.run_id.clone();
        let cancel_task =
            tokio::spawn(async move { coord_clone.cancel_run_detailed(&run_id).await });

        wait_for_second_checked_out_conn(&db).await;
        sqlx::query("UPDATE agent_runs SET session_id = ? WHERE run_id = ? AND status = 'running'")
            .bind("real-sid-42")
            .bind(&run.run_id)
            .execute(&mut *writer_tx)
            .await
            .expect("assign real session_id");
        writer_tx.commit().await.expect("commit writer tx");

        let (cancelled, sent_cancel) = cancel_task
            .await
            .expect("join cancel task")
            .expect("cancel_run_detailed must succeed");
        assert_eq!(cancelled.status, RunStatus::Cancelled);
        assert_eq!(cancelled.session_id, "real-sid-42");
        assert!(sent_cancel);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let body = loop {
            if let Ok(content) = std::fs::read_to_string(&cancel_received)
                && content.contains("real-sid-42")
            {
                break content;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "mock agent never received session/cancel for real-sid-42 (last={:?})",
                std::fs::read_to_string(&cancel_received).ok()
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        };
        assert!(
            body.contains("real-sid-42"),
            "unexpected cancel payload: {body}"
        );
        registry.shutdown_all();
    }

    #[tokio::test]
    async fn cancel_run_detailed_handles_concurrent_transition_to_waiting_children() {
        let dir_path =
            std::env::temp_dir().join(format!("redstart-cancel-dag-{}", generate_host_id()));
        std::fs::create_dir_all(&dir_path).expect("create tempdir");
        let dir = TempDirGuard(dir_path);
        let (db, registry, coord) = setup_cancel_env(
            &dir.0,
            "cancel_dag.db",
            "while IFS= read -r _; do :; done".to_owned(),
        )
        .await;
        let cwd = dir.0.to_string_lossy().into_owned();
        let parent = seed_mock_run(&db, "sess-parent", &cwd, "Parent", "interactive").await;
        let child = seed_mock_run(&db, "sess-child", &cwd, "Child", "background").await;
        set_run_parent(db.pool(), &child.run_id, &parent.run_id)
            .await
            .expect("link child");

        // Hold SQLite's write lock, spawn cancel while parent is still `running`, then transition
        // parent to `waiting_children` before releasing the write lock.
        let mut writer_tx = db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .expect("begin writer tx");
        let coord_clone = coord.clone();
        let parent_id = parent.run_id.clone();
        let cancel_task =
            tokio::spawn(async move { coord_clone.cancel_run_detailed(&parent_id).await });

        wait_for_second_checked_out_conn(&db).await;

        let now = crate::db_attention::now_epoch_millis();
        sqlx::query(
            "INSERT INTO run_dag_children (
                child_id, parent_run_id, parent_attempt, host_id, agent_id, role, worktree_path,
                status, summary, reply_excerpt, blackboard_key, created_at, updated_at, settled_at
             ) VALUES (?, ?, 1, NULL, 'mock', 'worker', NULL, 'running', NULL, NULL, NULL, ?, ?, NULL)",
        )
        .bind(&child.run_id)
        .bind(&parent.run_id)
        .bind(now)
        .bind(now)
        .execute(&mut *writer_tx)
        .await
        .expect("insert dag child");
        sqlx::query(
            "UPDATE agent_runs SET status = 'waiting_children', dag_join_policy = 'all',
             dag_quorum_count = 1, dag_wave_attempt = 1, updated_at = ? WHERE run_id = ?",
        )
        .bind(now)
        .bind(&parent.run_id)
        .execute(&mut *writer_tx)
        .await
        .expect("park parent waiting_children");
        writer_tx.commit().await.expect("commit writer tx");

        let (cancelled, _) = cancel_task
            .await
            .expect("join cancel task")
            .expect("cancel_run_detailed must cancel transitioned waiting_children parent");
        assert_eq!(cancelled.status, RunStatus::Cancelled);

        let child_after = get_agent_run(db.pool(), &child.run_id)
            .await
            .expect("get child")
            .expect("child exists");
        assert_eq!(
            child_after.status,
            RunStatus::Cancelled,
            "local DAG child must be cancelled when parent transitions to waiting_children before cancel"
        );
        let edges = list_dag_children(db.pool(), &parent.run_id)
            .await
            .expect("list edges");
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].status, "cancelled");
        registry.shutdown_all();
    }
}
