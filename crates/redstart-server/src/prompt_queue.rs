use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use serde_json::{Value, json};
use tokio::sync::{Notify, OnceCell, broadcast, watch};
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::agent_prompt_queue_ext::build_queue_update_frame;
use crate::agent_rpc_waiter::{
    PromptOutcome, await_queue_rpc_reply, load_session_for_queued_prompt, prepare_queue_dispatch,
    wait_queue_retry_delay,
};
use crate::db::{QueuedPromptRecord, ServerDb};
use crate::mcp::broadcast_client_refresh;
use crate::prompt_queue_store::{
    list_queued_prompts, list_queued_session_ids, pop_next_queued_prompt, requeue_prompt,
};
use crate::registry::AgentRegistry;
use crate::server::RouterState;

const QUEUE_POLL_INTERVAL: Duration = Duration::from_millis(1200);
const BUSY_RETRY_DELAYS_MS: [u64; 8] = [250, 400, 650, 1000, 1400, 1800, 2200, 2800];
const CANCEL_SWEEP_RETRY_WINDOW: Duration = Duration::from_millis(2500);
const MAX_SESSION_LOCKS: usize = 128;

/// Builds the Axum sub-router for host-side `SQLite` prompt queue APIs.
pub(crate) fn routes() -> Router<RouterState> {
    crate::prompt_queue_routes::routes()
}

/// Persistent SQLite-backed prompt queue drainer running on `redstart-server`.
#[derive(Clone)]
pub struct PromptQueueHandle {
    registry: AgentRegistry,
    phone_action_tx: broadcast::Sender<String>,
    db_cell: Arc<OnceCell<ServerDb>>,
    wake: Arc<Notify>,
    session_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    req_counter: Arc<AtomicU64>,
}

impl PromptQueueHandle {
    /// Spawns the host-side background prompt queue watcher.
    #[must_use]
    pub fn spawn(
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        db_cell: Arc<OnceCell<ServerDb>>,
    ) -> Self {
        Self::spawn_with_wake(registry, phone_action_tx, db_cell, Arc::new(Notify::new()))
    }

    /// Spawns the host-side background prompt queue watcher sharing a `Notify` wake handle
    /// (e.g. triggered immediately by `indexer` when an active turn finishes).
    #[must_use]
    pub fn spawn_with_wake(
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        db_cell: Arc<OnceCell<ServerDb>>,
        wake: Arc<Notify>,
    ) -> Self {
        let handle = Self {
            registry,
            phone_action_tx,
            db_cell,
            wake,
            session_locks: Arc::new(Mutex::new(HashMap::new())),
            req_counter: Arc::new(AtomicU64::new(1)),
        };
        let bg = handle.clone();
        tokio::spawn(async move {
            bg.drain_loop().await;
        });
        handle
    }

    /// Wakes the drainer immediately (e.g. after a turn finishes or a prompt is enqueued).
    pub fn notify_change(&self) {
        self.wake.notify_one();
    }

    async fn get_db(&self) -> Option<ServerDb> {
        self.db_cell
            .get_or_try_init(|| async {
                let path = ServerDb::default_path();
                match ServerDb::open(&path).await {
                    Ok(db) => Ok(db),
                    Err(err) => {
                        warn!(error = %err, "PromptQueue failed opening persistent DB; using in-memory");
                        ServerDb::open_in_memory().await
                    }
                }
            })
            .await
            .ok()
            .cloned()
    }

    async fn drain_loop(self) {
        let mut interval = tokio::time::interval(QUEUE_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = self.wake.notified() => {}
            }
            let Some(db) = self.get_db().await else {
                continue;
            };
            let Ok(session_ids) = list_queued_session_ids(db.pool()).await else {
                continue;
            };
            if session_ids.is_empty() {
                continue;
            }
            let active_sids: HashSet<String> = self
                .registry
                .active_turns()
                .into_iter()
                .map(|t| t.session_id)
                .collect();

            for sid in session_ids {
                if active_sids.contains(&sid) {
                    continue;
                }
                let Ok(guard) = self.session_lock(&sid).try_lock_owned() else {
                    continue;
                };
                if let Ok(Some(item)) = pop_next_queued_prompt(db.pool(), &sid).await {
                    self.broadcast_queue_update_with_db(&db, &sid).await;
                    let runner = self.clone();
                    let db_clone = db.clone();
                    tokio::spawn(async move {
                        let _guard = guard;
                        runner.dispatch_item(&db_clone, item, false, None).await;
                    });
                }
            }
        }
    }

    fn session_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .session_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= MAX_SESSION_LOCKS {
            guard.retain(|_, lock| Arc::strong_count(lock) > 1 || lock.try_lock().is_err());
        }
        Arc::clone(
            guard
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    pub(crate) fn broadcast_queue_update(&self, session_id: &str) {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": { "action": "refresh_queue", "sessionId": session_id }
        });
        let _ = self.phone_action_tx.send(frame.to_string());
    }

    pub(crate) async fn broadcast_queue_update_with_db(&self, db: &ServerDb, session_id: &str) {
        if let Ok(items) = list_queued_prompts(db.pool(), Some(session_id)).await {
            let acp_frame = build_queue_update_frame(session_id, &items);
            let _ = self.phone_action_tx.send(acp_frame);
        }
        self.broadcast_queue_update(session_id);
    }

    fn resolve_agent(&self, agent_id: &str) -> AgentHandle {
        let trimmed = agent_id.trim();
        if trimmed.is_empty() || trimmed == "default" {
            self.registry.default_agent()
        } else {
            self.registry
                .get_or_spawn(trimmed)
                .unwrap_or_else(|| self.registry.default_agent())
        }
    }

    /// Preempts any in-flight turn or previous queue/steer waiter on `item.session_id` BEFORE
    /// acquiring `session_lock` so an interrupt/steer never deadlocks behind a running turn.
    pub(crate) fn spawn_send_now(&self, db: ServerDb, item: QueuedPromptRecord) {
        let runner = self.clone();
        let agent = runner.resolve_agent(&item.agent_id);
        let sid = item.session_id.clone();
        // Bump preemption generation & keep `has_active_turn(sid) == true` synchronously BEFORE
        // spawning so neither `drain_loop` nor another WS frame sees a false idle gap.
        let my_preempt_gen = agent.preempt_session(&sid);
        let steer_guard = agent.begin_steer_transition(&sid);
        let lock = runner.session_lock(&sid);
        tokio::spawn(async move {
            let _steer_guard = steer_guard;
            // Send session/cancel IMMEDIATELY before awaiting `session_lock` so any active
            // agent turn unwinds right away instead of blocking up to 600s!
            let cancel_req = json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": sid }
            })
            .to_string();
            let _ = agent.send_line(cancel_req).await;

            let _guard = lock.lock_owned().await;
            runner
                .dispatch_item(&db, item, true, Some(my_preempt_gen))
                .await;
        });
    }

    fn broadcast_dispatched_user_turn(&self, item: &QueuedPromptRecord) {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "queued_dispatched",
                "queueId": item.id,
                "sessionId": item.session_id,
                "text": item.text,
                "displayLabel": item.display_label,
                "attachmentCount": item.attachment_count
            }
        });
        let _ = self.phone_action_tx.send(frame.to_string());
    }

    fn broadcast_steer_failed(&self, item: &QueuedPromptRecord, error: &str) {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "steer_failed",
                "queueId": item.id,
                "sessionId": item.session_id,
                "error": error
            }
        });
        let _ = self.phone_action_tx.send(frame.to_string());
    }

    async fn dispatch_item(
        &self,
        db: &ServerDb,
        item: QueuedPromptRecord,
        cancel_first: bool,
        expected_preempt_gen: Option<u64>,
    ) {
        let sid = item.session_id.clone();
        let agent = self.resolve_agent(&item.agent_id);
        let (requeue, preempted) = self
            .run_prompt_on_agent(db, &agent, &item, cancel_first, expected_preempt_gen)
            .await;
        if requeue && !preempted {
            let _ = requeue_prompt(db.pool(), &item).await;
        }
        self.broadcast_queue_update_with_db(db, &sid).await;
        broadcast_client_refresh(&self.phone_action_tx, "refresh_sessions");
        if !requeue && !preempted {
            self.notify_change();
        }
    }

    /// Returns `(should_requeue, was_preempted)`.
    async fn run_prompt_on_agent(
        &self,
        db: &ServerDb,
        agent: &AgentHandle,
        item: &QueuedPromptRecord,
        cancel_first: bool,
        expected_preempt_gen: Option<u64>,
    ) -> (bool, bool) {
        let seq = self.req_counter.fetch_add(1, Ordering::Relaxed);
        let mut gen_rx = agent.child_generation();
        let start_gen = *gen_rx.borrow_and_update();
        let (sub_gen, mut preempt_rx) = agent.subscribe_preempt(&item.session_id);
        let my_preempt_gen = expected_preempt_gen.unwrap_or(sub_gen);
        if let Some(early) = prepare_queue_dispatch(
            agent,
            item,
            cancel_first,
            seq,
            &mut gen_rx,
            start_gen,
            &mut preempt_rx,
            my_preempt_gen,
        )
        .await
        {
            return early;
        }

        let blocks: Vec<Value> = serde_json::from_str(&item.blocks_json)
            .ok()
            .filter(|v: &Vec<Value>| !v.is_empty())
            .unwrap_or_else(|| vec![json!({ "type": "text", "text": item.text })]);
        let mut notified_clients = false;
        let mut reloaded_missing = false;
        let mut cancel_sweeps = 0u8;

        for (attempt, delay_ms) in std::iter::once(0u64)
            .chain(BUSY_RETRY_DELAYS_MS)
            .enumerate()
        {
            if let Some(early) = wait_queue_retry_delay(
                delay_ms,
                &mut preempt_rx,
                my_preempt_gen,
                &mut gen_rx,
                start_gen,
                &item.id,
            )
            .await
            {
                return early;
            }
            let req_id = format!("qprompt-{seq}-{attempt}");
            match self
                .dispatch_attempt(
                    agent,
                    &mut gen_rx,
                    &mut preempt_rx,
                    item,
                    &blocks,
                    &req_id,
                    attempt,
                    start_gen,
                    my_preempt_gen,
                    &mut notified_clients,
                )
                .await
            {
                AttemptResult::Done => return (false, false),
                AttemptResult::Preempted => return (false, true),
                AttemptResult::Requeue => return (true, false),
                AttemptResult::RetryBusy => {}
                AttemptResult::CancelSwept => {
                    cancel_sweeps += 1;
                    if cancel_sweeps > 2 {
                        warn!(queue_id = %item.id, "Prompt cancelled repeatedly after steer");
                        return (false, false);
                    }
                }
                AttemptResult::SessionNotFound => {
                    if reloaded_missing {
                        warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt session still not found after reload");
                        self.broadcast_steer_failed(item, "Session not found after reload");
                        return (false, false);
                    }
                    reloaded_missing = true;
                    if !load_session_for_queued_prompt(db, agent, &mut gen_rx, item, seq, start_gen)
                        .await
                    {
                        return (true, false);
                    }
                }
            }
        }
        warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt busy retries exhausted; re-queueing");
        (true, false)
    }

    #[allow(clippy::too_many_arguments)]
    async fn dispatch_attempt(
        &self,
        agent: &AgentHandle,
        gen_rx: &mut watch::Receiver<u64>,
        preempt_rx: &mut watch::Receiver<u64>,
        item: &QueuedPromptRecord,
        blocks: &[Value],
        req_id: &str,
        attempt: usize,
        start_gen: u64,
        my_preempt_gen: u64,
        notified_clients: &mut bool,
    ) -> AttemptResult {
        let prompt_req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/prompt",
            "params": { "sessionId": item.session_id, "prompt": blocks }
        })
        .to_string();
        info!(queue_id = %item.id, session_id = %item.session_id, attempt, "Dispatching host-queued prompt");
        let rpc_rx = agent.register_internal_rpc(req_id);
        let dispatch_started = tokio::time::Instant::now();
        if let Err(err) = agent.send_line(prompt_req).await {
            agent.remove_internal_rpc(req_id);
            warn!(queue_id = %item.id, error = %err, "Failed sending queued prompt; re-queueing");
            return AttemptResult::Requeue;
        }
        if !*notified_clients {
            self.broadcast_dispatched_user_turn(item);
            *notified_clients = true;
        }
        match await_queue_rpc_reply(
            agent,
            rpc_rx,
            gen_rx,
            preempt_rx,
            req_id,
            start_gen,
            my_preempt_gen,
            Duration::from_secs(600),
        )
        .await
        {
            PromptOutcome::Done(stop_reason) => {
                let swept_by_prior_cancel = stop_reason.as_deref().is_some_and(|r| {
                    r.eq_ignore_ascii_case("cancelled") || r.eq_ignore_ascii_case("canceled")
                }) && dispatch_started.elapsed()
                    < CANCEL_SWEEP_RETRY_WINDOW
                    && *preempt_rx.borrow() == my_preempt_gen;
                if swept_by_prior_cancel {
                    warn!(queue_id = %item.id, req_id, "Queued/steered prompt was immediately cancelled by prior turn's cancel; retrying");
                    AttemptResult::CancelSwept
                } else {
                    AttemptResult::Done
                }
            }
            PromptOutcome::Busy => AttemptResult::RetryBusy,
            PromptOutcome::SessionNotFound => AttemptResult::SessionNotFound,
            PromptOutcome::ChildRestarted => AttemptResult::Requeue,
            PromptOutcome::Preempted => AttemptResult::Preempted,
            PromptOutcome::Failed(msg) => {
                warn!(queue_id = %item.id, error = %msg, "Queued prompt failed");
                self.broadcast_steer_failed(item, &msg);
                AttemptResult::Done
            }
        }
    }
}

enum AttemptResult {
    Done,
    Preempted,
    RetryBusy,
    CancelSwept,
    SessionNotFound,
    Requeue,
}
