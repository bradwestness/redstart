//! Recovery and background execution operations for [`DurableRunCoordinator`]:
//! Resume, Rewind-to-Checkpoint-&-Retry, Cancel, Policy update, and worktree-isolated starts.

use std::path::PathBuf;

use serde::Deserialize;

#[path = "run_exec.rs"]
mod exec;

use crate::git_worktree::{cleanup_worktree_with_hints, create_worktree};
use crate::indexer_state::broadcast_attention_changed;
use crate::run_checkpoints::{capture_hidden_checkpoint, rewind_to_checkpoint};
use crate::run_coord::DurableRunCoordinator;
use crate::run_store::{
    AgentRunRecord, NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, append_run_step,
    create_agent_run, get_agent_run, record_run_checkpoint, set_run_recovery_policy,
    transition_interrupted_run,
};

pub(crate) use exec::{begin_managed_wake, spawn_woken_run_execution};
use exec::{
    build_resume_prompt, has_active_turn_in_workspace, next_recovery_seq, spawn_run_execution,
};

/// Errors returned by durable run recovery/control endpoints.
#[derive(Debug, Clone)]
pub enum RunActionError {
    BadRequest(String),
    NotFound(String),
    Conflict(String),
    Unavailable(String),
    Internal(String),
}

/// Request payload for `POST /api/runs/start` (background durable run with optional worktree isolation).
#[derive(Debug, Clone, Deserialize)]
pub struct StartDurableRunRequest {
    pub prompt: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub recovery_policy: Option<String>,
    #[serde(default)]
    pub isolate_worktree: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_ref: Option<String>,
}

impl DurableRunCoordinator {
    /// Resumes an `interrupted` durable run in place (preserving working-tree progress).
    pub async fn resume_run(&self, run_id: &str) -> Result<AgentRunRecord, RunActionError> {
        self.ensure_boot_reconciled().await;
        self.resume_run_inner(run_id).await
    }

    pub(crate) async fn resume_run_inner(
        &self,
        run_id: &str,
    ) -> Result<AgentRunRecord, RunActionError> {
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let run = transition_interrupted_run(
            db.pool(),
            run_id,
            RunStatus::Running,
            "resumed",
            "Resumed interrupted run",
        )
        .await
        .map_err(|e| RunActionError::Conflict(e.to_string()))?
        .ok_or_else(|| RunActionError::NotFound(format!("run `{run_id}` not found")))?;

        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );

        let prompt = build_resume_prompt(&run);
        spawn_run_execution(self.clone(), db, run.clone(), prompt);
        Ok(run)
    }

    /// Rewinds the working tree to the run's pre-turn hidden Git checkpoint and retries the original prompt.
    pub async fn rewind_and_retry_run(
        &self,
        run_id: &str,
    ) -> Result<AgentRunRecord, RunActionError> {
        self.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let existing = get_agent_run(db.pool(), run_id)
            .await
            .map_err(|e| RunActionError::BadRequest(e.to_string()))?
            .ok_or_else(|| RunActionError::NotFound(format!("run `{run_id}` not found")))?;

        if existing.status != RunStatus::Interrupted {
            return Err(RunActionError::Conflict(format!(
                "run `{run_id}` is already {}",
                existing.status.as_str()
            )));
        }
        let ckpt_ref = existing.pre_turn_checkpoint_ref.clone().ok_or_else(|| {
            RunActionError::BadRequest(
                "no pre-turn Git checkpoint is available for this run".to_owned(),
            )
        })?;
        if has_active_turn_in_workspace(&self.registry, &db, &PathBuf::from(&existing.cwd)).await {
            return Err(RunActionError::Conflict(
                "cannot rewind while another turn is active in this workspace".to_owned(),
            ));
        }

        let run = transition_interrupted_run(
            db.pool(),
            run_id,
            RunStatus::Running,
            "rewound",
            &format!("Rewinding workspace to checkpoint `{ckpt_ref}`"),
        )
        .await
        .map_err(|e| RunActionError::Conflict(e.to_string()))?
        .ok_or_else(|| RunActionError::NotFound(format!("run `{run_id}` not found")))?;

        match rewind_to_checkpoint(&PathBuf::from(&run.cwd), &run.run_id, &ckpt_ref).await {
            Ok(backup_ref) => {
                if let Some(backup) = backup_ref {
                    let _ = append_run_step(
                        db.pool(),
                        &run.run_id,
                        "checkpoint_backup",
                        "Saved pre-rewind safety backup",
                        None,
                        Some(&backup),
                    )
                    .await;
                }
            }
            Err(err) => {
                self.on_run_interrupted(
                    &db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Checkpoint rewind failed: {err}"),
                    false,
                )
                .await;
                return Err(RunActionError::Internal(format!(
                    "failed rewinding to checkpoint: {err}"
                )));
            }
        }

        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );

        let prompt = run.prompt_text.clone();
        spawn_run_execution(self.clone(), db, run.clone(), prompt);
        Ok(run)
    }

    /// Cancels/dismisses an `interrupted` or `parked` durable run cleanly (cancelling any pending waits).
    pub async fn cancel_run(&self, run_id: &str) -> Result<AgentRunRecord, RunActionError> {
        self.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let existing = get_agent_run(db.pool(), run_id)
            .await
            .map_err(|e| RunActionError::BadRequest(e.to_string()))?
            .ok_or_else(|| RunActionError::NotFound(format!("run `{run_id}` not found")))?;
        if existing.status == RunStatus::Parked {
            let now = crate::db_attention::now_epoch_millis();
            let mut tx = db
                .pool()
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|e| RunActionError::Internal(e.to_string()))?;
            let res = sqlx::query(
                "UPDATE agent_runs SET status = 'cancelled', completed_at = ?, updated_at = ?
                 WHERE run_id = ? AND status = 'parked'",
            )
            .bind(now)
            .bind(now)
            .bind(&existing.run_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| RunActionError::Internal(e.to_string()))?;
            if res.rows_affected() == 0 {
                return Err(RunActionError::Conflict(format!(
                    "run `{run_id}` is no longer parked"
                )));
            }
            let _ = sqlx::query(
                "UPDATE durable_waits SET status = 'cancelled', resolved_at = ?, updated_at = ?
                 WHERE run_id = ? AND status = 'pending'",
            )
            .bind(now)
            .bind(now)
            .bind(&existing.run_id)
            .execute(&mut *tx)
            .await;
            let _ = crate::run_store_steps::insert_step_tx(
                &mut tx,
                &existing.run_id,
                "cancelled",
                "Cancelled parked run by user",
                None,
                None,
                now,
            )
            .await;
            tx.commit()
                .await
                .map_err(|e| RunActionError::Internal(e.to_string()))?;
            let mut cancelled = existing;
            cancelled.status = RunStatus::Cancelled;
            cancelled.completed_at = Some(now);
            cancelled.updated_at = now;
            self.ctx_tokens.release_run_binding(&cancelled.run_id);
            if let Some(agent) = self.registry.get_running(&cancelled.agent_id) {
                let _ = agent.preempt_session(&cancelled.session_id);
            }
            broadcast_attention_changed(
                &self.phone_action_tx,
                Some(&cancelled.agent_id),
                Some(&cancelled.session_id),
            );
            return Ok(cancelled);
        }
        let run = transition_interrupted_run(
            db.pool(),
            run_id,
            RunStatus::Cancelled,
            "cancelled",
            "Cancelled by user from Needs Attention Inbox",
        )
        .await
        .map_err(|e| RunActionError::Conflict(e.to_string()))?
        .ok_or_else(|| RunActionError::NotFound(format!("run `{run_id}` not found")))?;
        self.ctx_tokens.release_run_binding(&run.run_id);

        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        Ok(run)
    }

    /// Updates a durable run's `recovery_policy`.
    pub async fn update_policy(
        &self,
        run_id: &str,
        policy: RecoveryPolicy,
    ) -> Result<(), RunActionError> {
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let updated = set_run_recovery_policy(db.pool(), run_id, policy)
            .await
            .map_err(|e| RunActionError::BadRequest(e.to_string()))?;
        if !updated {
            return Err(RunActionError::NotFound(format!(
                "run `{run_id}` not found"
            )));
        }
        Ok(())
    }

    /// Starts a durable background run, optionally isolating it inside a fresh Git worktree.
    pub async fn start_background_run(
        &self,
        req: &StartDurableRunRequest,
        default_cwd: &std::path::Path,
    ) -> Result<AgentRunRecord, RunActionError> {
        let prompt = req.prompt.trim();
        if prompt.is_empty() {
            return Err(RunActionError::BadRequest("prompt is required".to_owned()));
        }
        self.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let policy = match req.recovery_policy.as_deref() {
            Some(raw) if !raw.trim().is_empty() => {
                RecoveryPolicy::parse(raw).map_err(|e| RunActionError::BadRequest(e.to_string()))?
            }
            _ => RecoveryPolicy::Ask,
        };
        let agent_id = req
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || self.registry.default_id().to_owned(),
                str::to_ascii_lowercase,
            );
        if self.registry.get_or_spawn(&agent_id).is_none() {
            return Err(RunActionError::BadRequest(format!(
                "unknown ACP agent `{agent_id}`"
            )));
        }

        let base_cwd = req
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| default_cwd.to_path_buf(), PathBuf::from);
        let (effective_cwd, worktree_path, isolation_mode) = if req.isolate_worktree {
            let wt = create_worktree(&base_cwd, req.branch.as_deref(), req.base_ref.as_deref())
                .await
                .map_err(|e| {
                    RunActionError::BadRequest(format!("worktree isolation failed: {e}"))
                })?;
            (wt.path.clone(), Some(wt.path), RunIsolationMode::Worktree)
        } else {
            (
                base_cwd.to_string_lossy().into_owned(),
                None,
                RunIsolationMode::None,
            )
        };

        let pending_sid = format!("pending-{}", next_recovery_seq());
        let run = match create_agent_run(
            db.pool(),
            &NewAgentRun {
                session_id: pending_sid,
                agent_id,
                cwd: effective_cwd.clone(),
                worktree_path,
                title: req.title.clone(),
                prompt_text: prompt.to_owned(),
                recovery_policy: policy,
                isolation_mode,
                source: "background".to_owned(),
            },
        )
        .await
        {
            Ok(r) => r,
            Err(err) => {
                if isolation_mode == RunIsolationMode::Worktree {
                    let _ = cleanup_worktree_with_hints(
                        &PathBuf::from(&effective_cwd),
                        std::slice::from_ref(&base_cwd),
                        true,
                        true,
                    )
                    .await;
                }
                return Err(RunActionError::Internal(err.to_string()));
            }
        };

        if let Ok(Some(ckpt)) =
            capture_hidden_checkpoint(&PathBuf::from(&effective_cwd), &run.run_id, "pre").await
        {
            let _ = record_run_checkpoint(
                db.pool(),
                &run.run_id,
                true,
                &ckpt.checkpoint_ref,
                &ckpt.commit_sha,
            )
            .await;
        }

        spawn_run_execution(self.clone(), db, run.clone(), prompt.to_owned());
        Ok(run)
    }
}
