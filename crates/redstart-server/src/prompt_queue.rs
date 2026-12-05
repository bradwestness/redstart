use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use serde_json::{Value, json};
use tokio::sync::{Notify, OnceCell, OwnedMutexGuard, Semaphore, broadcast, watch};
use tracing::warn;

use crate::agent::{AgentHandle, SteerTransitionGuard};
use crate::agent_prompt_queue_ext::build_queue_update_frame;
use crate::db::{QueuedPromptRecord, ServerDb};
use crate::mcp::broadcast_client_refresh;
use crate::prompt_queue_dispatch::{
    AttemptResult, DispatchOutcome, LoadSessionOutcome, QueueEarlyExit,
    acquire_lock_unless_preempted, dispatch_single_attempt, early_to_outcome,
    load_session_for_queued_prompt, prepare_queue_dispatch, wait_queue_retry_delay,
};
use crate::prompt_queue_drain_guard::{is_queue_draining_paused, track_inflight_dispatch};
use crate::prompt_queue_store::{
    MAX_QUEUE_SUMMARY_TEXT_CHARS, MAX_QUEUED_GLOBAL, MAX_QUEUED_PER_SESSION,
    list_queued_prompt_summaries, list_queued_session_ids, pop_next_queued_prompt, requeue_prompt,
    requeue_prompt_bounded, truncate_chars,
};
use crate::registry::AgentRegistry;
use crate::server::RouterState;

const QUEUE_POLL_INTERVAL: Duration = Duration::from_millis(1200);
const BUSY_RETRY_DELAYS_MS: [u64; 8] = [250, 400, 650, 1000, 1400, 1800, 2200, 2800];
const MAX_SESSION_LOCKS: usize = 128;
const MAX_CONCURRENT_STEERS: usize = 64;
const MAX_CONCURRENT_DRAINS: usize = 32;
const MAX_PROMPT_REQUEUES: i64 = 3;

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
    steer_permits: Arc<Semaphore>,
    drain_permits: Arc<Semaphore>,
}

impl PromptQueueHandle {
    /// Spawns the host-side background prompt queue watcher.
    #[must_use]
    pub fn spawn(
        reg: AgentRegistry,
        tx: broadcast::Sender<String>,
        db: Arc<OnceCell<ServerDb>>,
    ) -> Self {
        Self::spawn_with_wake(reg, tx, db, Arc::new(Notify::new()))
    }

    /// Spawns the background prompt queue watcher sharing a `Notify` wake handle.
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
            steer_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_STEERS)),
            drain_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_DRAINS)),
        };
        let bg = handle.clone();
        tokio::spawn(bg.drain_loop());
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
            if is_queue_draining_paused() {
                continue;
            }
            let Some(db) = self.get_db().await else {
                continue;
            };
            let Ok(session_ids) = list_queued_session_ids(db.pool()).await else {
                continue;
            };
            for sid in session_ids {
                let Ok(drain_permit) = Arc::clone(&self.drain_permits).try_acquire_owned() else {
                    break;
                };
                if self.registry.has_active_turn(&sid) || self.registry.has_active_load(&sid) {
                    continue;
                }
                let Ok(guard) = self.session_lock(&sid).try_lock_owned() else {
                    continue;
                };
                if self.registry.has_active_turn(&sid) || self.registry.has_active_load(&sid) {
                    continue;
                }
                if let Ok(Some(item)) = pop_next_queued_prompt(db.pool(), &sid).await {
                    let agent = self.resolve_agent(&item.agent_id);
                    if !agent.is_running() || agent.has_active_load(&sid) {
                        let _ = requeue_prompt(db.pool(), &item).await;
                        continue;
                    }
                    // Subscribe to preemption BEFORE reserving ActiveTurnTracker (Dekker ordering
                    // with `spawn_send_now`'s begin_steer_transition -> preempt_and_subscribe).
                    let preempt = agent.subscribe_preempt(&sid);
                    let Some(dispatch_guard) = agent.try_begin_dispatch_reservation(&sid) else {
                        let _ = requeue_prompt(db.pool(), &item).await;
                        continue;
                    };
                    self.broadcast_queue_update_with_db(&db, &sid).await;
                    let runner = self.clone();
                    let db_clone = db.clone();
                    tokio::spawn(async move {
                        let _permit = drain_permit;
                        runner
                            .dispatch_item(&db_clone, item, false, preempt, guard, dispatch_guard)
                            .await;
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

    fn send_phone_action(&self, params: &Value) {
        let frame =
            json!({ "jsonrpc": "2.0", "method": "redstart/phone_action", "params": params });
        let _ = self.phone_action_tx.send(frame.to_string());
    }

    pub(crate) fn broadcast_queue_update(&self, session_id: &str) {
        self.send_phone_action(&json!({ "action": "refresh_queue", "sessionId": session_id }));
    }

    pub(crate) async fn broadcast_queue_update_with_db(&self, db: &ServerDb, session_id: &str) {
        if let Ok(items) = list_queued_prompt_summaries(db.pool(), Some(session_id)).await {
            let acp_frame = build_queue_update_frame(session_id, &items);
            let _ = self.phone_action_tx.send(acp_frame);
        }
        self.broadcast_queue_update(session_id);
    }

    fn resolve_agent(&self, agent_id: &str) -> AgentHandle {
        match agent_id.trim() {
            "" | "default" => self.registry.default_agent(),
            trimmed => self
                .registry
                .get_or_spawn(trimmed)
                .unwrap_or_else(|| self.registry.default_agent()),
        }
    }

    /// Preempts any in-flight turn or previous queue/steer waiter on `item.session_id` BEFORE
    /// acquiring `session_lock` so an interrupt/steer never deadlocks behind a running turn.
    /// Returns `false` if the global concurrent steer cap is reached.
    pub(crate) fn spawn_send_now(&self, db: ServerDb, item: QueuedPromptRecord) -> bool {
        let Ok(steer_permit) = Arc::clone(&self.steer_permits).try_acquire_owned() else {
            return false;
        };
        let runner = self.clone();
        let agent = runner.resolve_agent(&item.agent_id);
        let sid = item.session_id.clone();
        // Acquire ActiveTurnTracker guard BEFORE bumping preemption generation (Dekker ordering
        // with `drain_loop`'s subscribe_preempt -> try_begin_dispatch_reservation).
        let steer_guard = agent.begin_steer_transition(&sid);
        let (my_preempt_gen, mut preempt_rx) = agent.preempt_and_subscribe(&sid);
        let lock = runner.session_lock(&sid);
        tokio::spawn(async move {
            let _permit = steer_permit;
            let ready_guard = if *preempt_rx.borrow() == my_preempt_gen
                && agent.send_cancel_if_preempt_gen(&sid, my_preempt_gen).await
            {
                acquire_lock_unless_preempted(&lock, &mut preempt_rx, my_preempt_gen).await
            } else {
                None
            };
            let Some(guard) = ready_guard else {
                drop(steer_guard);
                broadcast_client_refresh(&runner.phone_action_tx, "refresh_sessions");
                return;
            };
            runner
                .dispatch_item(
                    &db,
                    item,
                    true,
                    (my_preempt_gen, preempt_rx),
                    guard,
                    steer_guard,
                )
                .await;
        });
        true
    }

    fn broadcast_dispatched_user_turn(&self, item: &QueuedPromptRecord) {
        let text = truncate_chars(&item.text, MAX_QUEUE_SUMMARY_TEXT_CHARS);
        self.send_phone_action(&json!({
            "action": "queued_dispatched", "queueId": item.id, "sessionId": item.session_id,
            "text": text, "displayLabel": item.display_label, "attachmentCount": item.attachment_count
        }));
    }

    fn broadcast_steer_failed(&self, item: &QueuedPromptRecord, error: &str) {
        self.send_phone_action(&json!({
            "action": "steer_failed", "queueId": item.id, "sessionId": item.session_id, "error": error
        }));
    }

    async fn persist_requeue(&self, db: &ServerDb, item: &QueuedPromptRecord) -> bool {
        if !item.id.starts_with("steer-") {
            return requeue_prompt(db.pool(), item).await.is_ok();
        }
        match requeue_prompt_bounded(db.pool(), item, MAX_QUEUED_PER_SESSION, MAX_QUEUED_GLOBAL)
            .await
        {
            Ok(()) => true,
            Err(err) => {
                if let Some(msg) = err.client_message() {
                    self.broadcast_steer_failed(item, msg);
                } else {
                    warn!(queue_id = %item.id, ?err, "Failed bounded requeue of steer prompt");
                }
                false
            }
        }
    }

    async fn dispatch_item(
        &self,
        db: &ServerDb,
        mut item: QueuedPromptRecord,
        cancel_first: bool,
        preempt: (u64, watch::Receiver<u64>),
        session_guard: OwnedMutexGuard<()>,
        transition_guard: SteerTransitionGuard,
    ) {
        let _inflight = track_inflight_dispatch();
        let sid = item.session_id.clone();
        let agent = self.resolve_agent(&item.agent_id);
        let outcome = self
            .run_prompt_on_agent(
                db,
                &agent,
                &mut item,
                cancel_first,
                preempt,
                &transition_guard,
            )
            .await;
        let mut requeued = false;
        if let DispatchOutcome::Requeue { count_failure } = outcome {
            let count = count_failure && !is_queue_draining_paused();
            if count {
                item.requeue_count += 1;
            }
            if count && item.requeue_count > MAX_PROMPT_REQUEUES {
                warn!(queue_id = %item.id, session_id = %sid, "Queued prompt exceeded max requeue attempts");
                self.broadcast_steer_failed(
                    &item,
                    "Queued prompt failed after maximum retry attempts",
                );
            } else {
                requeued = self.persist_requeue(db, &item).await;
            }
        }
        if requeued && !cancel_first {
            transition_guard.clear_suppressed_finish();
        }
        // Release active-turn reservation and session lock BEFORE broadcasting/waking `drain_loop`.
        drop(transition_guard);
        drop(session_guard);

        self.broadcast_queue_update_with_db(db, &sid).await;
        broadcast_client_refresh(&self.phone_action_tx, "refresh_sessions");
        if matches!(outcome, DispatchOutcome::Done) {
            self.notify_change();
        }
    }

    async fn run_prompt_on_agent(
        &self,
        db: &ServerDb,
        agent: &AgentHandle,
        item: &mut QueuedPromptRecord,
        cancel_first: bool,
        (my_preempt_gen, mut preempt_rx): (u64, watch::Receiver<u64>),
        transition_guard: &SteerTransitionGuard,
    ) -> DispatchOutcome {
        let seq = self.req_counter.fetch_add(1, Ordering::Relaxed);
        let mut gen_rx = agent.child_generation();
        let start_gen = *gen_rx.borrow_and_update();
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
            return early_to_outcome(early);
        }

        let blocks: Vec<Value> = serde_json::from_str(&item.blocks_json)
            .ok()
            .filter(|v: &Vec<Value>| !v.is_empty())
            .unwrap_or_else(|| vec![json!({ "type": "text", "text": item.text })]);
        let mut notified_clients = item.dispatched_once;
        let mut reloaded_missing = false;
        let mut cancel_sweeps = 0u8;

        for (attempt, delay_ms) in std::iter::once(0u64)
            .chain(BUSY_RETRY_DELAYS_MS)
            .enumerate()
        {
            if let Some(early) = wait_queue_retry_delay(
                delay_ms,
                cancel_first,
                &mut preempt_rx,
                my_preempt_gen,
                &mut gen_rx,
                start_gen,
                &item.id,
            )
            .await
            {
                return early_to_outcome(early);
            }
            let id_attempt = attempt + usize::from(item.dispatched_once);
            let req_id = format!("qprompt-{seq}-{id_attempt}");
            let res = dispatch_single_attempt(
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
                Some(transition_guard),
                |it| self.broadcast_dispatched_user_turn(it),
                |it, msg| self.broadcast_steer_failed(it, msg),
            )
            .await;
            if let Some(outcome) = self
                .resolve_attempt_result(
                    db,
                    agent,
                    item,
                    cancel_first,
                    seq,
                    &mut gen_rx,
                    &mut preempt_rx,
                    start_gen,
                    my_preempt_gen,
                    &mut reloaded_missing,
                    &mut cancel_sweeps,
                    res,
                )
                .await
            {
                return outcome;
            }
        }
        warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt busy retries exhausted; re-queueing");
        DispatchOutcome::Requeue {
            count_failure: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_attempt_result(
        &self,
        db: &ServerDb,
        agent: &AgentHandle,
        item: &QueuedPromptRecord,
        cancel_first: bool,
        seq: u64,
        gen_rx: &mut watch::Receiver<u64>,
        preempt_rx: &mut watch::Receiver<u64>,
        start_gen: u64,
        my_preempt_gen: u64,
        reloaded_missing: &mut bool,
        cancel_sweeps: &mut u8,
        res: AttemptResult,
    ) -> Option<DispatchOutcome> {
        let preempt_outcome = || {
            early_to_outcome(QueueEarlyExit::Preempted {
                requeue: !cancel_first,
            })
        };
        let requeue = DispatchOutcome::Requeue {
            count_failure: true,
        };
        match res {
            AttemptResult::Done => Some(DispatchOutcome::Done),
            AttemptResult::Preempted => Some(DispatchOutcome::Preempted),
            AttemptResult::PreemptedBeforeSend => Some(preempt_outcome()),
            AttemptResult::Requeue => Some(requeue),
            AttemptResult::RetryBusy => None,
            AttemptResult::CancelSwept => {
                *cancel_sweeps += 1;
                (*cancel_sweeps > 2).then(|| {
                    warn!(queue_id = %item.id, "Prompt cancelled repeatedly after steer");
                    DispatchOutcome::Done
                })
            }
            AttemptResult::SessionNotFound => {
                if *preempt_rx.borrow() != my_preempt_gen {
                    return Some(preempt_outcome());
                }
                if *reloaded_missing {
                    warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt session still not found after reload");
                    self.broadcast_steer_failed(item, "Session not found after reload");
                    return Some(DispatchOutcome::Done);
                }
                *reloaded_missing = true;
                match load_session_for_queued_prompt(
                    db,
                    agent,
                    gen_rx,
                    preempt_rx,
                    item,
                    seq,
                    start_gen,
                    my_preempt_gen,
                )
                .await
                {
                    LoadSessionOutcome::Ready => None,
                    LoadSessionOutcome::Preempted => Some(preempt_outcome()),
                    LoadSessionOutcome::ChildRestarted => Some(requeue),
                }
            }
        }
    }
}
