use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::sync::{oneshot, watch};
use tracing::warn;

const MAX_PREEMPT_ENTRIES: usize = 256;

/// Lossless oneshot registry for internal host JSON-RPC calls (`qprompt-*`, `rs-prompt-*`,
/// `qinit-*`, `qload-*`, etc.) resolved directly inside `stdout_task` so broadcast lag can NEVER
/// drop an internal RPC reply.
#[derive(Clone, Default)]
pub(crate) struct PendingRpcMap {
    inner: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
}

impl PendingRpcMap {
    pub(crate) fn register(&self, req_id: &str) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(req_id.to_owned(), tx);
        rx
    }

    pub(crate) fn remove(&self, req_id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(req_id);
    }

    pub(crate) fn try_resolve(&self, line: &str) {
        let has_waiters = !self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        if !has_waiters || !line.contains("\"id\"") {
            return;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if val.get("method").is_some() {
            return;
        }
        let Some(id_str) = val.get("id").and_then(Value::as_str) else {
            return;
        };
        let tx = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id_str);
        if let Some(sender) = tx {
            let _ = sender.send(val);
        }
    }

    pub(crate) fn reset(&self) {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

/// Per-session monotonic preemption tracker used to immediately interrupt sleeping retry/wait
/// loops when a newer steer or manual `session/cancel` arrives for the same session.
#[derive(Clone, Default)]
pub(crate) struct SessionPreemptTracker {
    inner: Arc<Mutex<HashMap<String, watch::Sender<u64>>>>,
}

impl SessionPreemptTracker {
    pub(crate) fn preempt(&self, session_id: &str) -> u64 {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune_if_needed(&mut guard);
        let tx = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| watch::channel(0u64).0);
        let next = tx.borrow().wrapping_add(1);
        let _ = tx.send(next);
        next
    }

    pub(crate) fn subscribe(&self, session_id: &str) -> (u64, watch::Receiver<u64>) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune_if_needed(&mut guard);
        let tx = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| watch::channel(0u64).0);
        let current = *tx.borrow();
        (current, tx.subscribe())
    }

    fn prune_if_needed(map: &mut HashMap<String, watch::Sender<u64>>) {
        if map.len() >= MAX_PREEMPT_ENTRIES {
            map.retain(|_, tx| tx.receiver_count() > 0);
        }
    }
}

/// Builds a canonical server-initiated ACP `initialize` request advertising full host-supported
/// client capabilities (`terminal` + `elicitation`) so background initializations never poison
/// `InitCache` with empty `clientCapabilities: {}`.
#[must_use]
pub(crate) fn build_host_initialize_request(req_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "terminal": true,
                "elicitation": {
                    "form": {},
                    "url": {}
                }
            },
            "clientInfo": {
                "name": "redstart-server",
                "version": env!("CARGO_PKG_VERSION")
            },
            "_meta": {
                "redstart": {
                    "supportedCanonicalVersions": [1]
                }
            }
        }
    })
    .to_string()
}

/// Extracts combined human-readable text from a JSON-RPC `error` object (`message` + `data`).
#[must_use]
pub(crate) fn extract_error_detail(err: &Value) -> String {
    let msg = err.get("message").and_then(Value::as_str).unwrap_or("");
    let data = err
        .get("data")
        .and_then(|d| {
            d.as_str()
                .or_else(|| d.get("details").and_then(Value::as_str))
                .or_else(|| d.get("message").and_then(Value::as_str))
        })
        .unwrap_or("");
    if data.is_empty() {
        msg.to_owned()
    } else if msg.is_empty() {
        data.to_owned()
    } else {
        format!("{msg} ({data})")
    }
}

/// Unified busy/cancelling error classifier shared across `prompt_queue`, `agent_prompt_retry`,
/// and `indexer`.
#[must_use]
pub fn is_transient_busy_error(raw_message: &str) -> bool {
    let low = raw_message.to_ascii_lowercase();
    low.contains("being cancelled")
        || low.contains("being canceled")
        || low.contains("wait for it to finish")
        || low.contains("already running")
        || low.contains("prompt in progress")
        || low.contains("in progress")
        || low.contains("session is busy")
        || low.contains("busy")
        || low.contains("active turn")
        || low.contains("turn is running")
        || low.contains("concurrent")
        || low.contains("cancel")
        || low.contains("aborted")
}

/// Unified missing-session error classifier.
#[must_use]
pub fn is_session_not_found_error(raw_message: &str) -> bool {
    let low = raw_message.to_ascii_lowercase();
    low.contains("session not found")
        || low.contains("unknown session")
        || low.contains("not loaded")
}

/// Outcome of awaiting an internal host-dispatched `session/prompt` reply.
pub(crate) enum PromptOutcome {
    Done(Option<String>),
    Busy,
    SessionNotFound,
    ChildRestarted,
    Preempted,
    Failed(String),
}

pub(crate) async fn ensure_agent_init_for_queue(
    agent: &crate::agent::AgentHandle,
    gen_rx: &mut watch::Receiver<u64>,
    seq: u64,
    start_gen: u64,
) -> bool {
    let init_id = format!("qinit-{seq}");
    let init_req = build_host_initialize_request(&init_id);
    if agent
        .try_handle_initialize_coalesced(&init_req)
        .await
        .is_some()
    {
        return *gen_rx.borrow() == start_gen;
    }
    agent
        .call_internal_rpc(&init_id, init_req, std::time::Duration::from_secs(15))
        .await
        .is_ok_and(|v| v.get("error").is_none_or(Value::is_null))
        && *gen_rx.borrow() == start_gen
}

pub(crate) async fn load_session_for_queued_prompt(
    db: &crate::db::ServerDb,
    agent: &crate::agent::AgentHandle,
    gen_rx: &mut watch::Receiver<u64>,
    item: &crate::db::QueuedPromptRecord,
    seq: u64,
    start_gen: u64,
) -> bool {
    let mut cwd = item.cwd.trim().to_owned();
    if cwd.is_empty()
        && let Ok(meta) = db.list_meta().await
        && let Some(found) = meta
            .into_iter()
            .find(|m| m.session_id == item.session_id)
            .and_then(|m| m.cwd)
            .filter(|c| !c.trim().is_empty())
    {
        cwd = found;
    }
    if cwd.is_empty() {
        cwd = agent.default_cwd().unwrap_or_else(|| ".".to_owned());
    }
    let load_id = format!("qload-{seq}");
    let load_req = json!({
        "jsonrpc": "2.0",
        "id": load_id,
        "method": "session/load",
        "params": { "sessionId": item.session_id, "cwd": cwd, "mcpServers": [] }
    })
    .to_string();
    let _ = agent
        .call_internal_rpc(&load_id, load_req, std::time::Duration::from_secs(20))
        .await;
    *gen_rx.borrow() == start_gen
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn await_queue_rpc_reply(
    agent: &crate::agent::AgentHandle,
    rpc_rx: oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    preempt_rx: &mut watch::Receiver<u64>,
    req_id: &str,
    start_gen: u64,
    my_preempt_gen: u64,
    timeout: std::time::Duration,
) -> PromptOutcome {
    if *gen_rx.borrow() != start_gen {
        agent.remove_internal_rpc(req_id);
        return PromptOutcome::ChildRestarted;
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        agent.remove_internal_rpc(req_id);
        return PromptOutcome::Preempted;
    }
    tokio::select! {
        res = tokio::time::timeout(timeout, rpc_rx) => match res {
            Ok(Ok(val)) => {
                if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                    let detail = extract_error_detail(err);
                    if is_session_not_found_error(&detail) {
                        return PromptOutcome::SessionNotFound;
                    }
                    if is_transient_busy_error(&detail) {
                        return PromptOutcome::Busy;
                    }
                    return PromptOutcome::Failed(detail);
                }
                let stop_reason = val
                    .get("result")
                    .and_then(|r| r.get("stopReason"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                PromptOutcome::Done(stop_reason)
            }
            Ok(Err(_)) => PromptOutcome::ChildRestarted,
            Err(_) => {
                agent.remove_internal_rpc(req_id);
                PromptOutcome::Failed("timed out waiting for queued prompt".to_owned())
            }
        },
        changed = gen_rx.changed() => {
            agent.remove_internal_rpc(req_id);
            if changed.is_err() || *gen_rx.borrow() != start_gen {
                PromptOutcome::ChildRestarted
            } else {
                PromptOutcome::Failed("agent generation watch closed".to_owned())
            }
        }
        _ = preempt_rx.changed() => {
            agent.remove_internal_rpc(req_id);
            PromptOutcome::Preempted
        }
    }
}

/// Reads a single newline-delimited line from `reader` without exceeding `max_bytes` in memory.
pub(crate) async fn read_bounded_line_lossy<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>>
where
    R: AsyncBufRead + Unpin,
{
    buf.clear();
    let mut truncated = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !truncated {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..nl_pos];
            if !truncated {
                let remaining = max_bytes.saturating_sub(buf.len());
                if chunk.len() <= remaining {
                    buf.extend_from_slice(chunk);
                } else {
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                }
            }
            reader.consume(nl_pos + 1);
            break;
        }
        if !truncated {
            let remaining = max_bytes.saturating_sub(buf.len());
            if available.len() <= remaining {
                buf.extend_from_slice(available);
            } else {
                buf.extend_from_slice(&available[..remaining]);
                truncated = true;
            }
        }
        let len = available.len();
        reader.consume(len);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    if truncated {
        warn!(max_bytes, "Truncated oversized line from ACP child process");
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

#[must_use]
pub(crate) fn extract_cancel_session_id(line: &str) -> Option<String> {
    if !line.contains("\"session/cancel\"") {
        return None;
    }
    let v = serde_json::from_str::<Value>(line).ok()?;
    if v.get("method").and_then(Value::as_str) != Some("session/cancel") {
        return None;
    }
    v.get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn sync_live_empty_from_direct_config_reply(
    agent: &crate::agent::AgentHandle,
    resp: &str,
) {
    if let Ok(v) = serde_json::from_str::<Value>(resp)
        && let Some(opts) = v.get("result").and_then(|r| r.get("configOptions"))
        && let Some(sid) = v
            .get("result")
            .and_then(|r| r.get("_meta"))
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
    {
        agent.update_live_empty_config_options(sid, opts);
    }
}

const CANCEL_SETTLE_TIMEOUT: Duration = Duration::from_secs(6);

#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare_queue_dispatch(
    agent: &crate::agent::AgentHandle,
    item: &crate::db::QueuedPromptRecord,
    cancel_first: bool,
    seq: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    preempt_rx: &mut watch::Receiver<u64>,
    my_preempt_gen: u64,
) -> Option<(bool, bool)> {
    if *preempt_rx.borrow() != my_preempt_gen {
        return Some((false, true));
    }
    if cancel_first {
        let _ = agent
            .wait_for_prompts_idle(
                &item.session_id,
                gen_rx,
                start_gen,
                preempt_rx,
                my_preempt_gen,
                CANCEL_SETTLE_TIMEOUT,
            )
            .await;
        if *preempt_rx.borrow() != my_preempt_gen {
            return Some((false, true));
        }
    }
    if !ensure_agent_init_for_queue(agent, gen_rx, seq, start_gen).await {
        warn!(queue_id = %item.id, session_id = %item.session_id, "Queued prompt init failed; re-queueing");
        return Some((true, false));
    }
    None
}

pub(crate) async fn wait_queue_retry_delay(
    delay_ms: u64,
    preempt_rx: &mut watch::Receiver<u64>,
    my_preempt_gen: u64,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    queue_id: &str,
) -> Option<(bool, bool)> {
    if delay_ms > 0 {
        let preempted = tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
            _ = preempt_rx.changed() => *preempt_rx.borrow() != my_preempt_gen,
            _ = gen_rx.changed() => false,
        };
        if preempted {
            return Some((false, true));
        }
    }
    if *gen_rx.borrow() != start_gen {
        warn!(
            queue_id,
            "Agent restarted before queued prompt dispatch; re-queueing"
        );
        return Some((true, false));
    }
    if *preempt_rx.borrow() != my_preempt_gen {
        return Some((false, true));
    }
    None
}
