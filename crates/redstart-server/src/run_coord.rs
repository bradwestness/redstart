//! Durable agent run coordinator: startup stranded-run recovery, ACP child crash detection,
//! and pre-/post-turn hidden Git checkpointing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{OnceCell, Semaphore, broadcast};
use tracing::{info, warn};

use crate::db::ServerDb;
use crate::db_attention::now_epoch_millis;
use crate::indexer_state::broadcast_attention_changed;
use crate::push_dispatch::{PushDispatcher, PushEventKind, PushEventPayload, PushPriority};
use crate::registry::AgentRegistry;
use crate::run_checkpoints::{capture_hidden_checkpoint, compute_checkpoint_diff_summary};
pub use crate::run_recovery::{RunActionError, StartDurableRunRequest};
use crate::run_store::{
    AgentRunRecord, MAX_AUTO_RECOVERY_ATTEMPTS, NewAgentRun, RecoveryPolicy, RunIsolationMode,
    RunStatus, append_run_step, create_agent_run, finish_agent_run_for_attempt,
    get_active_run_for_session, mark_run_interrupted_for_attempt, mark_running_runs_interrupted,
    mark_running_runs_interrupted_before, mark_session_runs_interrupted, record_run_checkpoint,
    update_run_diff_summary,
};

const MAX_CONCURRENT_CHECKPOINTS: usize = 4;

/// Shared coordinator managing durable run persistence, crash reconciliation, checkpoints, and recovery.
#[derive(Clone)]
pub struct DurableRunCoordinator {
    pub(crate) db: Arc<OnceCell<ServerDb>>,
    pub(crate) registry: AgentRegistry,
    pub(crate) phone_action_tx: broadcast::Sender<String>,
    pub(crate) push: PushDispatcher,
    pub(crate) ctx_tokens: crate::mcp_context_tokens::McpContextTokenStore,
    pub(crate) managed_wake_runs: Arc<Mutex<HashMap<String, usize>>>,
    checkpoint_permits: Arc<Semaphore>,
    boot_started_at_ms: i64,
    boot_reconcile_armed: Arc<AtomicBool>,
    boot_reconciled: Arc<OnceCell<()>>,
}

impl DurableRunCoordinator {
    #[must_use]
    pub fn new(
        db: Arc<OnceCell<ServerDb>>,
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        push: PushDispatcher,
    ) -> Self {
        Self {
            db,
            registry,
            phone_action_tx,
            push,
            ctx_tokens: crate::mcp_context_tokens::McpContextTokenStore::default(),
            managed_wake_runs: Arc::new(Mutex::new(HashMap::new())),
            checkpoint_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_CHECKPOINTS)),
            boot_started_at_ms: now_epoch_millis(),
            boot_reconcile_armed: Arc::new(AtomicBool::new(false)),
            boot_reconciled: Arc::new(OnceCell::new()),
        }
    }

    #[must_use]
    pub fn with_ctx_tokens(
        mut self,
        ctx_tokens: crate::mcp_context_tokens::McpContextTokenStore,
    ) -> Self {
        self.ctx_tokens = ctx_tokens;
        self
    }

    pub(crate) async fn db(&self) -> Option<ServerDb> {
        self.db
            .get_or_try_init(|| async {
                let path = ServerDb::default_path();
                match ServerDb::open(&path).await {
                    Ok(db) => Ok(db),
                    Err(_) => ServerDb::open_in_memory().await,
                }
            })
            .await
            .ok()
            .cloned()
    }

    /// Reconciles any `running` runs stranded by a server reboot, crash, or self-update.
    pub fn spawn_boot_reconciliation(&self) {
        self.boot_reconcile_armed.store(true, Ordering::Release);
        let coord = self.clone();
        tokio::spawn(async move {
            coord.ensure_boot_reconciled().await;
        });
    }

    /// Ensures the one-time boot-time SQLite stranded-run sweep completes before any post-startup
    /// run is inserted or transitioned, preventing boot reconciliation from sweeping live runs.
    pub(crate) async fn ensure_boot_reconciled(&self) {
        if !self.boot_reconcile_armed.load(Ordering::Acquire) {
            return;
        }
        let coord = self.clone();
        self.boot_reconciled
            .get_or_init(|| async move {
                let Some(db) = coord.db().await else {
                    return;
                };
                let reason = "Server restarted while turn was in progress";
                let interrupted = match mark_running_runs_interrupted_before(
                    db.pool(),
                    None,
                    Some(coord.boot_started_at_ms),
                    reason,
                )
                .await
                {
                    Ok(list) => list,
                    Err(err) => {
                        warn!(error = %err, "Failed marking stranded durable runs interrupted");
                        return;
                    }
                };
                if !interrupted.is_empty() {
                    let finalize_coord = coord.clone();
                    let finalize_db = db.clone();
                    tokio::spawn(async move {
                        finalize_coord
                            .finalize_interrupted_batch(
                                &finalize_db,
                                interrupted,
                                reason,
                                None,
                                true,
                            )
                            .await;
                    });
                }
                crate::run_dag::reconcile_stranded_remote_children(
                    &coord,
                    &db,
                    coord.boot_started_at_ms,
                )
                .await;
            })
            .await;
    }

    /// Marks a single `running` durable run (`run_id`) as `interrupted`, refreshes its diff
    /// summary, notifies clients, and optionally triggers opt-in `Auto` recovery.
    pub(crate) async fn on_run_interrupted(
        &self,
        db: &ServerDb,
        run_id: &str,
        expected_attempt: Option<i64>,
        reason: &str,
        allow_auto_resume: bool,
    ) {
        let interrupted =
            match mark_run_interrupted_for_attempt(db.pool(), run_id, expected_attempt, reason)
                .await
            {
                Ok(Some(rec)) => vec![rec],
                Ok(None) => return,
                Err(err) => {
                    warn!(run_id, error = %err, "Failed marking durable run interrupted");
                    return;
                }
            };
        let agent_id = interrupted[0].agent_id.clone();
        self.finalize_interrupted_batch(
            db,
            interrupted,
            reason,
            Some(&agent_id),
            allow_auto_resume,
        )
        .await;
    }

    /// Marks any `running` run for a crashed session as `interrupted` and computes its working-tree diff.
    pub async fn on_session_interrupted(&self, session_id: &str, reason: &str) {
        let Some(db) = self.db().await else {
            return;
        };
        let interrupted = match mark_session_runs_interrupted(db.pool(), session_id, reason).await {
            Ok(list) => list,
            Err(err) => {
                warn!(session_id, error = %err, "Failed marking session durable run interrupted");
                return;
            }
        };
        self.finalize_interrupted_batch(&db, interrupted, reason, None, true)
            .await;
    }

    /// Reconciles stranded `running` runs (all agents on boot, or a single crashed agent),
    /// refreshes working-tree diff summaries, notifies clients, and auto-resumes eligible opt-in runs.
    pub async fn reconcile_interrupted_runs(
        &self,
        agent_id_filter: Option<&str>,
        reason: &str,
    ) -> Vec<AgentRunRecord> {
        let Some(db) = self.db().await else {
            return Vec::new();
        };
        let interrupted =
            match mark_running_runs_interrupted(db.pool(), agent_id_filter, reason).await {
                Ok(list) => list,
                Err(err) => {
                    warn!(error = %err, "Failed marking stranded durable runs interrupted");
                    return Vec::new();
                }
            };
        self.finalize_interrupted_batch(&db, interrupted, reason, agent_id_filter, true)
            .await
    }

    async fn finalize_interrupted_batch(
        &self,
        db: &ServerDb,
        interrupted: Vec<AgentRunRecord>,
        reason: &str,
        agent_id_filter: Option<&str>,
        allow_auto_resume: bool,
    ) -> Vec<AgentRunRecord> {
        if interrupted.is_empty() {
            return interrupted;
        }
        info!(
            count = interrupted.len(),
            reason, "Detected stranded durable agent run(s)"
        );

        let mut auto_resume_ids = Vec::new();
        for run in &interrupted {
            self.ctx_tokens.release_run_binding(&run.run_id);
            let diff = compute_checkpoint_diff_summary(
                &PathBuf::from(&run.cwd),
                run.pre_turn_checkpoint_ref.as_deref(),
            )
            .await;
            let _ = update_run_diff_summary(db.pool(), &run.run_id, diff.as_deref()).await;

            if allow_auto_resume
                && run.recovery_policy == RecoveryPolicy::Auto
                && run.attempt_count < MAX_AUTO_RECOVERY_ATTEMPTS
            {
                auto_resume_ids.push(run.run_id.clone());
            } else {
                self.push.dispatch(PushEventPayload {
                    event: PushEventKind::Notify,
                    title: format!(
                        "Interrupted Run: {}",
                        run.title.as_deref().unwrap_or("Agent turn")
                    ),
                    body: format!(
                        "{reason}{}",
                        diff.as_deref().map_or(String::new(), |d| format!(" · {d}"))
                    ),
                    agent_id: Some(run.agent_id.clone()),
                    session_id: Some(run.session_id.clone()),
                    priority: Some(PushPriority::High),
                });
            }
        }

        let single_sid = (interrupted.len() == 1).then_some(interrupted[0].session_id.as_str());
        broadcast_attention_changed(&self.phone_action_tx, agent_id_filter, single_sid);

        for run_id in auto_resume_ids {
            let coord = self.clone();
            tokio::spawn(async move {
                if let Err(err) = coord.resume_run_inner(&run_id).await {
                    warn!(run_id = %run_id, ?err, "Opt-in auto recovery failed; leaving interrupted");
                }
            });
        }
        interrupted
    }

    /// Records the start of a live turn and captures its pre-turn hidden Git checkpoint asynchronously.
    pub async fn on_turn_started(
        &self,
        db: &ServerDb,
        session_id: &str,
        agent_id: Option<&str>,
        prompt_text: &str,
    ) {
        if session_id.trim().is_empty() {
            return;
        }
        self.ensure_boot_reconciled().await;
        if get_active_run_for_session(db.pool(), session_id)
            .await
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }

        let (meta_title, meta_cwd, meta_agent_id) =
            crate::run_recovery::lookup_session_meta(db, session_id).await;
        let resolved_agent = self.resolve_session_agent(agent_id, meta_agent_id, session_id);
        let cwd = self.resolve_session_cwd(&resolved_agent, session_id, meta_cwd);

        let input = NewAgentRun {
            session_id: session_id.to_owned(),
            agent_id: resolved_agent,
            cwd: cwd.clone(),
            worktree_path: None,
            title: meta_title,
            prompt_text: prompt_text.to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        };
        let Ok(run) = create_agent_run(db.pool(), &input).await else {
            return;
        };
        self.spawn_checkpoint_capture(db.clone(), run.run_id, PathBuf::from(cwd), true, "pre");
    }

    fn resolve_session_agent(
        &self,
        agent_id: Option<&str>,
        meta_agent_id: Option<String>,
        session_id: &str,
    ) -> String {
        if let Some(aid) = agent_id.map(str::trim).filter(|s| !s.is_empty()) {
            return aid.to_ascii_lowercase();
        }
        if let Some(aid) = meta_agent_id.filter(|s| !s.trim().is_empty()) {
            return aid.trim().to_ascii_lowercase();
        }
        for (id, _, handle) in self.registry.running_handles_with_labels() {
            if handle.has_active_turn(session_id)
                || handle.session_cwd(session_id).is_some()
                || handle.interactive().is_session_loaded(session_id)
            {
                return id;
            }
        }
        self.registry.default_id().to_owned()
    }

    fn resolve_session_cwd(
        &self,
        resolved_agent: &str,
        session_id: &str,
        meta_cwd: Option<String>,
    ) -> String {
        if let Some(cwd) = meta_cwd.filter(|s| !s.trim().is_empty()) {
            return cwd;
        }
        if let Some(cwd) = self
            .registry
            .get_running(resolved_agent)
            .and_then(|h| h.session_cwd(session_id))
            .filter(|s| !s.trim().is_empty())
        {
            return cwd;
        }
        for (_, _, handle) in self.registry.running_handles_with_labels() {
            if let Some(cwd) = handle
                .session_cwd(session_id)
                .filter(|s| !s.trim().is_empty())
            {
                return cwd;
            }
        }
        self.registry
            .default_cwd
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| ".".to_owned())
    }

    /// Records a tool call or plan progress step on the session's active durable run.
    pub async fn on_step_progress(
        &self,
        db: &ServerDb,
        session_id: &str,
        kind: &str,
        summary: &str,
    ) {
        if summary.trim().is_empty() {
            return;
        }
        if let Ok(Some(run)) = get_active_run_for_session(db.pool(), session_id).await {
            let _ = append_run_step(db.pool(), &run.run_id, kind, summary, None, None).await;
        }
    }

    /// Finalizes the session's active durable run and captures a post-turn hidden Git checkpoint.
    pub async fn on_turn_finished(
        &self,
        db: &ServerDb,
        session_id: &str,
        status: RunStatus,
        summary: &str,
    ) {
        let Ok(Some(run)) = get_active_run_for_session(db.pool(), session_id).await else {
            return;
        };
        if self
            .managed_wake_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&run.run_id)
        {
            return;
        }
        self.finish_run_with_reply(
            db,
            &run.run_id,
            Some(run.attempt_count),
            &run.cwd,
            status,
            summary,
            None,
        )
        .await;
    }

    /// Finalizes a specific durable run (`run_id`) if still `running`, capturing a post-turn
    /// checkpoint on completion and settling any parent DAG edge.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn finish_run_with_reply(
        &self,
        db: &ServerDb,
        run_id: &str,
        expected_attempt: Option<i64>,
        cwd: &str,
        status: RunStatus,
        summary: &str,
        reply_excerpt: Option<&str>,
    ) {
        if finish_agent_run_for_attempt(db.pool(), run_id, expected_attempt, status, summary)
            .await
            .unwrap_or(false)
        {
            self.ctx_tokens.release_run_binding(run_id);
            if status == RunStatus::Completed {
                self.spawn_checkpoint_capture(
                    db.clone(),
                    run_id.to_owned(),
                    PathBuf::from(cwd),
                    false,
                    "post",
                );
            }
            crate::run_dag::on_child_run_settled(
                self,
                db,
                run_id,
                status,
                Some(summary),
                reply_excerpt,
                None,
            )
            .await;
        }
    }

    fn spawn_checkpoint_capture(
        &self,
        db: ServerDb,
        run_id: String,
        cwd: PathBuf,
        is_pre_turn: bool,
        step_tag: &'static str,
    ) {
        let permits = Arc::clone(&self.checkpoint_permits);
        tokio::spawn(async move {
            let Ok(_permit) = permits.acquire_owned().await else {
                return;
            };
            match capture_hidden_checkpoint(&cwd, &run_id, step_tag).await {
                Ok(Some(ckpt)) => {
                    let _ = record_run_checkpoint(
                        db.pool(),
                        &run_id,
                        is_pre_turn,
                        &ckpt.checkpoint_ref,
                        &ckpt.commit_sha,
                    )
                    .await;
                }
                Ok(None) => {}
                Err(err) => {
                    warn!(run_id = %run_id, step_tag, error = %err, "Failed capturing hidden Git checkpoint");
                }
            }
        });
    }
}
