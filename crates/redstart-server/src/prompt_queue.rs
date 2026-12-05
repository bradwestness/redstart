use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use serde_json::{Value, json};
use tokio::sync::{Notify, OnceCell, broadcast};
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::agent_prompt_queue_ext::build_queue_update_frame;
use crate::db::{QueuedPromptRecord, ServerDb};
use crate::mcp::broadcast_client_refresh;
use crate::prompt_queue_store::{
    list_queued_prompts, list_queued_session_ids, pop_next_queued_prompt, requeue_prompt,
};
use crate::registry::AgentRegistry;
use crate::server::RouterState;

const QUEUE_POLL_INTERVAL: Duration = Duration::from_millis(1200);
const BUSY_RETRY_DELAYS_MS: [u64; 6] = [300, 500, 800, 1200, 1600, 2200];

/// Builds the Axum sub-router for host-side `SQLite` prompt queue APIs.
pub(crate) fn routes() -> Router<RouterState> {
    crate::prompt_queue_routes::routes()
}

/// Persistent SQLite-backed prompt queue drainer running on `redstart-server`.
///
/// Dispatches queued follow-up prompts automatically as soon as a session's active turn ends,
/// even when clients switch sessions, background the mobile app, or disconnect completely.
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
        let handle = Self {
            registry,
            phone_action_tx,
            db_cell,
            wake: Arc::new(Notify::new()),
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
                        runner.dispatch_item(&db_clone, item, false).await;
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
        Arc::clone(
            guard
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    pub(crate) fn broadcast_queue_update(&self, session_id: &str) {
        let frame = json!({"jsonrpc": "2.0", "method": "redstart/phone_action", "params": { "action": "refresh_queue", "sessionId": session_id }});
        let _ = self.phone_action_tx.send(frame.to_string());
    }

    pub(crate) async fn broadcast_queue_update_with_db(&self, db: &ServerDb, session_id: &str) {
        if let Ok(items) = list_queued_prompts(db.pool(), Some(session_id)).await {
            let acp_frame = build_queue_update_frame(session_id, &items);
            let _ = self.phone_action_tx.send(acp_frame);
        }
        self.broadcast_queue_update(session_id);
    }

    pub(crate) fn spawn_send_now(&self, db: ServerDb, item: QueuedPromptRecord) {
        let runner = self.clone();
        let lock = runner.session_lock(&item.session_id);
        tokio::spawn(async move {
            let _guard = lock.lock_owned().await;
            runner.dispatch_item(&db, item, true).await;
        });
    }

    fn broadcast_dispatched_user_turn(&self, item: &QueuedPromptRecord) {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": { "action": "queued_dispatched", "sessionId": item.session_id, "text": item.text, "displayLabel": item.display_label, "attachmentCount": item.attachment_count }
        });
        let _ = self.phone_action_tx.send(frame.to_string());
    }

    async fn dispatch_item(&self, db: &ServerDb, item: QueuedPromptRecord, cancel_first: bool) {
        let sid = item.session_id.clone();
        let agent = if item.agent_id.trim().is_empty() {
            Some(self.registry.default_agent())
        } else {
            self.registry
                .get_or_spawn(item.agent_id.trim())
                .or_else(|| Some(self.registry.default_agent()))
        };

        let mut requeue = false;
        if let Some(agent_handle) = agent {
            requeue = self
                .run_prompt_on_agent(&agent_handle, &item, cancel_first)
                .await;
        }
        if requeue {
            let _ = requeue_prompt(db.pool(), &item).await;
        }
        self.broadcast_queue_update_with_db(db, &sid).await;
        broadcast_client_refresh(&self.phone_action_tx, "refresh_sessions");
        if !requeue {
            self.notify_change();
        }
    }

    /// Returns `true` if the prompt could not be accepted transiently and should be re-queued.
    async fn run_prompt_on_agent(
        &self,
        agent: &AgentHandle,
        item: &QueuedPromptRecord,
        cancel_first: bool,
    ) -> bool {
        let seq = self.req_counter.fetch_add(1, Ordering::Relaxed);
        let mut rx = agent.subscribe();
        let mut gen_rx = agent.child_generation();
        let start_gen = *gen_rx.borrow_and_update();
        if !prepare_agent_for_queued_prompt(
            agent,
            &mut rx,
            &mut gen_rx,
            item,
            seq,
            cancel_first,
            start_gen,
        )
        .await
        {
            warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt setup failed; re-queueing");
            return true;
        }

        let blocks: Vec<Value> = serde_json::from_str(&item.blocks_json)
            .ok()
            .filter(|v: &Vec<Value>| !v.is_empty())
            .unwrap_or_else(|| vec![json!({ "type": "text", "text": item.text })]);

        let mut notified_clients = false;
        let mut reloaded_missing_session = false;
        for (attempt, delay_ms) in std::iter::once(0u64)
            .chain(BUSY_RETRY_DELAYS_MS)
            .enumerate()
        {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            if *gen_rx.borrow() != start_gen {
                warn!(queue_id = %item.id, "Agent restarted before queued prompt dispatch; re-queueing");
                return true;
            }
            let req_id = format!("qprompt-{seq}-{attempt}");
            match self
                .dispatch_attempt(
                    agent,
                    &mut rx,
                    &mut gen_rx,
                    item,
                    &blocks,
                    &req_id,
                    attempt,
                    start_gen,
                    &mut notified_clients,
                )
                .await
            {
                AttemptResult::Done => return false,
                AttemptResult::Requeue => return true,
                AttemptResult::RetryBusy => {}
                AttemptResult::SessionNotFound => {
                    if reloaded_missing_session {
                        warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt session still not found after reload");
                        return false;
                    }
                    reloaded_missing_session = true;
                    if !load_session_for_queued_prompt(
                        agent,
                        &mut rx,
                        &mut gen_rx,
                        item,
                        seq,
                        start_gen,
                    )
                    .await
                    {
                        return true;
                    }
                }
            }
        }
        warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt busy retries exhausted; re-queueing");
        true
    }

    #[allow(clippy::too_many_arguments)]
    async fn dispatch_attempt(
        &self,
        agent: &AgentHandle,
        rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
        gen_rx: &mut tokio::sync::watch::Receiver<u64>,
        item: &QueuedPromptRecord,
        blocks: &[Value],
        req_id: &str,
        attempt: usize,
        start_gen: u64,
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
        if let Err(err) = agent.send_line(prompt_req).await {
            warn!(queue_id = %item.id, error = %err, "Failed sending queued prompt; re-queueing");
            return AttemptResult::Requeue;
        }
        if !*notified_clients {
            self.broadcast_dispatched_user_turn(item);
            *notified_clients = true;
        }
        match await_prompt_reply(rx, gen_rx, req_id, start_gen, Duration::from_secs(600)).await {
            PromptOutcome::Done => AttemptResult::Done,
            PromptOutcome::Busy => AttemptResult::RetryBusy,
            PromptOutcome::SessionNotFound => AttemptResult::SessionNotFound,
            PromptOutcome::Failed(msg) => {
                warn!(queue_id = %item.id, error = %msg, "Queued prompt failed");
                AttemptResult::Done
            }
        }
    }
}

enum AttemptResult {
    Done,
    RetryBusy,
    SessionNotFound,
    Requeue,
}

async fn prepare_agent_for_queued_prompt(
    agent: &AgentHandle,
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut tokio::sync::watch::Receiver<u64>,
    item: &QueuedPromptRecord,
    seq: u64,
    cancel_first: bool,
    start_gen: u64,
) -> bool {
    if cancel_first {
        let cancel_req = json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": item.session_id }
        })
        .to_string();
        let _ = agent.send_line(cancel_req).await;
        // Wait briefly for the cancelled turn to settle rather than immediately
        // re-sending session/load (which triggers a jarring full history replay).
        let deadline = tokio::time::Instant::now() + Duration::from_millis(600);
        while agent.has_active_turn(&item.session_id)
            && tokio::time::Instant::now() < deadline
            && *gen_rx.borrow() == start_gen
        {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
    let init_id = format!("qinit-{seq}");
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": init_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "redstart-server", "version": env!("CARGO_PKG_VERSION") }
        }
    })
    .to_string();
    if agent.try_handle_initialize(&init_req).is_none() {
        if agent.send_line(init_req).await.is_err() {
            return false;
        }
        if !matches!(
            await_prompt_reply(rx, gen_rx, &init_id, start_gen, Duration::from_secs(15)).await,
            PromptOutcome::Done
        ) {
            return false;
        }
    }
    *gen_rx.borrow() == start_gen
}

async fn load_session_for_queued_prompt(
    agent: &AgentHandle,
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut tokio::sync::watch::Receiver<u64>,
    item: &QueuedPromptRecord,
    seq: u64,
    start_gen: u64,
) -> bool {
    let cwd = if item.cwd.trim().is_empty() {
        "."
    } else {
        item.cwd.trim()
    };
    let load_id = format!("qload-{seq}");
    let load_req = json!({
        "jsonrpc": "2.0",
        "id": load_id,
        "method": "session/load",
        "params": { "sessionId": item.session_id, "cwd": cwd, "mcpServers": [] }
    })
    .to_string();
    if agent.try_handle_active_session_load(&load_req).is_none()
        && agent.send_line(load_req).await.is_ok()
    {
        let _ = await_prompt_reply(rx, gen_rx, &load_id, start_gen, Duration::from_secs(20)).await;
    }
    *gen_rx.borrow() == start_gen
}

enum PromptOutcome {
    Done,
    Busy,
    SessionNotFound,
    Failed(String),
}

async fn await_prompt_reply(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut tokio::sync::watch::Receiver<u64>,
    req_id: &str,
    start_gen: u64,
    timeout: Duration,
) -> PromptOutcome {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if *gen_rx.borrow() != start_gen {
            return PromptOutcome::Failed("agent child process restarted".to_owned());
        }
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return PromptOutcome::Failed("timed out waiting for queued prompt".to_owned());
        }
        let frame_res = tokio::select! {
            res = tokio::time::timeout(rem, rx.recv()) => res,
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    return PromptOutcome::Failed("agent child process restarted".to_owned());
                }
                continue;
            }
        };
        match frame_res {
            Ok(Ok(frame)) => {
                let Ok(val) = serde_json::from_str::<Value>(&frame.line) else {
                    continue;
                };
                if val.get("id").and_then(Value::as_str) != Some(req_id) {
                    continue;
                }
                if let Some(err) = val.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("prompt error")
                        .to_ascii_lowercase();
                    if msg.contains("session not found")
                        || msg.contains("unknown session")
                        || msg.contains("not loaded")
                    {
                        return PromptOutcome::SessionNotFound;
                    }
                    if msg.contains("cancel")
                        || msg.contains("busy")
                        || msg.contains("in progress")
                        || msg.contains("already running")
                        || msg.contains("wait for it to finish")
                    {
                        return PromptOutcome::Busy;
                    }
                    return PromptOutcome::Failed(msg);
                }
                return PromptOutcome::Done;
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return PromptOutcome::Failed("agent broadcast closed".to_owned());
            }
            Err(_) => {
                return PromptOutcome::Failed("timed out waiting for queued prompt".to_owned());
            }
        }
    }
}
