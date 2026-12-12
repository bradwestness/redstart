use std::collections::HashMap;
use std::time::{Duration, Instant as StdInstant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use tracing::warn;

use crate::agent_rpc_waiter::{PreemptRx, extract_error_detail};
/// Snapshot of an in-flight ACP prompt turn tracked on the server so reconnecting Web/Mobile
/// clients immediately recover live working/thinking status after refresh or backgrounding.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActiveTurnInfo {
    pub session_id: String,
    pub label: String,
    pub started_at: u64,
}

pub(crate) const MAX_BG_TOOL_SESSIONS: usize = 128;
const MAX_BG_TOOLS_PER_SESSION: usize = 32;
pub(crate) const BG_TOOL_TTL: Duration = Duration::from_hours(2);

#[must_use]
pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Debug, Clone)]
struct BgToolEntry {
    label: String,
    last_seen: StdInstant,
    started_at: u64,
}

/// Tracks open background-capable tool calls (`run_workflow`, `invoke_subagent`, `schedule`)
/// per session so long-running workflows remain visible across clients and keep prompt liveness
/// alive past the idle silence window.
#[derive(Default)]
pub(crate) struct BgToolRegistry {
    sessions: HashMap<String, HashMap<String, BgToolEntry>>,
}

impl BgToolRegistry {
    pub(crate) fn observe(
        &mut self,
        sid: &str,
        tool_id: &str,
        name: &str,
        title: &str,
        is_terminal: bool,
        now: StdInstant,
    ) {
        self.prune_expired(now);
        if is_terminal {
            if let Some(tools) = self.sessions.get_mut(sid) {
                tools.remove(tool_id);
                if tools.is_empty() {
                    self.sessions.remove(sid);
                }
            }
            return;
        }
        if let Some(entry) = self.sessions.get_mut(sid).and_then(|t| t.get_mut(tool_id)) {
            entry.last_seen = now;
            if let Some(lbl) = bg_tool_label(name, title) {
                lbl.clone_into(&mut entry.label);
            }
        } else if let Some(label) = bg_tool_label(name, title) {
            self.insert(sid, tool_id, label, now);
        }
    }

    pub(crate) fn remove_session(&mut self, sid: &str) {
        self.sessions.remove(sid);
    }

    pub(crate) fn has_open_at(&mut self, sid: &str, now: StdInstant) -> bool {
        let Some(tools) = self.sessions.get_mut(sid) else {
            return false;
        };
        tools.retain(|_, e| now.saturating_duration_since(e.last_seen) < BG_TOOL_TTL);
        if tools.is_empty() {
            self.sessions.remove(sid);
            false
        } else {
            true
        }
    }

    pub(crate) fn open_turns_at(&mut self, now: StdInstant) -> Vec<ActiveTurnInfo> {
        self.prune_expired(now);
        self.sessions
            .iter()
            .filter_map(|(sid, tools)| {
                let latest = tools.values().max_by_key(|e| e.last_seen)?;
                let started_at = tools
                    .values()
                    .map(|e| e.started_at)
                    .min()
                    .unwrap_or(latest.started_at);
                Some(ActiveTurnInfo {
                    session_id: sid.clone(),
                    label: latest.label.clone(),
                    started_at,
                })
            })
            .collect()
    }

    fn insert(&mut self, sid: &str, tool_id: &str, label: &str, now: StdInstant) {
        if !self.sessions.contains_key(sid)
            && self.sessions.len() >= MAX_BG_TOOL_SESSIONS
            && let Some(oldest_sid) = self
                .sessions
                .iter()
                .min_by_key(|(_, tools)| tools.values().map(|e| e.last_seen).max())
                .map(|(k, _)| k.clone())
        {
            self.sessions.remove(&oldest_sid);
        }
        let tools = self.sessions.entry(sid.to_owned()).or_default();
        if tools.len() >= MAX_BG_TOOLS_PER_SESSION
            && let Some(oldest_tid) = tools
                .iter()
                .min_by_key(|(_, e)| e.last_seen)
                .map(|(k, _)| k.clone())
        {
            tools.remove(&oldest_tid);
        }
        tools.insert(
            tool_id.to_owned(),
            BgToolEntry {
                label: label.to_owned(),
                last_seen: now,
                started_at: now_unix_secs(),
            },
        );
    }

    fn prune_expired(&mut self, now: StdInstant) {
        self.sessions.retain(|_, tools| {
            tools.retain(|_, e| now.saturating_duration_since(e.last_seen) < BG_TOOL_TTL);
            !tools.is_empty()
        });
    }
}

/// Returns the user-facing activity label if `name`/`title` identifies a background-capable tool.
#[must_use]
pub(crate) fn bg_tool_label(name: &str, title: &str) -> Option<&'static str> {
    let matches_any = |needle: &str, run_needle: &str| {
        let (n, t) = (name.trim(), title.trim());
        n.eq_ignore_ascii_case(needle)
            || t.eq_ignore_ascii_case(needle)
            || t.eq_ignore_ascii_case(run_needle)
    };
    if matches_any("run_workflow", "run run_workflow") {
        Some("Running workflow…")
    } else if matches_any("invoke_subagent", "run invoke_subagent") {
        Some("Running subagent…")
    } else if matches_any("schedule", "run schedule") {
        Some("Waiting on schedule…")
    } else {
        None
    }
}

/// Idle silence window before a host-managed prompt reply times out when no stdout activity,
/// open background tool (`run_workflow`/`invoke_subagent`/`schedule`), or pending interactive
/// prompt (`elicitation`/`permission`) is active.
pub(crate) const PROMPT_IDLE_TIMEOUT: Duration = Duration::from_mins(15);

/// Absolute upper bound for a single host-managed prompt turn even with continuous activity,
/// guarding against runaway/zombie child processes that never emit a JSON-RPC reply.
pub(crate) const PROMPT_MAX_DURATION: Duration = Duration::from_hours(4);

/// Interval between liveness checks once a prompt turn outlives `PROMPT_IDLE_TIMEOUT`.
pub(crate) const LIVENESS_POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Outcome of awaiting an internal host-managed JSON-RPC prompt response with liveness checks.
#[derive(Debug)]
pub(crate) enum WaitReplyOutcome {
    Reply(Value),
    ChannelClosed,
    TimedOut,
    ChildRestarted,
    Preempted,
}

async fn wait_preempt(preempt: &mut Option<(&mut PreemptRx, u64)>) -> bool {
    match preempt {
        Some((rx, _)) => rx.changed().await.is_ok(),
        None => std::future::pending::<bool>().await,
    }
}

/// Awaits `rpc_rx` for a host-managed `session/prompt` reply while watching child restarts
/// (`gen_rx`) and optional preemption (`preempt`).
///
/// Unlike a fixed wall-clock timeout, this helper extends past `idle_timeout` (up to
/// `max_duration`) whenever `is_alive()` returns `true` — e.g. while a `run_workflow` or
/// `invoke_subagent` tool is running, an elicitation/permission prompt is awaiting user input,
/// or stdout frames were recently observed for the session.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn await_prompt_reply_with_liveness<F>(
    mut rpc_rx: oneshot::Receiver<Value>,
    gen_rx: &mut watch::Receiver<u64>,
    start_gen: u64,
    mut preempt: Option<(&mut PreemptRx, u64)>,
    idle_timeout: Duration,
    max_duration: Duration,
    poll_interval: Duration,
    mut is_alive: F,
) -> WaitReplyOutcome
where
    F: FnMut() -> bool,
{
    let started = Instant::now();
    let max_deadline = started + max_duration;
    let effective_poll = poll_interval.max(Duration::from_millis(1));

    loop {
        if *gen_rx.borrow() != start_gen {
            return WaitReplyOutcome::ChildRestarted;
        }
        if let Some((rx, my_gen)) = preempt.as_ref()
            && rx.borrow().generation != *my_gen
        {
            return WaitReplyOutcome::Preempted;
        }
        let now = Instant::now();
        if now >= max_deadline {
            return WaitReplyOutcome::TimedOut;
        }
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= idle_timeout && !is_alive() {
            return WaitReplyOutcome::TimedOut;
        }
        let next_check = if elapsed < idle_timeout {
            (started + idle_timeout).min(max_deadline)
        } else {
            (now + effective_poll).min(max_deadline)
        };
        let slice = next_check.saturating_duration_since(now);

        tokio::select! {
            res = &mut rpc_rx => {
                return match res {
                    Ok(val) => WaitReplyOutcome::Reply(val),
                    Err(_) if *gen_rx.borrow() != start_gen => WaitReplyOutcome::ChildRestarted,
                    Err(_) => WaitReplyOutcome::ChannelClosed,
                };
            }
            changed = gen_rx.changed() => {
                if changed.is_err() || *gen_rx.borrow() != start_gen {
                    return WaitReplyOutcome::ChildRestarted;
                }
            }
            ok = wait_preempt(&mut preempt) => {
                if !ok {
                    preempt = None;
                } else if let Some((rx, my_gen)) = preempt.as_ref()
                    && rx.borrow().generation != *my_gen
                {
                    return WaitReplyOutcome::Preempted;
                }
            }
            () = tokio::time::sleep(slice) => {}
        }
    }
}

/// Returns `true` when a `session/load` JSON-RPC error indicates the session is already loaded.
#[must_use]
pub(crate) fn is_already_loaded_error(err: &Value) -> bool {
    let low = extract_error_detail(err).to_ascii_lowercase();
    low.contains("already loaded") || low.contains("already active") || low.contains("already open")
}

/// Evaluates a host-initiated `session/load` recovery reply, logging concrete error/timeout reasons.
pub(crate) fn evaluate_session_load_reply(
    res: Result<Result<Value, oneshot::error::RecvError>, tokio::time::error::Elapsed>,
    session_id: &str,
    load_id: &str,
) -> Result<(), String> {
    match res {
        Ok(Ok(val)) => {
            if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                if is_already_loaded_error(err) {
                    return Ok(());
                }
                let detail = extract_error_detail(err);
                let msg = if detail.is_empty() {
                    "session/load returned error".to_owned()
                } else {
                    detail
                };
                warn!(session_id, load_id, error = %msg, "Host session/load recovery returned RPC error");
                return Err(msg);
            }
            Ok(())
        }
        Ok(Err(_)) => {
            warn!(
                session_id,
                load_id, "Host session/load recovery RPC channel closed"
            );
            Err("session/load RPC channel closed".to_owned())
        }
        Err(_) => {
            warn!(
                session_id,
                load_id, "Timed out waiting for host session/load recovery reply"
            );
            Err("timed out waiting for session/load reply".to_owned())
        }
    }
}

/// Merges active foreground prompt turns with open background tool turns (`run_workflow`,
/// `invoke_subagent`, `schedule`) without duplicating sessions. When both exist for the same
/// session, a generic foreground label (`"Thinking…"` / `"Working…"`) is upgraded to the more
/// descriptive background workflow label.
#[must_use]
pub(crate) fn merge_active_and_bg_turns(
    mut active: Vec<ActiveTurnInfo>,
    bg: Vec<ActiveTurnInfo>,
) -> Vec<ActiveTurnInfo> {
    for bg_turn in bg {
        if let Some(existing) = active
            .iter_mut()
            .find(|t| t.session_id == bg_turn.session_id)
        {
            if matches!(existing.label.as_str(), "Thinking…" | "Working…") {
                existing.label = bg_turn.label;
            }
        } else {
            active.push(bg_turn);
        }
    }
    active
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn stays_alive_past_idle_timeout_while_liveness_holds_then_returns_reply() {
        let (rpc_tx, rpc_rx) = oneshot::channel();
        let (_gen_tx, mut gen_rx) = watch::channel(1u64);
        let alive = Arc::new(AtomicBool::new(true));
        let alive_check = Arc::clone(&alive);

        let sender = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = rpc_tx
                .send(json!({"jsonrpc": "2.0", "id": "p1", "result": {"stopReason": "end_turn"}}));
        });

        let outcome = await_prompt_reply_with_liveness(
            rpc_rx,
            &mut gen_rx,
            1,
            None,
            Duration::from_millis(25),
            Duration::from_secs(2),
            Duration::from_millis(15),
            move || alive_check.load(Ordering::Relaxed),
        )
        .await;

        sender.await.unwrap();
        assert!(matches!(outcome, WaitReplyOutcome::Reply(_)));
    }

    #[tokio::test]
    async fn times_out_when_idle_and_not_alive() {
        let (_rpc_tx, rpc_rx) = oneshot::channel();
        let (_gen_tx, mut gen_rx) = watch::channel(1u64);

        let outcome = await_prompt_reply_with_liveness(
            rpc_rx,
            &mut gen_rx,
            1,
            None,
            Duration::from_millis(25),
            Duration::from_secs(2),
            Duration::from_millis(10),
            || false,
        )
        .await;

        assert!(matches!(outcome, WaitReplyOutcome::TimedOut));
    }

    #[tokio::test]
    async fn enforces_max_duration_even_when_liveness_remains_true() {
        let (_rpc_tx, rpc_rx) = oneshot::channel();
        let (_gen_tx, mut gen_rx) = watch::channel(1u64);

        let outcome = await_prompt_reply_with_liveness(
            rpc_rx,
            &mut gen_rx,
            1,
            None,
            Duration::from_millis(15),
            Duration::from_millis(60),
            Duration::from_millis(10),
            || true,
        )
        .await;

        assert!(matches!(outcome, WaitReplyOutcome::TimedOut));
    }

    #[tokio::test]
    async fn detects_preemption_and_child_restart() {
        let (_rpc_tx, rpc_rx) = oneshot::channel();
        let (_gen_tx, mut gen_rx) = watch::channel(1u64);
        let (preempt_tx, mut preempt_rx) = watch::channel(crate::agent_rpc_waiter::PreemptState {
            generation: 5,
            last_cancel_gen: 5,
        });
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = preempt_tx.send(crate::agent_rpc_waiter::PreemptState {
                generation: 6,
                last_cancel_gen: 6,
            });
        });
        let outcome = await_prompt_reply_with_liveness(
            rpc_rx,
            &mut gen_rx,
            1,
            Some((&mut preempt_rx, 5)),
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_millis(10),
            || true,
        )
        .await;
        assert!(matches!(outcome, WaitReplyOutcome::Preempted));
    }

    #[test]
    fn merge_active_and_bg_turns_upgrades_generic_label_and_appends_detached_bg() {
        let active = vec![
            ActiveTurnInfo {
                session_id: "s1".to_owned(),
                label: "Thinking…".to_owned(),
                started_at: 100,
            },
            ActiveTurnInfo {
                session_id: "s2".to_owned(),
                label: "Waiting for input…".to_owned(),
                started_at: 105,
            },
        ];
        let bg = vec![
            ActiveTurnInfo {
                session_id: "s1".to_owned(),
                label: "Running workflow…".to_owned(),
                started_at: 102,
            },
            ActiveTurnInfo {
                session_id: "s2".to_owned(),
                label: "Running subagent…".to_owned(),
                started_at: 106,
            },
            ActiveTurnInfo {
                session_id: "s3".to_owned(),
                label: "Running workflow…".to_owned(),
                started_at: 110,
            },
        ];
        let merged = merge_active_and_bg_turns(active, bg);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].label, "Running workflow…");
        assert_eq!(merged[1].label, "Waiting for input…");
        assert_eq!(merged[2].session_id, "s3");
        assert_eq!(merged[2].label, "Running workflow…");
    }
}
