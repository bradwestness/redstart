use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::OnceCell;
use tracing::warn;

use crate::agent::{ActiveSteerAttempt, AgentHandle, SteerTransitionGuard};
use crate::db::{QueuedPromptRecord, QueuedPromptSummary, ServerDb};
use crate::prompt_queue::PromptQueueHandle;
use crate::prompt_queue_drain_guard::try_track_drain_dispatch;
use crate::prompt_queue_store::{
    EnqueuePromptInput, MAX_QUEUED_GLOBAL, MAX_QUEUED_PER_SESSION, build_queue_label,
    count_queued_prompts_for_session, enqueue_prompt_bounded, list_queued_prompt_summaries,
    requeue_prompt, take_queued_prompt, validate_queue_payload_bounds,
};

const MAX_WS_QUEUE_PREVIEW_CHARS: usize = 512;
static STEER_SEQ: AtomicU64 = AtomicU64::new(1);

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().nth(max_chars).is_some() {
        out.push('…');
    }
    out
}

/// Parsed inbound `session/prompt` carrying a Redstart `prompt_queue` / `steer` directive.
#[derive(Debug, Clone)]
pub(crate) struct QueueModePrompt {
    pub req_id: Value,
    pub session_id: String,
    pub mode: QueueMode,
    pub blocks: Vec<Value>,
    pub text: String,
    pub attachment_count: i64,
    pub cwd: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueMode {
    Queue,
    Steer,
    Auto,
}

/// Builds a canonical ACP `session/update` frame carrying the live host prompt queue snapshot
/// under the `_redstart_queue_update` Redstart extension with bounded text previews.
#[must_use]
pub(crate) fn build_queue_update_frame(session_id: &str, items: &[QueuedPromptSummary]) -> String {
    let serialized_items: Vec<Value> = items
        .iter()
        .map(|rec| {
            json!({
                "id": rec.id,
                "text": truncate_preview(&rec.text, MAX_WS_QUEUE_PREVIEW_CHARS),
                "displayLabel": rec.display_label,
                "attachmentCount": rec.attachment_count.max(0),
                "createdAt": rec.created_at,
            })
        })
        .collect();
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "_redstart_queue_update",
                "items": serialized_items,
                "_meta": { "redstart": { "extension": "prompt_queue" } }
            }
        }
    })
    .to_string()
}

/// Inspects an inbound JSON-RPC line for a `session/prompt` with
/// `params._meta.redstart.queueMode` (`"queue"`, `"steer"`, or `"auto"`).
#[must_use]
pub(crate) fn parse_queue_mode_prompt(line: &str) -> Option<QueueModePrompt> {
    if !line.contains("\"session/prompt\"") || !line.contains("\"queueMode\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(line).ok()?;
    if val.get("method").and_then(Value::as_str) != Some("session/prompt") {
        return None;
    }
    let req_id = val
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))?
        .clone();
    let params = val.get("params")?;
    let raw_mode = params
        .get("_meta")
        .and_then(|m| m.get("redstart"))
        .and_then(|r| r.get("queueMode"))
        .and_then(Value::as_str)?;
    let mode = match raw_mode.trim().to_ascii_lowercase().as_str() {
        "queue" => QueueMode::Queue,
        "steer" => QueueMode::Steer,
        "auto" => QueueMode::Auto,
        _ => return None,
    };
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let blocks = params
        .get("prompt")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if blocks.is_empty() {
        return None;
    }
    let mut text_parts = Vec::new();
    let mut attachment_count: i64 = 0;
    for b in &blocks {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = b.get("text").and_then(Value::as_str)
                    && !t.trim().is_empty()
                {
                    text_parts.push(t.trim());
                }
            }
            Some("image" | "audio" | "resource" | "resource_link") => {
                attachment_count += 1;
            }
            _ => {}
        }
    }
    let text = text_parts.join("\n");
    let cwd = params
        .get("_meta")
        .and_then(|m| m.get("redstart"))
        .and_then(|r| r.get("cwd"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some(QueueModePrompt {
        req_id,
        session_id,
        mode,
        blocks,
        text,
        attachment_count,
        cwd,
    })
}

/// Outcome of handling a Redstart `prompt_queue`/`steer` directive on `session/prompt`.
pub(crate) enum QueuePromptIntercept {
    /// Pass through to normal `session/prompt` execution with private `_meta.redstart` stripped.
    PassThrough(String),
    /// Forward a rewritten native steering RPC (`_session/steering`) with an active turn guard.
    ForwardNativeSteer {
        req_id: Value,
        session_id: String,
        line: String,
        steer_guard: SteerTransitionGuard,
    },
    /// Reply directly to the WebSocket client with immediate ACP v2-style acceptance.
    DirectReply(String),
}

fn strip_redstart_prompt_meta(raw_line: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(raw_line) else {
        return raw_line.to_owned();
    };
    if let Some(params) = val.get_mut("params").and_then(Value::as_object_mut)
        && let Some(meta) = params.get_mut("_meta").and_then(Value::as_object_mut)
    {
        meta.remove("redstart");
        if meta.is_empty() {
            params.remove("_meta");
        }
    }
    serde_json::to_string(&val).unwrap_or_else(|_| raw_line.to_owned())
}

fn queue_error_reply(req_id: &Value, message: &str) -> QueuePromptIntercept {
    QueuePromptIntercept::DirectReply(
        json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32000, "message": message } })
            .to_string(),
    )
}

/// Handles a `session/prompt` carrying `_meta.redstart.queueMode`.
pub(crate) async fn handle_queue_mode_prompt(
    raw_line: &str,
    req: QueueModePrompt,
    agent: &AgentHandle,
    agent_id: &str,
    prompt_queue: &PromptQueueHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
) -> QueuePromptIntercept {
    match req.mode {
        QueueMode::Steer if agent.supports_native_steering() => {
            match agent.try_begin_active_steer(&req.session_id) {
                ActiveSteerAttempt::InFlight(steer_guard) => {
                    let line = json!({
                        "jsonrpc": "2.0", "id": req.req_id, "method": "_session/steering",
                        "params": { "sessionId": req.session_id, "prompt": req.blocks }
                    })
                    .to_string();
                    return QueuePromptIntercept::ForwardNativeSteer {
                        req_id: req.req_id,
                        session_id: req.session_id,
                        line,
                        steer_guard,
                    };
                }
                ActiveSteerAttempt::Idle => {
                    return QueuePromptIntercept::PassThrough(strip_redstart_prompt_meta(raw_line));
                }
                ActiveSteerAttempt::Transitioning => {}
            }
        }
        QueueMode::Steer if !agent.has_active_turn(&req.session_id) => {
            return QueuePromptIntercept::PassThrough(strip_redstart_prompt_meta(raw_line));
        }
        QueueMode::Auto if !agent.has_active_turn(&req.session_id) => {
            let has_queued = match db_cell.get() {
                Some(db) => count_queued_prompts_for_session(db.pool(), &req.session_id)
                    .await
                    .is_ok_and(|n| n > 0),
                None => false,
            };
            if !has_queued && !agent.has_active_turn(&req.session_id) {
                return QueuePromptIntercept::PassThrough(strip_redstart_prompt_meta(raw_line));
            }
        }
        _ => {}
    }

    let Some(db) = db_cell.get().cloned() else {
        return QueuePromptIntercept::PassThrough(strip_redstart_prompt_meta(raw_line));
    };
    let blocks_json = serde_json::to_string(&req.blocks).unwrap_or_else(|_| "[]".to_owned());
    let label = build_queue_label("", &req.text, req.attachment_count);

    if req.mode == QueueMode::Steer {
        if !validate_queue_payload_bounds(
            &req.session_id,
            agent_id,
            &req.cwd,
            &req.text,
            &blocks_json,
        ) {
            return queue_error_reply(&req.req_id, "Steer prompt payload exceeds maximum size.");
        }
        return dispatch_v1_steer(req, agent_id, prompt_queue, db, blocks_json, label);
    }

    let input = EnqueuePromptInput {
        session_id: &req.session_id,
        agent_id,
        cwd: &req.cwd,
        text: &req.text,
        blocks_json: &blocks_json,
        display_label: &label,
        attachment_count: req.attachment_count,
    };
    match enqueue_prompt_bounded(db.pool(), &input, MAX_QUEUED_PER_SESSION, MAX_QUEUED_GLOBAL).await
    {
        Ok(rec) => {
            prompt_queue
                .broadcast_queue_update_with_db(&db, &req.session_id)
                .await;
            prompt_queue.notify_change();
            let reply = json!({
                "jsonrpc": "2.0", "id": req.req_id,
                "result": {
                    "stopReason": "queued", "messageId": rec.id,
                    "_meta": { "redstart": { "extension": "prompt_queue", "queued": true, "queueId": rec.id } }
                }
            })
            .to_string();
            QueuePromptIntercept::DirectReply(reply)
        }
        Err(err) => {
            if let Some(msg) = err.client_message() {
                queue_error_reply(&req.req_id, msg)
            } else {
                warn!(?err, "Failed enqueueing ACP prompt_queue request");
                QueuePromptIntercept::PassThrough(strip_redstart_prompt_meta(raw_line))
            }
        }
    }
}

fn dispatch_v1_steer(
    req: QueueModePrompt,
    agent_id: &str,
    prompt_queue: &PromptQueueHandle,
    db: ServerDb,
    blocks_json: String,
    label: String,
) -> QueuePromptIntercept {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    let seq = STEER_SEQ.fetch_add(1, Ordering::Relaxed);
    let steer_id = format!("steer-{now_ms}-{seq}");
    let rec = QueuedPromptRecord {
        id: steer_id.clone(),
        session_id: req.session_id,
        agent_id: agent_id.to_owned(),
        cwd: req.cwd,
        text: req.text,
        blocks_json,
        display_label: label,
        attachment_count: req.attachment_count,
        created_at: now_ms,
        requeue_count: 0,
        dispatched_once: false,
    };
    let Some(inflight) = try_track_drain_dispatch() else {
        return queue_error_reply(&req.req_id, "Server is shutting down.");
    };
    if prompt_queue.spawn_send_now(db, rec, inflight).is_err() {
        return queue_error_reply(
            &req.req_id,
            "Too many concurrent steer operations in progress.",
        );
    }
    let reply = json!({
        "jsonrpc": "2.0", "id": req.req_id,
        "result": {
            "stopReason": "steered", "messageId": steer_id,
            "_meta": { "redstart": { "extension": "steer", "steered": true, "queueId": steer_id } }
        }
    })
    .to_string();
    QueuePromptIntercept::DirectReply(reply)
}

/// Handles canonical `_redstart/prompt_queue` JSON-RPC management requests over the ACP WebSocket
/// (`action`: `"list"`, `"remove"`, `"steer"` / `"send_now"`).
pub(crate) async fn try_handle_redstart_queue_rpc(
    line: &str,
    prompt_queue: &PromptQueueHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
) -> Option<String> {
    if !line.contains("\"_redstart/prompt_queue\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(line).ok()?;
    if val.get("method").and_then(Value::as_str) != Some("_redstart/prompt_queue") {
        return None;
    }
    let req_id = val
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))?
        .clone();
    let params = val.get("params").and_then(Value::as_object);
    let action = params
        .and_then(|p| p.get("action"))
        .and_then(Value::as_str)
        .unwrap_or("list");
    let Some(db) = db_cell.get().cloned() else {
        return Some(
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32000, "message": "Prompt queue database unavailable" }
            })
            .to_string(),
        );
    };

    Some(dispatch_queue_rpc_action(&req_id, action, params, prompt_queue, db).await)
}

async fn dispatch_queue_rpc_action(
    req_id: &Value,
    action: &str,
    params: Option<&serde_json::Map<String, Value>>,
    prompt_queue: &PromptQueueHandle,
    db: ServerDb,
) -> String {
    match action {
        "list" => {
            let sid = params
                .and_then(|p| p.get("sessionId"))
                .and_then(Value::as_str);
            let items = list_queued_prompt_summaries(db.pool(), sid)
                .await
                .unwrap_or_default();
            json!({ "jsonrpc": "2.0", "id": req_id, "result": { "items": items } }).to_string()
        }
        "remove" => {
            let id = params
                .and_then(|p| p.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let removed = take_queued_prompt(db.pool(), id).await.ok().flatten();
            if let Some(ref rec) = removed {
                prompt_queue
                    .broadcast_queue_update_with_db(&db, &rec.session_id)
                    .await;
            }
            json!({ "jsonrpc": "2.0", "id": req_id, "result": { "removed": removed.is_some() } })
                .to_string()
        }
        "steer" | "send_now" => {
            let Some(inflight) = try_track_drain_dispatch() else {
                return json!({"jsonrpc":"2.0","id":req_id,"error":{"code":-32000,"message":"Server is shutting down."}}).to_string();
            };
            let id = params
                .and_then(|p| p.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(rec) = take_queued_prompt(db.pool(), id).await.ok().flatten() {
                let sid = rec.session_id.clone();
                if let Err(_inflight) =
                    prompt_queue.spawn_send_now(db.clone(), rec.clone(), inflight)
                {
                    let _ = requeue_prompt(db.pool(), &rec).await;
                    return json!({"jsonrpc":"2.0","id":req_id,"error":{"code":-32000,"message":"Too many concurrent steer operations in progress."}}).to_string();
                }
                prompt_queue.broadcast_queue_update_with_db(&db, &sid).await;
                json!({"jsonrpc":"2.0","id":req_id,"result":{"accepted":true,"sessionId":sid}})
                    .to_string()
            } else {
                json!({"jsonrpc":"2.0","id":req_id,"result":{"accepted":false}}).to_string()
            }
        }
        _ => {
            let short_action: String = action.chars().take(64).collect();
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32602, "message": format!("Unknown prompt_queue action: {short_action}") }
            })
            .to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_queue_and_steer_prompt_requests() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "session/prompt",
            "params": {
                "sessionId": "s-1",
                "prompt": [{"type": "text", "text": "Focus on tests next"}],
                "_meta": { "redstart": { "queueMode": "steer" } }
            }
        })
        .to_string();
        let parsed = parse_queue_mode_prompt(&req).expect("should parse");
        assert_eq!(parsed.mode, QueueMode::Steer);
        assert_eq!(parsed.session_id, "s-1");
        assert_eq!(parsed.text, "Focus on tests next");
    }

    #[test]
    fn builds_canonical_queue_update_frame() {
        let frame = build_queue_update_frame(
            "s-1",
            &[QueuedPromptSummary {
                id: "q-1".to_owned(),
                session_id: "s-1".to_owned(),
                agent_id: "agy".to_owned(),
                cwd: ".".to_owned(),
                text: "Check clippy".to_owned(),
                display_label: "Check clippy".to_owned(),
                attachment_count: 0,
                created_at: 100,
            }],
        );
        let v: Value = serde_json::from_str(&frame).expect("json");
        assert_eq!(v["method"], "session/update");
        assert_eq!(
            v["params"]["update"]["sessionUpdate"],
            "_redstart_queue_update"
        );
        assert_eq!(v["params"]["update"]["items"][0]["id"], "q-1");
    }
}
