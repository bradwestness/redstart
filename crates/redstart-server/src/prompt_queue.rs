use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, OnceCell, broadcast};
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::db::{QueuedPromptRecord, ServerDb};
use crate::mcp::broadcast_client_refresh;
use crate::prompt_queue_store::{
    EnqueuePromptInput, build_queue_label, enqueue_prompt, list_queued_prompts,
    list_queued_session_ids, pop_next_queued_prompt, take_queued_prompt,
};
use crate::registry::AgentRegistry;
use crate::server::{RouterState, is_authorized};

const QUEUE_POLL_INTERVAL: Duration = Duration::from_millis(1200);
const MAX_QUEUE_BODY_BYTES: usize = 32 * 1024 * 1024;
const BUSY_RETRY_DELAYS_MS: [u64; 6] = [300, 500, 800, 1200, 1600, 2200];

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
    dispatching_sessions: Arc<Mutex<HashSet<String>>>,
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
            dispatching_sessions: Arc::new(Mutex::new(HashSet::new())),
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
                if active_sids.contains(&sid) || !self.try_mark_dispatching(&sid) {
                    continue;
                }
                match pop_next_queued_prompt(db.pool(), &sid).await {
                    Ok(Some(item)) => {
                        self.broadcast_queue_update(&sid);
                        let runner = self.clone();
                        let db_clone = db.clone();
                        tokio::spawn(async move {
                            runner.dispatch_item(&db_clone, item, false).await;
                        });
                    }
                    Ok(None) | Err(_) => self.unmark_dispatching(&sid),
                }
            }
        }
    }

    fn try_mark_dispatching(&self, session_id: &str) -> bool {
        let mut guard = self
            .dispatching_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(session_id.to_owned())
    }

    fn unmark_dispatching(&self, session_id: &str) {
        let mut guard = self
            .dispatching_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(session_id);
    }

    fn broadcast_queue_update(&self, session_id: &str) {
        let frame = json!({"jsonrpc": "2.0", "method": "redstart/phone_action", "params": { "action": "refresh_queue", "sessionId": session_id }});
        let _ = self.phone_action_tx.send(frame.to_string());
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

        if let Some(agent_handle) = agent {
            self.run_prompt_on_agent(db, &agent_handle, &item, cancel_first)
                .await;
        }
        self.unmark_dispatching(&sid);
        self.broadcast_queue_update(&sid);
        broadcast_client_refresh(&self.phone_action_tx, "refresh_sessions");
        self.notify_change();
    }

    async fn run_prompt_on_agent(
        &self,
        db: &ServerDb,
        agent: &AgentHandle,
        item: &QueuedPromptRecord,
        cancel_first: bool,
    ) {
        let seq = self.req_counter.fetch_add(1, Ordering::Relaxed);
        prepare_agent_for_queued_prompt(agent, &item.session_id, seq, cancel_first).await;
        record_dispatched_user_message(db, item).await;
        self.broadcast_dispatched_user_turn(item);

        let blocks: Vec<Value> = serde_json::from_str(&item.blocks_json)
            .ok()
            .filter(|v: &Vec<Value>| !v.is_empty())
            .unwrap_or_else(|| vec![json!({ "type": "text", "text": item.text })]);

        let mut rx = agent.subscribe();
        for (attempt, delay_ms) in std::iter::once(0u64)
            .chain(BUSY_RETRY_DELAYS_MS)
            .enumerate()
        {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let req_id = format!("qprompt-{seq}-{attempt}");
            let prompt_req = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "session/prompt",
                "params": { "sessionId": item.session_id, "prompt": blocks }
            })
            .to_string();
            info!(queue_id = %item.id, session_id = %item.session_id, attempt, "Dispatching host-queued prompt");
            if let Err(err) = agent.send_line(prompt_req).await {
                warn!(queue_id = %item.id, error = %err, "Failed sending queued prompt to agent");
                return;
            }
            match await_prompt_reply(&mut rx, &req_id, Duration::from_secs(600)).await {
                PromptOutcome::Done => return,
                PromptOutcome::Busy => {}
                PromptOutcome::Failed(msg) => {
                    warn!(queue_id = %item.id, error = %msg, "Queued prompt failed");
                    return;
                }
            }
        }
    }
}

async fn prepare_agent_for_queued_prompt(
    agent: &AgentHandle,
    session_id: &str,
    seq: u64,
    cancel_first: bool,
) {
    if cancel_first {
        let cancel_req = json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": session_id }
        })
        .to_string();
        let _ = agent.send_line(cancel_req).await;
        tokio::time::sleep(Duration::from_millis(160)).await;
    }
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": format!("qinit-{seq}"),
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "redstart-server", "version": env!("CARGO_PKG_VERSION") }
        }
    })
    .to_string();
    if agent.try_handle_initialize(&init_req).is_none() {
        let _ = agent.send_line(init_req).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn record_dispatched_user_message(db: &ServerDb, item: &QueuedPromptRecord) {
    let _ = db.clear_plan_event(&item.session_id).await;
    let display_body = if item.text.trim().is_empty() {
        item.display_label.as_str()
    } else {
        item.text.as_str()
    };
    if !display_body.is_empty() {
        let _ = db
            .append_session_message(&item.session_id, "user", "", display_body, true)
            .await;
        if display_body.trim().len() >= 4 {
            let _ = db.index_turn(&item.session_id, "You", display_body).await;
        }
    }
}

enum PromptOutcome {
    Done,
    Busy,
    Failed(String),
}

async fn await_prompt_reply(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    req_id: &str,
    timeout: Duration,
) -> PromptOutcome {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return PromptOutcome::Failed("timed out waiting for queued prompt".to_owned());
        }
        match tokio::time::timeout(rem, rx.recv()).await {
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

#[derive(Debug, Deserialize)]
struct EnqueueRequest {
    session_id: String,
    #[serde(default)]
    agent_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    blocks: Vec<Value>,
    #[serde(default)]
    display_label: String,
    #[serde(default)]
    attachment_count: i64,
}

/// Builds the Axum sub-router for host-side SQLite prompt queue APIs.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route(
            "/api/queue",
            get(list_queue_handler)
                .post(enqueue_handler)
                .layer(DefaultBodyLimit::max(MAX_QUEUE_BODY_BYTES)),
        )
        .route(
            "/acp/api/queue",
            get(list_queue_handler)
                .post(enqueue_handler)
                .layer(DefaultBodyLimit::max(MAX_QUEUE_BODY_BYTES)),
        )
        .route("/api/queue/{id}", delete(delete_queue_handler))
        .route("/acp/api/queue/{id}", delete(delete_queue_handler))
        .route("/api/queue/{id}/send-now", post(send_now_handler))
        .route("/acp/api/queue/{id}/send-now", post(send_now_handler))
}

async fn list_queue_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let sid = query.get("session_id").map(String::as_str);
    match list_queued_prompts(db.pool(), sid).await {
        Ok(items) => Json(items).into_response(),
        Err(err) => {
            warn!(error = %err, "Failed listing queued prompts");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn enqueue_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(req) = serde_json::from_slice::<EnqueueRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    let sid = req.session_id.trim();
    if sid.is_empty() || (req.text.trim().is_empty() && req.blocks.is_empty()) {
        return (
            StatusCode::BAD_REQUEST,
            "session_id and text/blocks required",
        )
            .into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let blocks_json = serde_json::to_string(&req.blocks).unwrap_or_else(|_| "[]".to_owned());
    let label = build_queue_label(&req.display_label, &req.text, req.attachment_count);
    let input = EnqueuePromptInput {
        session_id: sid,
        agent_id: &req.agent_id,
        cwd: &req.cwd,
        text: &req.text,
        blocks_json: &blocks_json,
        display_label: &label,
        attachment_count: req.attachment_count,
    };
    match enqueue_prompt(db.pool(), &input).await {
        Ok(rec) => {
            state.prompt_queue.broadcast_queue_update(sid);
            state.prompt_queue.notify_change();
            Json(rec).into_response()
        }
        Err(err) => {
            warn!(error = %err, "Failed enqueueing prompt");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn delete_queue_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match take_queued_prompt(db.pool(), &id).await {
        Ok(Some(rec)) => {
            state.prompt_queue.broadcast_queue_update(&rec.session_id);
            Json(rec).into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            warn!(error = %err, "Failed deleting queued prompt");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}

async fn send_now_handler(
    State(state): State<RouterState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match take_queued_prompt(db.pool(), &id).await {
        Ok(Some(rec)) => {
            let sid = rec.session_id.clone();
            state.prompt_queue.broadcast_queue_update(&sid);
            let runner = state.prompt_queue.clone();
            let db_clone = db.clone();
            runner.try_mark_dispatching(&sid);
            tokio::spawn(async move {
                runner.dispatch_item(&db_clone, rec, true).await;
            });
            StatusCode::ACCEPTED.into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => {
            warn!(error = %err, "Failed dispatching queued prompt immediately");
            (StatusCode::INTERNAL_SERVER_ERROR, "database error").into_response()
        }
    }
}
