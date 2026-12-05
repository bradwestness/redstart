use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OnceCell, watch};
use tracing::{debug, warn};

use crate::agent::AgentHandle;
use crate::agent_rpc_waiter::extract_error_detail;
pub use crate::agent_rpc_waiter::{is_session_not_found_error, is_transient_busy_error};
use crate::db::ServerDb;

const BUSY_RETRY_DELAYS_MS: [u64; 8] = [250, 400, 650, 1000, 1300, 1600, 2000, 2500];
const PROMPT_REPLY_TIMEOUT: Duration = Duration::from_mins(15);
const RELOAD_REPLY_TIMEOUT: Duration = Duration::from_secs(20);
const CANCEL_SWEEP_RETRY_WINDOW: Duration = Duration::from_millis(2500);
static PROMPT_BATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Returns `true` if `id` is a retry attempt (`attempt > 0`) of a host-managed client or queued
/// prompt so the SQLite indexer never persists duplicate user bubbles on busy retries.
#[must_use]
pub fn is_internal_prompt_retry_id(id: Option<&Value>) -> bool {
    id.and_then(Value::as_str).is_some_and(|s| {
        (s.starts_with("rs-prompt-") || s.starts_with("qprompt-")) && !s.ends_with("-0")
    })
}

/// Returns `true` if `line` is an internal host JSON-RPC response frame that must not be
/// forwarded raw to WebSocket clients.
#[must_use]
pub fn is_internal_host_rpc_frame(line: &str) -> bool {
    if !line.contains("\"id\"") {
        return false;
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if val.get("method").is_some() {
        return false;
    }
    let Some(id_str) = val.get("id").and_then(Value::as_str) else {
        return false;
    };
    id_str.starts_with("rs-list-")
        || id_str.starts_with("rs-prompt-")
        || id_str.starts_with("rs-cat-")
        || id_str.starts_with("rs-open-")
        || id_str.starts_with("qinit-")
        || id_str.starts_with("qload-")
        || id_str.starts_with("qprompt-")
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

struct PendingPromptCleanup {
    agent: AgentHandle,
    session_id: String,
    placeholder_id: Value,
}

impl Drop for PendingPromptCleanup {
    fn drop(&mut self) {
        self.agent
            .unregister_pending_prompt(&self.session_id, &self.placeholder_id);
    }
}

/// Executes a client's `session/prompt` request on the host with automatic `"session not found"`
/// silent reload recovery, lossless oneshot waiting, and transient busy-turn backoff.
///
/// Crucially, transient WebSocket disconnects do NOT abort in-flight retry delivery to the
/// persistent agent; only explicit session preemption (`session/cancel` / steer) or agent restart
/// cancels pending retries.
pub(crate) async fn execute_client_prompt_with_recovery(
    agent: AgentHandle,
    db_cell: Arc<OnceCell<ServerDb>>,
    req_id: Value,
    session_id: String,
    orig_req: Value,
    disconnect_rx: watch::Receiver<bool>,
    placeholder_id: Value,
) -> Option<String> {
    let _cleanup = PendingPromptCleanup {
        agent: agent.clone(),
        session_id: session_id.clone(),
        placeholder_id,
    };
    let batch = PROMPT_BATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow_and_update();
    let (my_preempt_gen, mut preempt_rx) = agent.subscribe_preempt(&session_id);

    let mut reloaded_missing_session = false;
    let mut busy_attempt = 0usize;
    let mut dispatch_idx = 0usize;
    let mut cancel_sweep_retries = 0u8;

    loop {
        if *preempt_rx.borrow() != my_preempt_gen {
            return format_if_connected(&disconnect_rx, || {
                serde_json::to_string(&json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "stopReason": "cancelled" }
                }))
                .ok()
            });
        }
        let internal_id = format!("rs-prompt-{batch}-{dispatch_idx}");
        dispatch_idx += 1;
        let dispatch_started = tokio::time::Instant::now();
        let mut resp = match dispatch_client_prompt_once(
            &agent,
            &orig_req,
            &internal_id,
            &mut gen_rx,
            start_gen,
        )
        .await
        {
            Ok(resp) => resp,
            Err(Some(msg)) => {
                return format_if_connected(&disconnect_rx, || {
                    build_error_response(&req_id, -32000, &msg)
                });
            }
            Err(None) => return None,
        };

        if let Some(err) = resp.get("error").filter(|e| !e.is_null()) {
            let detail = extract_error_detail(err);
            if !reloaded_missing_session && is_session_not_found_error(&detail) {
                reloaded_missing_session = true;
                reload_missing_session(&agent, &db_cell, &session_id, batch).await;
                if *gen_rx.borrow() == start_gen && *preempt_rx.borrow() == my_preempt_gen {
                    continue;
                }
            } else if is_transient_busy_error(&detail) && busy_attempt < BUSY_RETRY_DELAYS_MS.len()
            {
                let delay_ms = BUSY_RETRY_DELAYS_MS[busy_attempt];
                busy_attempt += 1;
                debug!(
                    session_id = %session_id,
                    busy_attempt,
                    delay_ms,
                    "Host backing off transient busy prompt error before retry"
                );
                if sleep_unless_preempted(
                    delay_ms,
                    &mut preempt_rx,
                    my_preempt_gen,
                    &mut gen_rx,
                    start_gen,
                )
                .await
                {
                    continue;
                }
            }
        } else if is_cancel_swept_response(&resp, dispatch_started)
            && *preempt_rx.borrow() == my_preempt_gen
            && cancel_sweep_retries < 2
        {
            cancel_sweep_retries += 1;
            debug!(
                session_id = %session_id,
                cancel_sweep_retries,
                "Prompt was immediately swept up by a prior session/cancel; retrying"
            );
            if sleep_unless_preempted(300, &mut preempt_rx, my_preempt_gen, &mut gen_rx, start_gen)
                .await
            {
                continue;
            }
        }

        return format_if_connected(&disconnect_rx, || {
            if let Some(obj) = resp.as_object_mut() {
                obj.insert("id".to_owned(), req_id);
            }
            serde_json::to_string(&resp).ok()
        });
    }
}

async fn dispatch_client_prompt_once(
    agent: &AgentHandle,
    orig_req: &Value,
    internal_id: &str,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
) -> Result<Value, Option<String>> {
    let mut req_val = orig_req.clone();
    if let Some(obj) = req_val.as_object_mut() {
        obj.insert("id".to_owned(), Value::String(internal_id.to_owned()));
    }
    let req_line = serde_json::to_string(&req_val).map_err(|_| None)?;
    let rpc_rx = agent.register_internal_rpc(internal_id);
    if let Err(err) = agent.send_line(req_line).await {
        agent.remove_internal_rpc(internal_id);
        return Err(Some(err.to_string()));
    }
    await_internal_reply(
        agent,
        rpc_rx,
        gen_rx,
        internal_id,
        start_gen,
        PROMPT_REPLY_TIMEOUT,
    )
    .await
    .ok_or_else(|| Some("Agent connection interrupted".to_owned()))
}

fn format_if_connected(
    disconnect_rx: &watch::Receiver<bool>,
    build: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if *disconnect_rx.borrow() {
        None
    } else {
        build()
    }
}

fn is_cancel_swept_response(resp: &Value, dispatch_started: tokio::time::Instant) -> bool {
    let stop_reason = resp
        .get("result")
        .and_then(|r| r.get("stopReason"))
        .and_then(Value::as_str);
    stop_reason
        .is_some_and(|r| r.eq_ignore_ascii_case("cancelled") || r.eq_ignore_ascii_case("canceled"))
        && dispatch_started.elapsed() < CANCEL_SWEEP_RETRY_WINDOW
}

async fn sleep_unless_preempted(
    delay_ms: u64,
    preempt_rx: &mut watch::Receiver<u64>,
    my_preempt_gen: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
) -> bool {
    let preempted = tokio::select! {
        () = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
        _ = preempt_rx.changed() => *preempt_rx.borrow() != my_preempt_gen,
        _ = gen_rx.changed() => false,
    };
    !preempted && *gen_rx.borrow() == start_gen
}

async fn reload_missing_session(
    agent: &AgentHandle,
    db_cell: &Arc<OnceCell<ServerDb>>,
    session_id: &str,
    batch: u64,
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
    // Do NOT short-circuit via active_session_load when explicitly recovering SessionNotFound.
    if agent
        .try_handle_live_empty_session_load(&load_req)
        .is_none()
    {
        let _ = agent
            .call_internal_rpc(&load_id, load_req, RELOAD_REPLY_TIMEOUT)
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
    agent: &AgentHandle,
    rpc_rx: tokio::sync::oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    internal_id: &str,
    start_gen: u64,
    timeout: Duration,
) -> Option<Value> {
    if *gen_rx.borrow() != start_gen {
        agent.remove_internal_rpc(internal_id);
        return None;
    }
    tokio::select! {
        res = tokio::time::timeout(timeout, rpc_rx) => match res {
            Ok(Ok(val)) => Some(val),
            Ok(Err(_)) => None,
            Err(_) => {
                agent.remove_internal_rpc(internal_id);
                warn!(internal_id, "Timed out waiting for host-managed prompt reply");
                None
            }
        },
        _ = gen_rx.changed() => {
            agent.remove_internal_rpc(internal_id);
            None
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
        assert!(is_transient_busy_error("Active turn is running"));
        assert!(!is_transient_busy_error("Permission denied"));

        assert!(is_session_not_found_error("Session not found: abc"));
        assert!(is_session_not_found_error("unknown session"));
        assert!(!is_session_not_found_error("Invalid params"));

        assert!(!is_internal_prompt_retry_id(Some(&json!("rs-prompt-1-0"))));
        assert!(is_internal_prompt_retry_id(Some(&json!("rs-prompt-1-1"))));
        assert!(!is_internal_prompt_retry_id(Some(&json!("qprompt-1-0"))));
        assert!(is_internal_prompt_retry_id(Some(&json!("qprompt-1-1"))));
        assert!(is_internal_host_rpc_frame(
            r#"{"jsonrpc":"2.0","id":"rs-prompt-1-0","result":{}}"#
        ));
        assert!(is_internal_host_rpc_frame(
            r#"{"jsonrpc":"2.0","id":"qinit-1","result":{}}"#
        ));
        // Must NOT drop an elicitation/create request that mentions "rs-prompt-" in text.
        assert!(!is_internal_host_rpc_frame(
            r#"{"jsonrpc":"2.0","id":"e-1","method":"elicitation/create","params":{"message":"rs-prompt-test"}}"#
        ));
    }
}
