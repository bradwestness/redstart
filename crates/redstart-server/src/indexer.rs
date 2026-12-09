use std::sync::Arc;
use std::time::Duration;

use redstart_protocol::{
    parse_session_info_update, parse_session_text_delta, parse_session_thought_delta,
    parse_stop_reason, parse_tool_call_update, parse_user_text_delta,
};
use serde_json::Value;
use tokio::sync::{Notify, OnceCell, broadcast};

use crate::db::ServerDb;
pub use crate::indexer_queue::{IndexEvent, IndexerHandle};
pub(crate) use crate::indexer_state::should_index_outbound;
use crate::indexer_state::{
    IndexerBuffer, broadcast_active_turns_changed, broadcast_turn_finished,
};
use crate::push_dispatch::PushDispatcher;
use crate::run_coord::DurableRunCoordinator;
use crate::run_types::RunStatus;

const INDEXER_BATCH_DRAIN: usize = 256;
const INDEXER_FLUSH_DEBOUNCE: Duration = Duration::from_millis(150);
const MIN_INBOUND_FTS_BYTES: usize = 2;

#[derive(Clone, Copy)]
struct IndexerDeps<'a> {
    phone_action_tx: &'a broadcast::Sender<String>,
    on_turn_finished: Option<&'a Notify>,
    push_dispatcher: Option<&'a PushDispatcher>,
    runs: Option<&'a DurableRunCoordinator>,
}

/// Spawns a single sequential FIFO indexer task that persists all ACP turns, thoughts,
/// tool calls, plans, metadata, and turn-completion notifications to SQLite.
#[must_use]
pub fn spawn_indexer(
    db_cell: Arc<OnceCell<ServerDb>>,
    phone_action_tx: broadcast::Sender<String>,
) -> IndexerHandle {
    spawn_indexer_with_wake(db_cell, phone_action_tx, None)
}

/// Spawns the sequential FIFO indexer task, optionally waking `on_turn_finished` (e.g.
/// `PromptQueueHandle`'s drainer) immediately whenever an active turn finishes.
#[must_use]
pub fn spawn_indexer_with_wake(
    db_cell: Arc<OnceCell<ServerDb>>,
    phone_action_tx: broadcast::Sender<String>,
    on_turn_finished: Option<Arc<Notify>>,
) -> IndexerHandle {
    spawn_indexer_with_runtime(db_cell, phone_action_tx, on_turn_finished, None, None)
}

/// Spawns the sequential FIFO indexer task wired with wake notifier and push dispatcher.
#[must_use]
pub fn spawn_indexer_with_wake_and_push(
    db_cell: Arc<OnceCell<ServerDb>>,
    phone_action_tx: broadcast::Sender<String>,
    on_turn_finished: Option<Arc<Notify>>,
    push_dispatcher: Option<PushDispatcher>,
) -> IndexerHandle {
    spawn_indexer_with_runtime(
        db_cell,
        phone_action_tx,
        on_turn_finished,
        push_dispatcher,
        None,
    )
}

/// Spawns the sequential FIFO indexer task wired with wake notifier, push dispatcher, and durable runs.
#[must_use]
pub fn spawn_indexer_with_runtime(
    db_cell: Arc<OnceCell<ServerDb>>,
    phone_action_tx: broadcast::Sender<String>,
    on_turn_finished: Option<Arc<Notify>>,
    push_dispatcher: Option<PushDispatcher>,
    runs: Option<DurableRunCoordinator>,
) -> IndexerHandle {
    let (handle, mut rx) = IndexerHandle::channel();
    tokio::spawn(async move {
        let mut buf = IndexerBuffer::default();
        let mut flush_deadline: Option<tokio::time::Instant> = None;
        let deps = IndexerDeps {
            phone_action_tx: &phone_action_tx,
            on_turn_finished: on_turn_finished.as_deref(),
            push_dispatcher: push_dispatcher.as_ref(),
            runs: runs.as_ref(),
        };
        loop {
            let next_ev = if let Some(deadline) = flush_deadline {
                tokio::select! {
                    biased;
                    res = rx.recv() => res,
                    () = tokio::time::sleep_until(deadline) => {
                        if let Some(db) = get_or_init_db(&db_cell).await {
                            buf.flush_all_deltas(db).await;
                        }
                        flush_deadline = None;
                        continue;
                    }
                }
            } else {
                rx.recv().await
            };
            let Some(first_ev) = next_ev else {
                break;
            };
            process_event(&db_cell, deps, &mut buf, first_ev).await;
            for _ in 1..INDEXER_BATCH_DRAIN {
                let Some(ev) = rx.try_recv() else {
                    break;
                };
                process_event(&db_cell, deps, &mut buf, ev).await;
            }
            if buf.has_dirty_deltas() {
                if flush_deadline.is_none() {
                    flush_deadline = Some(tokio::time::Instant::now() + INDEXER_FLUSH_DEBOUNCE);
                }
            } else {
                flush_deadline = None;
            }
        }
        if let Some(db) = get_or_init_db(&db_cell).await {
            buf.flush_all_deltas(db).await;
        }
    });
    handle
}

async fn get_or_init_db(db_cell: &Arc<OnceCell<ServerDb>>) -> Option<&ServerDb> {
    db_cell
        .get_or_try_init(|| async {
            let path = ServerDb::default_path();
            match ServerDb::open(&path).await {
                Ok(db) => Ok(db),
                Err(_) => ServerDb::open_in_memory().await,
            }
        })
        .await
        .ok()
}

async fn process_event(
    db_cell: &Arc<OnceCell<ServerDb>>,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    ev: IndexEvent,
) {
    let Some(db) = get_or_init_db(db_cell).await else {
        if let IndexEvent::Barrier(acks) = ev {
            for ack in acks {
                let _ = ack.send(());
            }
        }
        return;
    };
    match ev {
        IndexEvent::Inbound(raw) => match IndexEvent::from_inbound_line(&raw) {
            Some(IndexEvent::InboundPrompt { session_id, body }) => {
                index_inbound_prompt(db, deps, buf, &session_id, &body).await;
            }
            Some(IndexEvent::InboundCancel { session_id }) => {
                index_inbound_cancel(db, deps, buf, &session_id).await;
            }
            _ => {}
        },
        IndexEvent::InboundPrompt { session_id, body } => {
            index_inbound_prompt(db, deps, buf, &session_id, &body).await;
        }
        IndexEvent::InboundCancel { session_id } => {
            index_inbound_cancel(db, deps, buf, &session_id).await;
        }
        IndexEvent::SessionAgent {
            session_id,
            agent_id,
        } => {
            buf.set_session_agent(db, &session_id, &agent_id).await;
            let _ = db.record_session_agent(&session_id, &agent_id).await;
        }
        IndexEvent::Outbound {
            line,
            finished_session_id,
            is_loading,
        } => {
            index_outbound_frame(
                db,
                deps,
                buf,
                &line,
                finished_session_id.as_deref(),
                is_loading,
            )
            .await;
        }
        IndexEvent::TurnFinished {
            session_id,
            stop_reason,
            is_error,
            suppress_push,
        } => {
            finalize_turn_finished(
                db,
                deps,
                buf,
                &session_id,
                &stop_reason,
                is_error,
                suppress_push,
            )
            .await;
        }
        IndexEvent::ChildExited(sids) => {
            for sid in sids {
                buf.clear_bg_tools(&sid);
                buf.finish_session(db, &sid).await;
                let _ = db.finalize_in_progress_tools(&sid, "cancelled").await;
                let _ = db.finalize_plan_event(&sid, "cancelled").await;
                let aid = buf.session_agent(&sid).map(str::to_owned);
                broadcast_turn_finished(deps.phone_action_tx, &sid, "cancelled", aid.as_deref());
                if let Some(runs) = deps.runs {
                    runs.on_session_interrupted(&sid, "ACP agent process exited unexpectedly")
                        .await;
                }
            }
            if let Some(wake) = deps.on_turn_finished {
                wake.notify_one();
            }
        }
        IndexEvent::Barrier(acks) => {
            buf.flush_all_deltas(db).await;
            for ack in acks {
                let _ = ack.send(());
            }
        }
    }
}

async fn index_inbound_prompt(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    sid: &str,
    body: &str,
) {
    buf.mark_inbound_user_prompt(db, sid).await;
    let _ = db.clear_plan_event(sid).await;
    if !body.is_empty() {
        let _ = db.insert_session_message(sid, "user", "", body).await;
        if body.trim().len() >= MIN_INBOUND_FTS_BYTES {
            let _ = db.index_turn(sid, "You", body).await;
        }
    }
    if let Some(runs) = deps.runs {
        runs.on_turn_started(db, sid, buf.session_agent(sid), body)
            .await;
    }
    broadcast_active_turns_changed(deps.phone_action_tx, sid);
    db.mark_session_read_and_broadcast(deps.phone_action_tx, sid, buf.session_agent(sid))
        .await;
}

async fn index_inbound_cancel(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    sid: &str,
) {
    buf.finish_session(db, sid).await;
    let _ = db.finalize_in_progress_tools(sid, "cancelled").await;
    let _ = db.finalize_plan_event(sid, "cancelled").await;
    if let Some(runs) = deps.runs {
        runs.on_turn_finished(db, sid, RunStatus::Cancelled, "Cancelled by user")
            .await;
    }
}

async fn finalize_turn_finished(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    sid: &str,
    reason_str: &str,
    is_error_resp: bool,
    suppress_push: bool,
) {
    buf.finish_session(db, sid).await;
    let tool_status = if reason_str.eq_ignore_ascii_case("cancelled")
        || reason_str.eq_ignore_ascii_case("canceled")
    {
        "cancelled"
    } else if is_error_resp {
        "failed"
    } else {
        "completed"
    };
    let _ = db.finalize_in_progress_tools(sid, tool_status).await;
    let _ = db.finalize_plan_event(sid, reason_str).await;
    if let Some(runs) = deps.runs {
        let run_status = match tool_status {
            "cancelled" => RunStatus::Cancelled,
            "failed" => RunStatus::Failed,
            _ => RunStatus::Completed,
        };
        runs.on_turn_finished(db, sid, run_status, reason_str).await;
    }
    let agent_id = buf.session_agent(sid).map(str::to_owned);
    db.record_turn_attention_and_broadcast(
        deps.phone_action_tx,
        deps.push_dispatcher,
        sid,
        agent_id.as_deref(),
        reason_str,
        is_error_resp,
        tool_status,
        suppress_push,
    )
    .await;
    if let Some(wake) = deps.on_turn_finished {
        wake.notify_one();
    }
}

async fn index_outbound_frame(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    raw: &str,
    finished_sid: Option<&str>,
    is_loading: bool,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if let Some((sid, title)) = parse_session_info_update(&val) {
        let _ = db.upsert_meta(&sid, None, None, Some(&title), None).await;
        return;
    }
    let stop_reason = parse_stop_reason(&val);
    let is_error_resp =
        val.get("method").is_none() && val.get("error").is_some_and(|e| !e.is_null());
    let is_async_queue_ack = stop_reason
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("queued") || r.eq_ignore_ascii_case("steered"));
    if is_async_queue_ack {
        return;
    }
    if let Some(sid) = finished_sid {
        let is_scheduled_prompt = crate::agent_turn_state::is_scheduled_prompt_id(val.get("id"));
        let reason_str =
            stop_reason
                .as_deref()
                .unwrap_or(if is_error_resp { "error" } else { "end_turn" });
        finalize_turn_finished(
            db,
            deps,
            buf,
            sid,
            reason_str,
            is_error_resp,
            is_scheduled_prompt,
        )
        .await;
        return;
    }
    if is_loading {
        return;
    }
    index_live_session_update(db, deps, buf, &val).await;
}

async fn index_live_session_update(
    db: &ServerDb,
    deps: IndexerDeps<'_>,
    buf: &mut IndexerBuffer,
    val: &Value,
) {
    if let Some((sid, text)) = parse_user_text_delta(val) {
        buf.push_user_chunk(db, &sid, &text).await;
        return;
    }
    if let Some((sid, thought)) = parse_session_thought_delta(val) {
        buf.push_agent_thought(db, &sid, &thought).await;
        return;
    }
    if let Some((sid, text)) = parse_session_text_delta(val) {
        buf.push_agent_text(db, &sid, &text).await;
        return;
    }
    if let Some(tc) = parse_tool_call_update(val) {
        buf.clear_user_echo_suppression(&tc.session_id);
        let update = val.get("params").and_then(|p| p.get("update"));
        let raw_obj = update
            .and_then(|u| u.get("rawInput").filter(|v| v.is_object()))
            .or_else(|| update.and_then(|u| u.get("rawOutput").filter(|v| v.is_object())));
        let raw_json = raw_obj.and_then(|v| serde_json::to_string(v).ok());
        let is_plan = raw_obj
            .and_then(Value::as_object)
            .is_some_and(crate::plan_store::is_plan_payload);
        let is_hidden_checklist = buf.is_hidden_checklist_tool(&tc.session_id, &tc.tool_call_id)
            || (is_plan && crate::tool_classify::is_checklist_tool_title(&tc.title));
        if is_hidden_checklist {
            buf.mark_hidden_checklist_tool(db, &tc.session_id, &tc.tool_call_id)
                .await;
            buf.flush_session(db, &tc.session_id, false).await;
            if is_plan && let Some(ref raw_str) = raw_json {
                let _ = db.upsert_plan_event(&tc.session_id, raw_str).await;
            }
            return;
        }
        buf.flush_session(db, &tc.session_id, true).await;
        if is_plan && let Some(ref raw_str) = raw_json {
            let _ = db.upsert_plan_event(&tc.session_id, raw_str).await;
        }
        let _ = db
            .upsert_tool_event(
                &tc.session_id,
                &tc.tool_call_id,
                Some(tc.title.as_str()),
                tc.kind.as_deref(),
                Some(tc.status.as_str()),
                tc.detail.as_deref(),
                raw_json.as_deref(),
            )
            .await;
        if let Some(runs) = deps.runs
            && !tc.title.trim().is_empty()
        {
            runs.on_step_progress(db, &tc.session_id, "tool_call", &tc.title)
                .await;
        }
        let name = update
            .and_then(|u| u.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if buf.observe_bg_tool(
            &tc.session_id,
            &tc.tool_call_id,
            name,
            &tc.title,
            &tc.status,
        ) {
            broadcast_active_turns_changed(deps.phone_action_tx, &tc.session_id);
            if let Some(wake) = deps.on_turn_finished {
                wake.notify_one();
            }
        }
        return;
    }
    if val.get("method").and_then(Value::as_str) == Some("session/update")
        && let Some(params) = val.get("params")
        && let Some(sid) = params.get("sessionId").and_then(Value::as_str)
        && let Some(update) = params.get("update")
        && update.get("sessionUpdate").and_then(Value::as_str) == Some("plan")
        && let Ok(raw_plan) = serde_json::to_string(update)
    {
        buf.clear_user_echo_suppression(sid);
        buf.flush_session(db, sid, false).await;
        let _ = db.upsert_plan_event(sid, &raw_plan).await;
        if let Some(runs) = deps.runs
            && let Some(step_label) = extract_active_plan_step_label(update)
        {
            runs.on_step_progress(db, sid, "plan_update", &step_label)
                .await;
        }
    }
}

fn extract_active_plan_step_label(update: &Value) -> Option<String> {
    let entries = update.get("entries").and_then(Value::as_array)?;
    let chosen = entries
        .iter()
        .find(|e| e.get("status").and_then(Value::as_str) == Some("in_progress"))
        .or_else(|| entries.last())?;
    chosen
        .get("content")
        .or_else(|| chosen.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "indexer_tests.rs"]
mod tests;
