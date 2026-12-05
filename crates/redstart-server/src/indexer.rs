use std::sync::Arc;

use redstart_protocol::{
    parse_session_info_update, parse_session_text_delta, parse_session_thought_delta,
    parse_stop_reason, parse_tool_call_update, parse_user_text_delta,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, OnceCell, broadcast, mpsc};

use crate::db::ServerDb;

/// Ordered indexing event emitted directly by `AgentHandle` independent of WebSocket clients.
#[derive(Debug, Clone)]
pub enum IndexEvent {
    Inbound(String),
    Outbound {
        line: String,
        finished_session_id: Option<String>,
        is_loading: bool,
    },
    TurnFinished {
        session_id: String,
        stop_reason: String,
        is_error: bool,
    },
    ChildExited(Vec<String>),
}

/// Spawns a single sequential FIFO indexer task that persists all ACP turns, thoughts,
/// tool calls, plans, metadata, and turn-completion notifications to SQLite.
#[must_use]
pub fn spawn_indexer(
    db_cell: Arc<OnceCell<ServerDb>>,
    phone_action_tx: broadcast::Sender<String>,
) -> mpsc::UnboundedSender<IndexEvent> {
    spawn_indexer_with_wake(db_cell, phone_action_tx, None)
}

/// Spawns the sequential FIFO indexer task, optionally waking `on_turn_finished` (e.g.
/// `PromptQueueHandle`'s drainer) immediately whenever an active turn finishes.
#[must_use]
pub fn spawn_indexer_with_wake(
    db_cell: Arc<OnceCell<ServerDb>>,
    phone_action_tx: broadcast::Sender<String>,
    on_turn_finished: Option<Arc<Notify>>,
) -> mpsc::UnboundedSender<IndexEvent> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            process_event(&db_cell, &phone_action_tx, on_turn_finished.as_deref(), ev).await;
        }
    });
    tx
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

fn broadcast_turn_finished(
    phone_action_tx: &broadcast::Sender<String>,
    session_id: &str,
    stop_reason: &str,
) {
    if session_id.trim().is_empty() {
        return;
    }
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "turn_finished",
            "sessionId": session_id,
            "stopReason": stop_reason,
        }
    });
    let _ = phone_action_tx.send(frame.to_string());
}

async fn process_event(
    db_cell: &Arc<OnceCell<ServerDb>>,
    phone_action_tx: &broadcast::Sender<String>,
    on_turn_finished: Option<&Notify>,
    ev: IndexEvent,
) {
    let Some(db) = get_or_init_db(db_cell).await else {
        return;
    };
    match ev {
        IndexEvent::Inbound(raw) => index_inbound_frame(db, &raw).await,
        IndexEvent::Outbound {
            line,
            finished_session_id,
            is_loading,
        } => {
            index_outbound_frame(
                db,
                phone_action_tx,
                on_turn_finished,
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
                &session_id,
                &stop_reason,
                is_error,
            )
            .await;
        }
        IndexEvent::ChildExited(sids) => {
            for sid in sids {
                let _ = db.finalize_in_progress_tools(&sid, "cancelled").await;
                let _ = db.finalize_plan_event(&sid, "cancelled").await;
                broadcast_turn_finished(phone_action_tx, &sid, "cancelled");
            }
            if let Some(wake) = on_turn_finished {
                wake.notify_one();
            }
        }
    }
}

fn extract_prompt_display_body(params: &Value) -> String {
    let mut text_parts = Vec::new();
    let mut resource_parts = Vec::new();
    let mut image_count = 0usize;
    let mut audio_count = 0usize;
    if let Some(blocks) = params.get("prompt").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(t) = block.get("text").and_then(Value::as_str)
                        && !t.trim().is_empty()
                    {
                        text_parts.push(t.to_owned());
                    }
                }
                Some("image") => image_count += 1,
                Some("audio") => audio_count += 1,
                Some("resource") => {
                    if let Some(uri) = block
                        .get("resource")
                        .and_then(|r| r.get("uri"))
                        .and_then(Value::as_str)
                    {
                        resource_parts.push(format!("[Attached {uri}]"));
                    }
                }
                _ => {}
            }
        }
    }
    text_parts.extend(resource_parts);
    if !text_parts.is_empty() {
        text_parts.join("\n")
    } else if audio_count > 0 {
        "[Voice clip]".to_owned()
    } else if image_count == 1 {
        "[Image attached]".to_owned()
    } else if image_count > 1 {
        format!("[{image_count} images attached]")
    } else {
        String::new()
    }
}

async fn index_inbound_frame(db: &ServerDb, raw: &str) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(method) = val.get("method").and_then(Value::as_str) else {
        return;
    };
    let Some(params) = val.get("params") else {
        return;
    };
    let Some(sid) = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    match method {
        "session/prompt" | "_session/steering" => {
            if crate::agent_prompt_retry::is_internal_prompt_retry_id(val.get("id")) {
                return;
            }
            let body = extract_prompt_display_body(params);
            let _ = db.clear_plan_event(sid).await;
            if !body.is_empty() {
                let _ = db
                    .append_session_message(sid, "user", "", &body, true)
                    .await;
                if body.trim().len() >= 4 {
                    let _ = db.index_turn(sid, "You", &body).await;
                }
            }
        }
        "session/cancel" => {
            let _ = db.finalize_in_progress_tools(sid, "cancelled").await;
            let _ = db.finalize_plan_event(sid, "cancelled").await;
        }
        _ => {}
    }
}

async fn finalize_turn_finished(
    db: &ServerDb,
    phone_action_tx: &broadcast::Sender<String>,
    on_turn_finished: Option<&Notify>,
    sid: &str,
    reason_str: &str,
    is_error_resp: bool,
) {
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
    // the session actually transitioned to idle (finished_sid.is_some()), so a cancelled Turn 1
    // finishing mid-steer or a retrying host-managed prompt never kills live UI or tools.
    if let Some(sid) = finished_sid
        && (stop_reason.is_some() || is_error_resp)
    {
        let reason_str = stop_reason.as_deref().unwrap_or("error");
        finalize_turn_finished(
            db,
            phone_action_tx,
            on_turn_finished,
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
    index_live_session_update(db, &val).await;
}

async fn index_live_session_update(db: &ServerDb, val: &Value) {
    if let Some((sid, text)) = parse_user_text_delta(val) {
        let _ = db.clear_plan_event(&sid).await;
        let _ = db
            .append_session_message(&sid, "user", "", &text, true)
            .await;
        if text.trim().len() >= 4 {
            let _ = db.index_turn(&sid, "You", &text).await;
        }
        return;
    }
    if let Some((sid, thought)) = parse_session_thought_delta(val) {
        if !thought.is_empty() {
            let _ = db
                .append_session_message(&sid, "agent", &thought, "", false)
                .await;
        }
        return;
    }
    if let Some((sid, text)) = parse_session_text_delta(val) {
        if !text.is_empty() {
            let _ = db
                .append_session_message(&sid, "agent", "", &text, false)
                .await;
            if text.trim().len() >= 4 {
                let _ = db.index_turn(&sid, "Agent", &text).await;
            }
        }
        return;
    }
    if let Some(tc) = parse_tool_call_update(val) {
        let update = val.get("params").and_then(|p| p.get("update"));
        let raw_obj = update
            .and_then(|u| u.get("rawInput").filter(|v| v.is_object()))
            .or_else(|| update.and_then(|u| u.get("rawOutput").filter(|v| v.is_object())));
        let raw_json = raw_obj.and_then(|v| serde_json::to_string(v).ok());
        if let Some(obj) = raw_obj.and_then(Value::as_object)
            && crate::plan_store::is_plan_payload(obj)
            && let Some(ref raw_str) = raw_json
        {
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
        return;
    }
    if val.get("method").and_then(Value::as_str) == Some("session/update")
        && let Some(params) = val.get("params")
        && let Some(sid) = params.get("sessionId").and_then(Value::as_str)
        && let Some(update) = params.get("update")
        && update.get("sessionUpdate").and_then(Value::as_str) == Some("plan")
        && let Ok(raw_plan) = serde_json::to_string(update)
    {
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

        process_event(
            &db_cell,
            &phone_tx,
            None,
            IndexEvent::Inbound(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "session/prompt",
                    "params": {
                        "sessionId": "s-idx",
                        "prompt": [{"type": "text", "text": "Run checks"}]
                    }
                })
                .to_string(),
            ),
        )
        .await;
        process_event(
            &db_cell,
            &phone_tx,
            None,
            IndexEvent::Outbound {
                line: json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "s-idx",
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": "tc-1",
                            "title": "cargo test",
                            "status": "in_progress"
                        }
                    }
                })
                .to_string(),
                finished_session_id: None,
                is_loading: false,
            },
        )
        .await;
        // Replay frame marked is_loading=true must be skipped.
        process_event(
            &db_cell,
            &phone_tx,
            None,
            IndexEvent::Outbound {
                line: json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "s-idx",
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": "REPLAYED DUPLICATE"}
                        }
                    }
                })
                .to_string(),
                finished_session_id: None,
                is_loading: true,
            },
        )
        .await;
        // Prompt error response finalizes in-progress tools as failed & broadcasts turn_finished.
        process_event(
            &db_cell,
            &phone_tx,
            None,
            IndexEvent::Outbound {
                line: json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "error": {"code": -32000, "message": "boom"}
                })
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

        let notif = phone_rx.try_recv().unwrap();
        assert!(notif.contains("\"turn_finished\""));
        assert!(notif.contains("\"s-idx\""));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
