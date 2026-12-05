use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::sync::{OnceCell, oneshot};

use crate::agent::AgentHandle;
use crate::agent_dialect::resolve_abs_cwd;
use crate::db::ServerDb;

const FANOUT_LIST_TIMEOUT: Duration = Duration::from_secs(6);

/// Collects recent workspace `cwd` hints from SQLite client state and session metadata
/// so host-side `session/list` fan-out surfaces per-workspace sessions across repos.
pub(crate) async fn collect_cwd_hints(db_cell: &OnceCell<ServerDb>) -> Vec<String> {
    let Ok(db) = db_cell
        .get_or_try_init(|| async {
            let path = ServerDb::default_path();
            match ServerDb::open(&path).await {
                Ok(db) => Ok(db),
                Err(_) => ServerDb::open_in_memory().await,
            }
        })
        .await
    else {
        return Vec::new();
    };
    let mut hints = Vec::new();
    if let Ok(st) = db.get_client_state().await
        && let Some(cwd) = st.active_cwd
        && !cwd.trim().is_empty()
    {
        hints.push(cwd);
    }
    if let Ok(metas) = db.list_meta().await {
        for m in metas.into_iter().take(12) {
            if let Some(cwd) = m.cwd
                && !cwd.trim().is_empty()
                && !hints.contains(&cwd)
            {
                hints.push(cwd);
                if hints.len() >= 4 {
                    break;
                }
            }
        }
    }
    hints
}

struct FanoutRpcGuard<'a> {
    agent: &'a AgentHandle,
    req_ids: Vec<String>,
}

impl Drop for FanoutRpcGuard<'_> {
    fn drop(&mut self) {
        for rid in &self.req_ids {
            self.agent.remove_internal_rpc(rid);
        }
    }
}

async fn await_fanout_reply(
    mut rx: oneshot::Receiver<Value>,
    deadline: tokio::time::Instant,
) -> Option<Value> {
    if let Ok(val) = rx.try_recv() {
        return Some(val);
    }
    tokio::time::timeout_at(deadline, rx)
        .await
        .ok()
        .and_then(Result::ok)
}

/// Executes a host-side multi-`cwd` `session/list` fan-out for per-workspace agents (e.g. Qwen)
/// using lossless per-request `PendingRpcMap` oneshots (immune to broadcast lag) and returns a
/// single deduplicated JSON-RPC response matching `client_req_id`.
pub(crate) async fn execute_session_list_fanout(
    agent: &AgentHandle,
    client_req_id: Value,
    extra_cwds: Vec<String>,
) -> Option<String> {
    static FANOUT_SEQ: AtomicU64 = AtomicU64::new(1);

    let batch = FANOUT_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut rpc_guard = FanoutRpcGuard {
        agent,
        req_ids: Vec::with_capacity(1 + extra_cwds.len()),
    };
    let mut waiters: Vec<oneshot::Receiver<Value>> = Vec::with_capacity(1 + extra_cwds.len());

    let default_id = format!("rs-list-{batch}-0");
    let default_req = json!({
        "jsonrpc": "2.0",
        "id": default_id,
        "method": "session/list",
        "params": {}
    })
    .to_string();
    let default_rx = agent.register_internal_rpc(&default_id);
    rpc_guard.req_ids.push(default_id);
    if agent.send_line(default_req).await.is_err() {
        return None;
    }
    waiters.push(default_rx);

    for (idx, dir) in extra_cwds.iter().enumerate() {
        let rid = format!("rs-list-{batch}-{}", idx + 1);
        let req = json!({
            "jsonrpc": "2.0",
            "id": rid,
            "method": "session/list",
            "params": { "cwd": dir }
        })
        .to_string();
        let rx = agent.register_internal_rpc(&rid);
        if agent.send_line(req).await.is_ok() {
            rpc_guard.req_ids.push(rid);
            waiters.push(rx);
        } else {
            agent.remove_internal_rpc(&rid);
        }
    }

    let deadline = tokio::time::Instant::now() + FANOUT_LIST_TIMEOUT;
    let replies = join_all(
        waiters
            .into_iter()
            .map(|rx| await_fanout_reply(rx, deadline)),
    )
    .await;
    drop(rpc_guard);

    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for val in replies.into_iter().flatten() {
        if let Some(arr) = val
            .get("result")
            .and_then(|r| r.get("sessions"))
            .and_then(Value::as_array)
        {
            for sess in arr {
                let key = sess
                    .get("sessionId")
                    .or_else(|| sess.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(sid) = key
                    && seen.insert(sid)
                {
                    merged.push(sess.clone());
                }
            }
        }
    }

    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": client_req_id,
        "result": { "sessions": merged }
    }))
    .ok()
}

const MAX_KNOWN_CWDS: usize = 8;

/// Records a recently observed workspace directory at the front of `known`, deduplicating and
/// bounding the history to `MAX_KNOWN_CWDS`.
pub(crate) fn record_known_cwd(known: &mut std::collections::VecDeque<String>, cwd: String) {
    if let Some(pos) = known.iter().position(|c| c == &cwd) {
        known.remove(pos);
    }
    known.push_front(cwd);
    while known.len() > MAX_KNOWN_CWDS {
        known.pop_back();
    }
}

/// Plans `(req_id, extra_cwds)` when an inbound `session/list {}` (no `cwd`) should fan out
/// across known workspace directories for a per-`cwd` agent such as `qwen`.
pub(crate) fn plan_fanout_cwds<'a>(
    line: &str,
    default_cwd: Option<&str>,
    known_cwds: impl Iterator<Item = &'a String>,
    extra_hints: &'a [String],
) -> Option<(Value, Vec<String>)> {
    if !line.contains("\"session/list\"") {
        return None;
    }
    let value = serde_json::from_str::<Value>(line).ok()?;
    if value.get("method").and_then(Value::as_str) != Some("session/list") {
        return None;
    }
    if value
        .get("params")
        .and_then(|p| p.get("cwd"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        return None;
    }
    let req_id = value.get("id").filter(|v| !v.is_null())?.clone();
    let mut extras = Vec::new();
    for cand in known_cwds.chain(extra_hints.iter()) {
        let Some(canon) = resolve_abs_cwd(cand) else {
            continue;
        };
        if default_cwd == Some(canon.as_str()) {
            continue;
        }
        if !extras.contains(&canon) && Path::new(&canon).is_dir() {
            extras.push(canon);
            if extras.len() >= 4 {
                break;
            }
        }
    }
    if extras.is_empty() {
        None
    } else {
        Some((req_id, extras))
    }
}
