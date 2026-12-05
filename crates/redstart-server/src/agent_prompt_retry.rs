use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast, watch};
use tracing::{debug, warn};

use crate::agent::AgentHandle;
use crate::db::ServerDb;

const BUSY_RETRY_DELAYS_MS: [u64; 8] = [350, 500, 750, 1000, 1300, 1600, 2000, 2500];
const PROMPT_REPLY_TIMEOUT: Duration = Duration::from_mins(15);
const RELOAD_REPLY_TIMEOUT: Duration = Duration::from_secs(20);
static PROMPT_BATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Returns `true` when an ACP `session/prompt` error indicates a transient busy/cancelling
/// previous turn that is safe to retry with backoff on the host.
#[must_use]
pub fn is_transient_busy_error(raw_message: &str) -> bool {
    let low = raw_message.to_ascii_lowercase();
    low.contains("being cancelled")
        || low.contains("being canceled")
        || low.contains("wait for it to finish")
        || low.contains("already running")
        || low.contains("prompt in progress")
        || low.contains("session is busy")
}

/// Returns `true` when an ACP `session/prompt` error indicates the agent process lost or has not
/// yet loaded the target session into memory.
#[must_use]
pub fn is_session_not_found_error(raw_message: &str) -> bool {
    let low = raw_message.to_ascii_lowercase();
    low.contains("session not found")
        || low.contains("unknown session")
        || low.contains("not loaded")
}

/// Returns `true` if `id` is a retry attempt (`attempt > 0`) of a host-managed client prompt.
#[must_use]
pub fn is_internal_prompt_retry_id(id: Option<&Value>) -> bool {
    id.and_then(Value::as_str)
        .is_some_and(|s| s.starts_with("rs-prompt-") && !s.ends_with("-0"))
}

/// Returns `true` if `line` is an internal host prompt/load/catalog response frame that must not
/// be forwarded raw to WebSocket clients.
#[must_use]
pub fn is_internal_host_rpc_frame(line: &str) -> bool {
    line.contains("\"rs-list-")
        || line.contains("\"rs-prompt-")
        || line.contains("\"rs-cat-")
        || line.contains("\"rs-open-")
}

/// Parses an inbound client `session/prompt` JSON-RPC request for host-managed retry/recovery.
#[must_use]
pub fn parse_client_prompt_request(line: &str) -> Option<(Value, String, Value)> {
    if !line.contains("\"session/prompt\"") {
        return None;
    }
    let val: Value = serde_json::from_str(line).ok()?;
    if val.get("method").and_then(Value::as_str) != Some("session/prompt") {
        return None;
    }
    let req_id = val.get("id").filter(|v| !v.is_null())?.clone();
    let sid = val
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_owned();
    Some((req_id, sid, val))
}

/// Executes a client's `session/prompt` request on the host with automatic `"session not found"`
/// silent reload recovery and transient busy-turn backoff, returning the final JSON-RPC response
/// rewritten to the client's original `req_id`.
pub(crate) async fn execute_client_prompt_with_recovery(
    agent: AgentHandle,
    db_cell: Arc<OnceCell<ServerDb>>,
    req_id: Value,
    session_id: String,
    orig_req: Value,
    mut cancel_rx: watch::Receiver<bool>,
) -> Option<String> {
    let batch = PROMPT_BATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rx = agent.subscribe();
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow_and_update();

    let mut reloaded_missing_session = false;
    let mut busy_attempt = 0usize;
    let mut dispatch_idx = 0usize;

    loop {
        if *cancel_rx.borrow() {
            return None;
        }
        let internal_id = format!("rs-prompt-{batch}-{dispatch_idx}");
        dispatch_idx += 1;

        let mut req_val = orig_req.clone();
        if let Some(obj) = req_val.as_object_mut() {
            obj.insert("id".to_owned(), Value::String(internal_id.clone()));
        }
        let Ok(req_line) = serde_json::to_string(&req_val) else {
            return None;
        };
        if let Err(err) = agent.send_line(req_line).await {
            return build_error_response(&req_id, -32000, &err.to_string());
        }

        let Some(mut resp) = await_internal_reply(
            &mut rx,
            &mut gen_rx,
            &mut cancel_rx,
            &internal_id,
            start_gen,
            PROMPT_REPLY_TIMEOUT,
        )
        .await
        else {
            if *cancel_rx.borrow() {
                return None;
            }
            return build_error_response(&req_id, -32000, "Agent connection interrupted");
        };

        let err_msg = resp
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        if let Some(msg) = err_msg {
            if !reloaded_missing_session && is_session_not_found_error(&msg) {
                reloaded_missing_session = true;
                reload_missing_session(
                    &agent,
                    &db_cell,
                    &mut rx,
                    &mut gen_rx,
                    &mut cancel_rx,
                    &session_id,
                    batch,
                    start_gen,
                )
                .await;
                if *gen_rx.borrow() == start_gen && !*cancel_rx.borrow() {
                    continue;
                }
            } else if is_transient_busy_error(&msg) && busy_attempt < BUSY_RETRY_DELAYS_MS.len() {
                let delay_ms = BUSY_RETRY_DELAYS_MS[busy_attempt];
                busy_attempt += 1;
                debug!(
                    session_id = %session_id,
                    busy_attempt,
                    delay_ms,
                    "Host backing off transient busy prompt error before retry"
                );
                let cancelled = tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
                    _ = cancel_rx.changed() => *cancel_rx.borrow(),
                };
                if cancelled {
                    return None;
                }
                if *gen_rx.borrow() == start_gen {
                    continue;
                }
            }
        }

        if let Some(obj) = resp.as_object_mut() {
            obj.insert("id".to_owned(), req_id);
        }
        return serde_json::to_string(&resp).ok();
    }
}

#[allow(clippy::too_many_arguments)]
async fn reload_missing_session(
    agent: &AgentHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut watch::Receiver<u64>,
    cancel_rx: &mut watch::Receiver<bool>,
    session_id: &str,
    batch: u64,
    start_gen: u64,
) {
    debug!(
        session_id = %session_id,
        "Host recovering missing session via silent session/load before retrying prompt"
    );
    let cwd = resolve_session_cwd(agent, db_cell, session_id).await;
    let load_id = format!("rs-prompt-load-{batch}");
    let load_req = json!({
        "jsonrpc": "2.0",
        "id": load_id,
        "method": "session/load",
        "params": {
            "sessionId": session_id,
            "cwd": cwd,
            "mcpServers": []
        }
    })
    .to_string();
    if agent.try_handle_active_session_load(&load_req).is_none()
        && agent
            .try_handle_live_empty_session_load(&load_req)
            .is_none()
        && agent.send_line(load_req).await.is_ok()
    {
        let _ = await_internal_reply(
            rx,
            gen_rx,
            cancel_rx,
            &load_id,
            start_gen,
            RELOAD_REPLY_TIMEOUT,
        )
        .await;
    }
}

async fn resolve_session_cwd(
    agent: &AgentHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
    session_id: &str,
) -> String {
    if let Some(db) = db_cell.get()
        && let Ok(meta_list) = db.list_meta().await
        && let Some(cwd) = meta_list
            .into_iter()
            .find(|m| m.session_id == session_id)
            .and_then(|m| m.cwd)
            .filter(|c| !c.trim().is_empty())
    {
        return cwd;
    }
    agent.default_cwd().unwrap_or_else(|| ".".to_owned())
}

async fn await_internal_reply(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    gen_rx: &mut watch::Receiver<u64>,
    cancel_rx: &mut watch::Receiver<bool>,
    internal_id: &str,
    start_gen: u64,
    timeout: Duration,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if *gen_rx.borrow() != start_gen || *cancel_rx.borrow() {
            return None;
        }
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            warn!(
                internal_id,
                "Timed out waiting for host-managed prompt reply"
            );
            return None;
        }
        tokio::select! {
            res = tokio::time::timeout(rem, rx.recv()) => match res {
                Ok(Ok(frame)) => {
                    if !frame.line.contains(internal_id) {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(&frame.line) else {
                        continue;
                    };
                    if val.get("method").is_none()
                        && val.get("id").and_then(Value::as_str) == Some(internal_id)
                    {
                        return Some(val);
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return None,
            },
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    return None;
                }
            }
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    return None;
                }
            }
        }
    }
}

fn build_error_response(req_id: &Value, code: i64, message: &str) -> Option<String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "error": { "code": code, "message": message }
    }))
    .ok()
}

/// Tracks in-flight `session/load` requests initiated by a single WebSocket connection so
/// historical `session/update` replay bursts triggered by background queue runners, schedulers,
/// or other connected devices are never broadcast into unrelated live client timelines.
#[derive(Default)]
pub(crate) struct ClientLoadTracker {
    loads: std::collections::HashMap<String, Vec<Value>>,
}

impl ClientLoadTracker {
    pub(crate) fn observe_inbound(&mut self, line: &str) {
        if !line.contains("\"session/load\"") {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if value.get("method").and_then(Value::as_str) != Some("session/load") {
            return;
        }
        let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() else {
            return;
        };
        let Some(sid) = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let ids = self.loads.entry(sid.to_owned()).or_default();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }

    pub(crate) fn should_forward(&mut self, frame: &crate::agent::OutboundFrame) -> bool {
        if let Some(ref load_sid) = frame.loading_session_id {
            return self.loads.contains_key(load_sid);
        }
        if !self.loads.is_empty()
            && frame.line.contains("\"id\"")
            && let Ok(value) = serde_json::from_str::<Value>(&frame.line)
            && value.get("method").is_none()
            && let Some(resp_id) = value.get("id")
        {
            self.loads.retain(|_, ids| {
                ids.retain(|id| id != resp_id);
                !ids.is_empty()
            });
        }
        true
    }

    pub(crate) fn clear(&mut self) {
        self.loads.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_retryable_prompt_errors_and_ids() {
        assert!(is_transient_busy_error(
            "Session is busy, wait for it to finish"
        ));
        assert!(is_transient_busy_error("Turn is being cancelled"));
        assert!(!is_transient_busy_error("Permission denied"));

        assert!(is_session_not_found_error("Session not found: abc"));
        assert!(is_session_not_found_error("unknown session"));
        assert!(!is_session_not_found_error("Invalid params"));

        assert!(!is_internal_prompt_retry_id(Some(&json!("rs-prompt-1-0"))));
        assert!(is_internal_prompt_retry_id(Some(&json!("rs-prompt-1-1"))));
        assert!(is_internal_host_rpc_frame(
            r#"{"jsonrpc":"2.0","id":"rs-prompt-1-0","result":{}}"#
        ));
    }
}
