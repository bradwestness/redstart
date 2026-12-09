//! Durable awakeable coordinator: parking runs, yield `session/cancel` safeguard,
//! idle ACP session hibernation via `AutoCloseCoordinator`, timer/event wake loop, and rehydration.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Notify, OnceCell, broadcast};
use tokio::task::AbortHandle;

use crate::db::ServerDb;
use crate::indexer_state::broadcast_attention_changed;
use crate::mcp_context_tokens::McpContextTokenStore;
use crate::push_dispatch::{PushDispatcher, PushEventKind, PushEventPayload, PushPriority};
use crate::registry::AgentRegistry;
use crate::run_coord::{DurableRunCoordinator, RunActionError};
use crate::run_recovery::{begin_managed_wake, spawn_woken_run_execution};
use crate::run_types::AgentRunRecord;
use crate::run_waits_store::{
    cancel_wait_and_run, claim_wait_for_wake, get_durable_wait, list_pending_waits_by_topic,
    park_run_with_wait,
};
use crate::run_waits_types::{
    DurableHumanResponse, DurableWaitRecord, MAX_WAIT_PROMPT_BYTES, NewDurableWait, WaitKind,
    WaitStatus, WaitWakePayload, sanitize_wait_text, validate_event_topic,
};
use crate::run_waits_wake::{spawn_yield_safeguard_and_hibernate, sweep_due_waits_inner};

const WAIT_SWEEP_INTERVAL: Duration = Duration::from_secs(5);
const DEFAULT_YIELD_GRACE: Duration = Duration::from_secs(5);

struct WakeLoopDropGuard(AbortHandle);

impl Drop for WakeLoopDropGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Response returned by `POST /api/runs/events/{*topic}`.
#[derive(Debug, Clone, Serialize)]
pub struct PublishEventResult {
    pub topic: String,
    pub woken_count: usize,
    pub run_ids: Vec<String>,
}

/// Manages durable awakeables (`wait_for_human`, `sleep_run`, `wait_for_event`),
/// `session/cancel` yield enforcement, idle session hibernation, and timer/event wakes.
#[derive(Clone)]
pub struct DurableWaitCoordinator {
    db: Arc<OnceCell<ServerDb>>,
    registry: AgentRegistry,
    phone_action_tx: broadcast::Sender<String>,
    push: PushDispatcher,
    runs: DurableRunCoordinator,
    connected_clients: Arc<AtomicUsize>,
    ctx_tokens: McpContextTokenStore,
    wake_notify: Arc<Notify>,
    yield_grace: Duration,
    _loop_guard: Arc<WakeLoopDropGuard>,
}

impl DurableWaitCoordinator {
    /// Spawns the durable awakeable coordinator and its background timer/expiry wake loop.
    #[must_use]
    pub fn spawn(
        db: Arc<OnceCell<ServerDb>>,
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        push: PushDispatcher,
        runs: DurableRunCoordinator,
        connected_clients: Arc<AtomicUsize>,
        ctx_tokens: McpContextTokenStore,
    ) -> Self {
        Self::spawn_with_yield_grace(
            db,
            registry,
            phone_action_tx,
            push,
            runs,
            connected_clients,
            ctx_tokens,
            DEFAULT_YIELD_GRACE,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn spawn_with_yield_grace(
        db: Arc<OnceCell<ServerDb>>,
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        push: PushDispatcher,
        runs: DurableRunCoordinator,
        connected_clients: Arc<AtomicUsize>,
        ctx_tokens: McpContextTokenStore,
        yield_grace: Duration,
    ) -> Self {
        let wake_notify = Arc::new(Notify::new());
        let loop_db = Arc::clone(&db);
        let loop_runs = runs.clone();
        let loop_tx = phone_action_tx.clone();
        let loop_notify = Arc::clone(&wake_notify);
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(WAIT_SWEEP_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    () = loop_notify.notified() => {}
                    _ = ticker.tick() => {}
                }
                let Some(db_ref) = loop_db.get() else {
                    continue;
                };
                let _ = sweep_due_waits_inner(db_ref, &loop_runs, &loop_tx).await;
            }
        });
        Self {
            db,
            registry,
            phone_action_tx,
            push,
            runs,
            connected_clients,
            ctx_tokens,
            wake_notify,
            yield_grace,
            _loop_guard: Arc::new(WakeLoopDropGuard(handle.abort_handle())),
        }
    }

    async fn db(&self) -> Option<ServerDb> {
        crate::server_state::get_or_init_db(&self.db).await.cloned()
    }

    /// Returns the shared per-session MCP correlation token store.
    #[must_use]
    pub fn ctx_tokens(&self) -> &McpContextTokenStore {
        &self.ctx_tokens
    }

    /// Returns the underlying durable run coordinator.
    #[must_use]
    pub(crate) fn runs(&self) -> &DurableRunCoordinator {
        &self.runs
    }

    /// Arms the yield `session/cancel` safeguard + hibernation task for a `waiting_children` parent.
    pub(crate) fn arm_dag_yield_safeguard(&self, db: ServerDb, run: AgentRunRecord) {
        crate::run_dag::spawn_dag_yield_safeguard(
            self.registry.clone(),
            Arc::clone(&self.connected_clients),
            self.phone_action_tx.clone(),
            self.yield_grace,
            db,
            run,
        );
    }

    /// Parks an active `running` durable run on a new persistent awakeable, arms the yield
    /// `session/cancel` safeguard + hibernation task, and notifies clients / push endpoints.
    pub async fn park_run(
        &self,
        run_id: &str,
        expected_attempt: Option<i64>,
        new_wait: NewDurableWait,
    ) -> Result<(DurableWaitRecord, AgentRunRecord), RunActionError> {
        self.runs.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let (wait, run) = park_run_with_wait(db.pool(), run_id, expected_attempt, new_wait)
            .await
            .map_err(|e| RunActionError::Conflict(e.to_string()))?;

        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );

        if wait.kind == WaitKind::Human {
            self.push.dispatch(PushEventPayload {
                event: PushEventKind::Elicitation,
                title: format!("Waiting for You: {}", wait.title),
                body: wait.prompt.clone(),
                session_id: Some(run.session_id.clone()),
                agent_id: Some(run.agent_id.clone()),
                priority: Some(PushPriority::High),
            });
        }
        if wait.wake_at_ms.is_some() {
            self.wake_notify.notify_one();
        }

        spawn_yield_safeguard_and_hibernate(
            self.registry.clone(),
            Arc::clone(&self.connected_clients),
            self.phone_action_tx.clone(),
            self.yield_grace,
            db,
            wait.clone(),
            run.clone(),
        );
        Ok((wait, run))
    }

    /// Resolves a pending `human` wait and wakes its parked run with the user's response.
    pub async fn respond_human_wait(
        &self,
        wait_id: &str,
        resp: DurableHumanResponse,
    ) -> Result<(DurableWaitRecord, AgentRunRecord), RunActionError> {
        self.runs.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let existing = get_durable_wait(db.pool(), wait_id)
            .await
            .map_err(|e| RunActionError::BadRequest(e.to_string()))?
            .ok_or_else(|| RunActionError::NotFound(format!("wait `{wait_id}` not found")))?;
        if existing.kind != WaitKind::Human {
            return Err(RunActionError::BadRequest(format!(
                "wait `{wait_id}` is `{}`, not `human`",
                existing.kind.as_str()
            )));
        }
        let clean_text = resp
            .text
            .as_deref()
            .map(|s| sanitize_wait_text(s, MAX_WAIT_PROMPT_BYTES))
            .filter(|s| !s.is_empty());
        let clean_option = resp
            .selected_option
            .as_deref()
            .map(|s| crate::run_types::sanitize_run_summary(s, 120))
            .filter(|s| !s.is_empty());
        if let Some(ref opt) = clean_option
            && !existing.options.is_empty()
            && !existing.options.iter().any(|allowed| allowed == opt)
        {
            return Err(RunActionError::BadRequest(format!(
                "selected_option `{opt}` is not in allowed options"
            )));
        }
        if resp.approved.is_none() && clean_text.is_none() && clean_option.is_none() {
            return Err(RunActionError::BadRequest(
                "human response requires `approved`, `selected_option`, or non-empty `text`"
                    .to_owned(),
            ));
        }

        let wake_payload = WaitWakePayload {
            source: "human".to_owned(),
            approved: resp.approved,
            text: clean_text,
            selected_option: clean_option,
            event_topic: None,
            event_payload: None,
        };
        let payload_json = serde_json::to_string(&wake_payload)
            .map_err(|e| RunActionError::Internal(e.to_string()))?;
        let summary = match (
            wake_payload.approved,
            wake_payload.selected_option.as_deref(),
        ) {
            (Some(true), _) => "Human approved wait".to_owned(),
            (Some(false), _) => "Human declined wait".to_owned(),
            (_, Some(opt)) => format!("Human selected: {opt}"),
            _ => "Human replied to wait".to_owned(),
        };

        let wake_guard = begin_managed_wake(&self.runs, &existing.run_id);
        let Some((wait, run)) = claim_wait_for_wake(
            db.pool(),
            wait_id,
            WaitStatus::Resolved,
            Some(&payload_json),
            &summary,
        )
        .await
        .map_err(|e| RunActionError::Conflict(e.to_string()))?
        else {
            return Err(RunActionError::NotFound(format!(
                "wait `{wait_id}` not found"
            )));
        };

        if let Some(agent) = self.registry.get_running(&run.agent_id) {
            let _ = agent.preempt_session(&run.session_id);
        }
        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        spawn_woken_run_execution(self.runs.clone(), db, run.clone(), wait.clone(), wake_guard);
        Ok((wait, run))
    }

    /// Manually wakes a parked `timer` or `event` wait (or `dag-<run_id>` parent) early.
    pub async fn wake_wait_early(
        &self,
        wait_id: &str,
    ) -> Result<(DurableWaitRecord, AgentRunRecord), RunActionError> {
        if let Some(run_id) = wait_id.trim().strip_prefix("dag-") {
            let run = crate::run_dag::wake_parent_dag_early(&self.runs, run_id).await?;
            let wait = crate::run_dag::synthetic_dag_wait(wait_id, &run, WaitStatus::Resolved);
            return Ok((wait, run));
        }
        self.runs.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let existing = get_durable_wait(db.pool(), wait_id)
            .await
            .map_err(|e| RunActionError::BadRequest(e.to_string()))?
            .ok_or_else(|| RunActionError::NotFound(format!("wait `{wait_id}` not found")))?;
        let wake_payload = WaitWakePayload {
            source: "manual_wake".to_owned(),
            approved: None,
            text: Some("Woken manually by user before deadline/event.".to_owned()),
            selected_option: None,
            event_topic: None,
            event_payload: None,
        };
        let payload_json = serde_json::to_string(&wake_payload)
            .map_err(|e| RunActionError::Internal(e.to_string()))?;
        let wake_guard = begin_managed_wake(&self.runs, &existing.run_id);
        let Some((wait, run)) = claim_wait_for_wake(
            db.pool(),
            wait_id,
            WaitStatus::Resolved,
            Some(&payload_json),
            "Woken manually by user",
        )
        .await
        .map_err(|e| RunActionError::Conflict(e.to_string()))?
        else {
            return Err(RunActionError::NotFound(format!(
                "wait `{wait_id}` not found"
            )));
        };
        if let Some(agent) = self.registry.get_running(&run.agent_id) {
            let _ = agent.preempt_session(&run.session_id);
        }
        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        spawn_woken_run_execution(self.runs.clone(), db, run.clone(), wait.clone(), wake_guard);
        Ok((wait, run))
    }

    /// Cancels a pending wait (or `dag-<run_id>` waiting parent) and its parked run.
    pub async fn cancel_wait(
        &self,
        wait_id: &str,
        reason: &str,
    ) -> Result<(DurableWaitRecord, AgentRunRecord), RunActionError> {
        if let Some(run_id) = wait_id.trim().strip_prefix("dag-") {
            let run = self.runs.cancel_run(run_id).await?;
            let wait = crate::run_dag::synthetic_dag_wait(wait_id, &run, WaitStatus::Cancelled);
            return Ok((wait, run));
        }
        self.runs.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let Some((wait, run)) = cancel_wait_and_run(db.pool(), wait_id, reason)
            .await
            .map_err(|e| RunActionError::Conflict(e.to_string()))?
        else {
            return Err(RunActionError::NotFound(format!(
                "wait `{wait_id}` not found"
            )));
        };
        self.ctx_tokens.release_run_binding(&run.run_id);
        if let Some(agent) = self.registry.get_running(&run.agent_id) {
            let _ = agent.preempt_session(&run.session_id);
        }
        broadcast_attention_changed(
            &self.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        crate::run_dag::on_child_run_settled(
            &self.runs,
            &db,
            &run.run_id,
            crate::run_types::RunStatus::Cancelled,
            Some(reason),
            None,
            None,
        )
        .await;
        Ok((wait, run))
    }

    /// Publishes an authenticated event to `topic`, atomically waking all pending `event` waits
    /// subscribed to that topic.
    pub async fn publish_event(
        &self,
        topic: &str,
        event_payload: Option<Value>,
        source: &str,
    ) -> Result<PublishEventResult, RunActionError> {
        let clean_topic =
            validate_event_topic(topic).map_err(|e| RunActionError::BadRequest(e.to_string()))?;
        self.runs.ensure_boot_reconciled().await;
        let db = self
            .db()
            .await
            .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
        let pending = list_pending_waits_by_topic(db.pool(), &clean_topic, 32)
            .await
            .map_err(|e| RunActionError::Internal(e.to_string()))?;

        let wake_payload = WaitWakePayload {
            source: source.to_owned(),
            approved: None,
            text: None,
            selected_option: None,
            event_topic: Some(clean_topic.clone()),
            event_payload,
        };
        let payload_json = serde_json::to_string(&wake_payload)
            .map_err(|e| RunActionError::Internal(e.to_string()))?;

        let mut woken_runs = Vec::new();
        for w in pending {
            let wake_guard = begin_managed_wake(&self.runs, &w.run_id);
            if let Ok(Some((claimed_wait, claimed_run))) = claim_wait_for_wake(
                db.pool(),
                &w.wait_id,
                WaitStatus::Resolved,
                Some(&payload_json),
                &format!("Event `{clean_topic}` received ({source})"),
            )
            .await
            {
                if let Some(agent) = self.registry.get_running(&claimed_run.agent_id) {
                    let _ = agent.preempt_session(&claimed_run.session_id);
                }
                broadcast_attention_changed(
                    &self.phone_action_tx,
                    Some(&claimed_run.agent_id),
                    Some(&claimed_run.session_id),
                );
                woken_runs.push(claimed_run.run_id.clone());
                spawn_woken_run_execution(
                    self.runs.clone(),
                    db.clone(),
                    claimed_run,
                    claimed_wait,
                    wake_guard,
                );
            }
        }
        Ok(PublishEventResult {
            topic: clean_topic,
            woken_count: woken_runs.len(),
            run_ids: woken_runs,
        })
    }

    /// Manually triggers one due-timer/timeout sweep (used in tests and boot wake checks).
    pub async fn sweep_due_waits_now(&self) -> usize {
        let Some(db) = self.db().await else {
            return 0;
        };
        sweep_due_waits_inner(&db, &self.runs, &self.phone_action_tx).await
    }
}
