use std::sync::Arc;
use std::time::Duration;

use redstart_protocol::{
    parse_session_info_update, parse_session_text_delta, parse_session_thought_delta,
    parse_stop_reason, parse_tool_call_update, parse_user_text_delta,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, OnceCell, broadcast};

use crate::db::ServerDb;
pub use crate::indexer_queue::{IndexEvent, IndexerHandle};
use crate::indexer_state::IndexerBuffer;
pub(crate) use crate::indexer_state::should_index_outbound;

const INDEXER_BATCH_DRAIN: usize = 256;
const INDEXER_FLUSH_DEBOUNCE: Duration = Duration::from_millis(150);
const MIN_INBOUND_FTS_BYTES: usize = 2;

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
    let (handle, mut rx) = IndexerHandle::channel();
    tokio::spawn(async move {
        let mut buf = IndexerBuffer::default();
        let mut flush_deadline: Option<tokio::time::Instant> = None;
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
            process_event(
                &db_cell,
                &phone_action_tx,
                on_turn_finished.as_deref(),
                &mut buf,
                first_ev,
            )
            .await;
            for _ in 1..INDEXER_BATCH_DRAIN {
                let Some(ev) = rx.try_recv() else {
                    break;
                };
                process_event(
                    &db_cell,
                    &phone_action_tx,
                    on_turn_finished.as_deref(),
                    &mut buf,
                    ev,
                )
                .await;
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

fn broadcast_phone_action(phone_action_tx: &broadcast::Sender<String>, params: &Value) {
    let frame = json!({ "jsonrpc": "2.0", "method": "redstart/phone_action", "params": params });
    let _ = phone_action_tx.send(frame.to_string());
}

fn broadcast_active_turns_changed(phone_action_tx: &broadcast::Sender<String>, session_id: &str) {
    if !session_id.trim().is_empty() {
        broadcast_phone_action(
            phone_action_tx,
            &json!({ "action": "active_turns_changed", "sessionId": session_id }),
        );
    }
}

fn broadcast_turn_finished(
    phone_action_tx: &broadcast::Sender<String>,
    session_id: &str,
    stop_reason: &str,
) {
    if !session_id.trim().is_empty() {
        broadcast_phone_action(
            phone_action_tx,
            &json!({ "action": "turn_finished", "sessionId": session_id, "stopReason": stop_reason }),
        );
    }
}

async fn process_event(
    db_cell: &Arc<OnceCell<ServerDb>>,
    phone_action_tx: &broadcast::Sender<String>,
    on_turn_finished: Option<&Notify>,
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
                index_inbound_prompt(db, phone_action_tx, buf, &session_id, &body).await;
            }
            Some(IndexEvent::InboundCancel { session_id }) => {
                index_inbound_cancel(db, buf, &session_id).await;
            }
            _ => {}
        },
        IndexEvent::InboundPrompt { session_id, body } => {
            index_inbound_prompt(db, phone_action_tx, buf, &session_id, &body).await;
        }
        IndexEvent::InboundCancel { session_id } => {
            index_inbound_cancel(db, buf, &session_id).await;
        }
        IndexEvent::Outbound {
            line,
            finished_session_id,
            is_loading,
        } => {
            index_outbound_frame(
                db,
                phone_action_tx,
                on_turn_finished,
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
        } => {
            finalize_turn_finished(
                db,
                phone_action_tx,
                on_turn_finished,
                buf,
                &session_id,
                &stop_reason,
                is_error,
            )
            .await;
        }
        IndexEvent::ChildExited(sids) => {
            for sid in sids {
                buf.finish_session(db, &sid).await;
                let _ = db.finalize_in_progress_tools(&sid, "cancelled").await;
                let _ = db.finalize_plan_event(&sid, "cancelled").await;
                broadcast_turn_finished(phone_action_tx, &sid, "cancelled");
            }
            if let Some(wake) = on_turn_finished {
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
    phone_action_tx: &broadcast::Sender<String>,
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
    broadcast_active_turns_changed(phone_action_tx, sid);
}

async fn index_inbound_cancel(db: &ServerDb, buf: &mut IndexerBuffer, sid: &str) {
    buf.finish_session(db, sid).await;
    let _ = db.finalize_in_progress_tools(sid, "cancelled").await;
    let _ = db.finalize_plan_event(sid, "cancelled").await;
}

async fn finalize_turn_finished(
    db: &ServerDb,
    phone_action_tx: &broadcast::Sender<String>,
    on_turn_finished: Option<&Notify>,
    buf: &mut IndexerBuffer,
    sid: &str,
    reason_str: &str,
    is_error_resp: bool,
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
    broadcast_turn_finished(phone_action_tx, sid, reason_str);
    if let Some(wake) = on_turn_finished {
        wake.notify_one();
    }
}

async fn index_outbound_frame(
    db: &ServerDb,
    phone_action_tx: &broadcast::Sender<String>,
    on_turn_finished: Option<&Notify>,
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
    // Only finalize tools/plans and broadcast `turn_finished` when ActiveTurnTracker confirms
    // the session actually transitioned to idle (finished_sid.is_some()), including responses
    // that omit `stopReason` (such as `session/compact`).
    if let Some(sid) = finished_sid {
        let reason_str =
            stop_reason
                .as_deref()
                .unwrap_or(if is_error_resp { "error" } else { "end_turn" });
        finalize_turn_finished(
            db,
            phone_action_tx,
            on_turn_finished,
            buf,
            sid,
            reason_str,
            is_error_resp,
        )
        .await;
        return;
    }
    if is_loading {
        return;
    }
    index_live_session_update(db, phone_action_tx, buf, &val).await;
}

async fn index_live_session_update(
    db: &ServerDb,
    phone_action_tx: &broadcast::Sender<String>,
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
        let tool_name = update
            .and_then(|u| u.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if crate::agent_prompt_wait::bg_tool_label(tool_name, &tc.title).is_some() {
            broadcast_active_turns_changed(phone_action_tx, &tc.session_id);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[tokio::test]
    async fn indexes_full_turn_fifo_without_ws_clients_and_broadcasts_turn_finished() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-indexer-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = ServerDb::open(&dir.join("state.db")).await.unwrap();
        let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
        let (phone_tx, mut phone_rx) = broadcast::channel(16);
        let mut buf = IndexerBuffer::default();

        process_event(
            &db_cell,
            &phone_tx,
            None,
            &mut buf,
            IndexEvent::Inbound(
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "session/prompt",
                    "params": { "sessionId": "s-idx", "prompt": [{"type": "text", "text": "Run checks"}] }
                })
                .to_string(),
            ),
        )
        .await;
        process_event(
            &db_cell,
            &phone_tx,
            None,
            &mut buf,
            IndexEvent::Outbound {
                line: json!({
                    "jsonrpc": "2.0", "method": "session/update",
                    "params": {
                        "sessionId": "s-idx",
                        "update": { "sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "cargo test", "status": "in_progress" }
                    }
                })
                .to_string(),
                finished_session_id: None,
                is_loading: false,
            },
        )
        .await;
        process_event(
            &db_cell,
            &phone_tx,
            None,
            &mut buf,
            IndexEvent::Outbound {
                line: json!({
                    "jsonrpc": "2.0", "method": "session/update",
                    "params": {
                        "sessionId": "s-idx",
                        "update": { "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "REPLAYED DUPLICATE"} }
                    }
                })
                .to_string(),
                finished_session_id: None,
                is_loading: true,
            },
        )
        .await;
        process_event(
            &db_cell,
            &phone_tx,
            None,
            &mut buf,
            IndexEvent::Outbound {
                line: json!({ "jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": "boom"} })
                    .to_string(),
                finished_session_id: Some("s-idx".to_owned()),
                is_loading: false,
            },
        )
        .await;

        let events = db.list_session_events("s-idx", 50).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].body, "Run checks");
        assert_eq!(events[1].status.as_deref(), Some("failed"));

        let first_notif = phone_rx.try_recv().unwrap();
        assert!(
            first_notif.contains("\"active_turns_changed\"") && first_notif.contains("\"s-idx\"")
        );
        let notif = phone_rx.try_recv().unwrap();
        assert!(notif.contains("\"turn_finished\"") && notif.contains("\"s-idx\""));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
