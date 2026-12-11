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
const FANOUT_PLAN_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_FANOUT_EXTRA_CWDS: usize = 12;
const MAX_LIST_SESSIONS: usize = 1000;
const MAX_LIST_ACCUMULATED_BYTES: usize = 4 * 1024 * 1024;

fn push_unique_bounded(hints: &mut Vec<String>, cwd: String) {
    if hints.len() < MAX_FANOUT_EXTRA_CWDS && !cwd.trim().is_empty() && !hints.contains(&cwd) {
        hints.push(cwd);
    }
}

/// Collects recent workspace `cwd` hints prioritizing agent-matching `session_meta` entries and
/// agent-specific disk stores (`opencode.db`, `~/.qwen/projects/`) ahead of cross-agent fallbacks.
pub(crate) async fn collect_cwd_hints_for_agent(
    db_cell: &OnceCell<ServerDb>,
    agent_id: Option<&str>,
) -> Vec<String> {
    let mut hints = Vec::new();
    let mut fallback_cwds = Vec::new();
    if let Ok(db) = db_cell
        .get_or_try_init(|| async {
            let path = ServerDb::default_path();
            match ServerDb::open(&path).await {
                Ok(db) => Ok(db),
                Err(_) => ServerDb::open_in_memory().await,
            }
        })
        .await
    {
        if let Ok(metas) = db.list_meta().await {
            for m in metas.into_iter().take(64) {
                let Some(cwd) = m.cwd.filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                let matches_agent = agent_id.is_some_and(|aid| {
                    m.agent_id
                        .as_deref()
                        .is_some_and(|ma| ma.eq_ignore_ascii_case(aid))
                });
                if matches_agent {
                    push_unique_bounded(&mut hints, cwd);
                } else if fallback_cwds.len() < MAX_FANOUT_EXTRA_CWDS
                    && !fallback_cwds.contains(&cwd)
                {
                    fallback_cwds.push(cwd);
                }
            }
        }
        if let Ok(st) = db.get_client_state().await
            && let Some(cwd) = st.active_cwd.filter(|s| !s.trim().is_empty())
            && !fallback_cwds.contains(&cwd)
        {
            fallback_cwds.insert(0, cwd);
        }
    }
    if let Some(aid) = agent_id {
        for cwd in crate::session_disk_catalog::collect_agent_disk_cwd_hints(aid).await {
            push_unique_bounded(&mut hints, cwd);
        }
    }
    for cwd in fallback_cwds {
        push_unique_bounded(&mut hints, cwd);
    }
    hints
}

/// Runs per-CWD `session/list` fan-out for per-workspace agents (`qwen`, `opencode`) when enabled.
pub(crate) async fn try_fetch_fanout_session_list(
    db_cell: &OnceCell<ServerDb>,
    agent_id: &str,
    agent: &AgentHandle,
    list_req: &str,
) -> Option<Vec<Value>> {
    if !agent.is_per_cwd_lister() {
        return None;
    }
    let hints = collect_cwd_hints_for_agent(db_cell, Some(agent_id)).await;
    let (fanout_id, extra_cwds) = plan_session_list_fanout_async(agent, list_req, hints).await?;
    let merged_line = execute_session_list_fanout(agent, fanout_id, extra_cwds).await?;
    let val = serde_json::from_str::<Value>(&merged_line).ok()?;
    Some(
        val.get("result")
            .and_then(|r| r.get("sessions"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    )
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
        rpc_guard.req_ids.push(rid.clone());
        if agent.send_line(req).await.is_ok() {
            waiters.push(rx);
        } else {
            agent.remove_internal_rpc(&rid);
            rpc_guard.req_ids.pop();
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
    let mut approx_bytes = 0usize;
    'outer: for val in replies.into_iter().flatten() {
        if let Some(arr) = val
            .get("result")
            .and_then(|r| r.get("sessions"))
            .and_then(Value::as_array)
        {
            for sess in arr {
                if merged.len() >= MAX_LIST_SESSIONS || approx_bytes >= MAX_LIST_ACCUMULATED_BYTES {
                    break 'outer;
                }
                let key = sess
                    .get("sessionId")
                    .or_else(|| sess.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(sid) = key
                    && seen.insert(sid)
                {
                    approx_bytes = approx_bytes
                        .saturating_add(serde_json::to_string(sess).map_or(256, |s| s.len()));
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

const MAX_KNOWN_CWDS: usize = 16;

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
/// Parses a `session/list` request lacking an explicit `params.cwd` and returns its JSON-RPC `id`.
#[must_use]
pub(crate) fn parse_unscoped_session_list_id(line: &str) -> Option<Value> {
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
    value.get("id").filter(|v| !v.is_null()).cloned()
}

/// Async version of `plan_fanout_cwds` that performs `canonicalize`/`is_dir` off Tokio worker
/// threads with a bounded timeout and never holds `CanonicalSessionTracker`'s mutex.
pub(crate) async fn plan_session_list_fanout_async(
    agent: &AgentHandle,
    line: &str,
    extra_hints: Vec<String>,
) -> Option<(Value, Vec<String>)> {
    let req_id = parse_unscoped_session_list_id(line)?;
    let (default_cwd, known_cwds) = agent.snapshot_fanout_cwds()?;
    let extras = tokio::time::timeout(
        FANOUT_PLAN_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            resolve_valid_extra_cwds(default_cwd.as_deref(), &known_cwds, &extra_hints)
        }),
    )
    .await
    .ok()
    .and_then(Result::ok)?;
    (!extras.is_empty()).then_some((req_id, extras))
}

pub(crate) fn plan_fanout_cwds<'a>(
    line: &str,
    default_cwd: Option<&str>,
    known_cwds: impl Iterator<Item = &'a String>,
    extra_hints: &'a [String],
) -> Option<(Value, Vec<String>)> {
    let req_id = parse_unscoped_session_list_id(line)?;
    let known: Vec<String> = known_cwds.cloned().collect();
    let extras = resolve_valid_extra_cwds(default_cwd, &known, extra_hints);
    (!extras.is_empty()).then_some((req_id, extras))
}

fn resolve_valid_extra_cwds(
    default_cwd: Option<&str>,
    known_cwds: &[String],
    extra_hints: &[String],
) -> Vec<String> {
    let mut extras = Vec::new();
    for cand in known_cwds.iter().chain(extra_hints.iter()) {
        let Some(canon) = resolve_abs_cwd(cand) else {
            continue;
        };
        if default_cwd == Some(canon.as_str()) {
            continue;
        }
        if !extras.contains(&canon) && Path::new(&canon).is_dir() {
            extras.push(canon);
            if extras.len() >= MAX_FANOUT_EXTRA_CWDS {
                break;
            }
        }
    }
    extras
}

#[cfg(test)]
mod tests {
    use crate::agent_canonical::CanonicalSessionTracker;

    #[test]
    fn enables_per_cwd_session_list_fanout_for_opencode_and_qwen() {
        let dir = std::env::temp_dir();
        let hint = dir.to_string_lossy().into_owned();
        let req = r#"{"jsonrpc":"2.0","id":7,"method":"session/list","params":{}}"#;

        for cmd in ["/opt/homebrew/bin/opencode", "/opt/homebrew/bin/qwen"] {
            let tracker = CanonicalSessionTracker::new(cmd, None);
            let planned = tracker.plan_session_list_fanout(req, std::slice::from_ref(&hint));
            assert!(
                planned.is_some(),
                "expected per-CWD session/list fanout for {cmd}"
            );
        }

        let codex = CanonicalSessionTracker::new("/opt/homebrew/bin/codex-acp", None);
        assert!(
            codex
                .plan_session_list_fanout(req, std::slice::from_ref(&hint))
                .is_none()
        );
    }
}
