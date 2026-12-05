use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::Instant;

use crate::agent_load_tracker::{SessionLoadTracker, try_short_circuit_active_session_load};
use crate::agent_rpc_waiter::{
    compute_update_activity_label, extract_param_session_id, extract_turn_finish_info,
};
use crate::indexer::IndexEvent;

const MAX_TRACKED_SESSIONS: usize = 512;
const MAX_IDS_PER_SESSION: usize = 64;

pub(crate) type IndexerSlot = Arc<Mutex<Option<mpsc::UnboundedSender<IndexEvent>>>>;

/// Snapshot of an in-flight ACP prompt turn tracked on the server so reconnecting Web/Mobile
/// clients immediately recover live working/thinking status after refresh or backgrounding.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActiveTurnInfo {
    pub session_id: String,
    pub label: String,
    pub started_at: u64,
}

#[derive(Debug, Clone)]
struct ActiveTurnEntry {
    prompt_ids: Vec<Value>,
    steer_pending: u32,
    suppressed_finish: Option<(String, bool)>,
    label: String,
    started_at: u64,
}

impl ActiveTurnEntry {
    fn new(label: &str, steer_pending: u32) -> Self {
        Self {
            prompt_ids: Vec::new(),
            steer_pending,
            suppressed_finish: None,
            label: label.to_owned(),
            started_at: ActiveTurnTracker::now_secs(),
        }
    }
}

#[derive(Default)]
struct ActiveTurnState {
    entries: HashMap<String, ActiveTurnEntry>,
    reset_gen: u64,
}

/// Tracks active turns, `session/load` replays, and in-progress steer/retry lifecycles for an ACP
/// agent.
#[derive(Clone, Default)]
pub(crate) struct ActiveTurnTracker {
    inner: Arc<Mutex<ActiveTurnState>>,
    loads: SessionLoadTracker,
    idle_notify: Arc<Notify>,
    indexer_tx: IndexerSlot,
}

/// RAII guard keeping `has_active_turn(session_id) == true` across the full cancel -> settle ->
/// dispatch -> retry lifecycle, deferring `turn_finished` until the last guard drops idle.
pub struct SteerTransitionGuard {
    tracker: ActiveTurnTracker,
    session_id: String,
    reset_gen: u64,
    active: bool,
}

impl SteerTransitionGuard {
    pub(crate) fn clear_suppressed_finish(&self) {
        if self.active {
            self.tracker
                .set_suppressed_finish(&self.session_id, self.reset_gen, None);
        }
    }

    pub(crate) fn set_suppressed_finish(&self, reason: &str, is_error: bool) {
        if self.active {
            self.tracker.set_suppressed_finish(
                &self.session_id,
                self.reset_gen,
                Some((reason.to_owned(), is_error)),
            );
        }
    }
}

impl Drop for SteerTransitionGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.tracker
                .end_steer_transition(&self.session_id, self.reset_gen);
        }
    }
}

fn push_bounded_id(ids: &mut Vec<Value>, id: Value) {
    if !ids.contains(&id) {
        if ids.len() >= MAX_IDS_PER_SESSION {
            ids.remove(0);
        }
        ids.push(id);
    }
}

fn prune_active_entries(entries: &mut HashMap<String, ActiveTurnEntry>, keep_sid: &str) {
    if entries.len() < MAX_TRACKED_SESSIONS || entries.contains_key(keep_sid) {
        return;
    }
    if let Some(oldest_sid) = entries
        .iter()
        .filter(|(sid, e)| sid.as_str() != keep_sid && e.steer_pending == 0)
        .min_by_key(|(_, e)| e.started_at)
        .map(|(sid, _)| sid.clone())
    {
        entries.remove(&oldest_sid);
    }
}

impl ActiveTurnTracker {
    pub(crate) fn with_indexer(indexer_tx: IndexerSlot) -> Self {
        Self {
            indexer_tx,
            ..Self::default()
        }
    }

    fn emit_turn_finished(&self, session_id: String, stop_reason: String, is_error: bool) {
        let tx_opt = self
            .indexer_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(tx) = tx_opt {
            let _ = tx.send(IndexEvent::TurnFinished {
                session_id,
                stop_reason,
                is_error,
            });
        }
    }

    fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, ActiveTurnState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn make_guard(&self, session_id: &str, reset_gen: u64) -> SteerTransitionGuard {
        SteerTransitionGuard {
            tracker: self.clone(),
            session_id: session_id.to_owned(),
            reset_gen,
            active: true,
        }
    }

    pub(crate) fn begin_transition(
        &self,
        session_id: &str,
        is_steer: bool,
    ) -> SteerTransitionGuard {
        let label = if is_steer {
            "Steering…"
        } else {
            "Thinking…"
        };
        let mut state = self.lock_inner();
        prune_active_entries(&mut state.entries, session_id);
        let entry = state
            .entries
            .entry(session_id.to_owned())
            .or_insert_with(|| ActiveTurnEntry::new(label, 0));
        entry.steer_pending = entry.steer_pending.saturating_add(1);
        label.clone_into(&mut entry.label);
        self.make_guard(session_id, state.reset_gen)
    }

    /// Atomically reserves `session_id` if and only if no turn or reservation is active on it.
    pub(crate) fn try_begin_dispatch_reservation(
        &self,
        session_id: &str,
    ) -> Option<SteerTransitionGuard> {
        let mut state = self.lock_inner();
        if state.entries.contains_key(session_id) {
            return None;
        }
        prune_active_entries(&mut state.entries, session_id);
        state
            .entries
            .insert(session_id.to_owned(), ActiveTurnEntry::new("Thinking…", 1));
        Some(self.make_guard(session_id, state.reset_gen))
    }

    fn set_suppressed_finish(
        &self,
        session_id: &str,
        guard_gen: u64,
        finish: Option<(String, bool)>,
    ) {
        let mut state = self.lock_inner();
        if state.reset_gen == guard_gen
            && let Some(entry) = state.entries.get_mut(session_id)
        {
            entry.suppressed_finish = finish;
        }
    }

    fn end_steer_transition(&self, session_id: &str, guard_gen: u64) {
        let suppressed = {
            let mut state = self.lock_inner();
            if state.reset_gen != guard_gen {
                return;
            }
            let remove = state.entries.get_mut(session_id).is_some_and(|e| {
                e.steer_pending = e.steer_pending.saturating_sub(1);
                e.prompt_ids.is_empty() && e.steer_pending == 0
            });
            if remove {
                state
                    .entries
                    .remove(session_id)
                    .and_then(|e| e.suppressed_finish)
            } else {
                None
            }
        };
        self.idle_notify.notify_waiters();
        if let Some((reason, is_error)) = suppressed {
            self.emit_turn_finished(session_id.to_owned(), reason, is_error);
        }
    }

    pub(crate) fn unregister_pending_prompt(&self, session_id: &str, id: &Value) {
        let mut became_idle = false;
        {
            let mut state = self.lock_inner();
            if let Some(entry) = state.entries.get_mut(session_id) {
                entry.prompt_ids.retain(|p| p != id);
                if entry.prompt_ids.is_empty() {
                    became_idle = true;
                    if entry.steer_pending == 0 {
                        state.entries.remove(session_id);
                    }
                }
            }
        }
        if became_idle {
            self.idle_notify.notify_waiters();
        }
    }

    pub(crate) fn unregister_loading_session(&self, session_id: &str, id: &Value) {
        self.loads.unregister(session_id, id);
    }

    pub(crate) fn has_in_flight_prompts(&self, session_id: &str) -> bool {
        self.lock_inner()
            .entries
            .get(session_id)
            .is_some_and(|e| !e.prompt_ids.is_empty())
    }

    pub(crate) async fn wait_for_prompts_idle(
        &self,
        session_id: &str,
        gen_rx: &mut watch::Receiver<u64>,
        start_gen: u64,
        preempt_rx: &mut watch::Receiver<u64>,
        my_preempt_gen: u64,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if *gen_rx.borrow() != start_gen || *preempt_rx.borrow() != my_preempt_gen {
                return false;
            }
            if !self.has_in_flight_prompts(session_id) {
                return true;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            let notified = self.idle_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.has_in_flight_prompts(session_id) {
                return true;
            }
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep(rem) => return !self.has_in_flight_prompts(session_id),
                _ = gen_rx.changed() => {
                    if *gen_rx.borrow() != start_gen {
                        return false;
                    }
                }
                _ = preempt_rx.changed() => {
                    if *preempt_rx.borrow() != my_preempt_gen {
                        return false;
                    }
                }
            }
        }
    }

    pub(crate) fn observe_stdin_line(&self, line: &str) {
        if !line.contains("\"session/") && !line.contains("\"_session/steering\"") {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let (Some(method), Some(session_id)) = (
            value.get("method").and_then(Value::as_str),
            extract_param_session_id(&value),
        ) else {
            return;
        };
        if method == "session/load" {
            if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() {
                self.loads.record_load(session_id, id);
            }
            return;
        }
        let mut state = self.lock_inner();
        match method {
            "session/prompt" | "session/compact" => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() {
                    let label = if method == "session/compact" {
                        "Compacting context…"
                    } else {
                        "Thinking…"
                    };
                    prune_active_entries(&mut state.entries, session_id);
                    let entry = state
                        .entries
                        .entry(session_id.to_owned())
                        .or_insert_with(|| ActiveTurnEntry::new(label, 0));
                    push_bounded_id(&mut entry.prompt_ids, id);
                    entry.suppressed_finish = None;
                    label.clone_into(&mut entry.label);
                }
            }
            "_session/steering" => {
                if let Some(entry) = state.entries.get_mut(session_id) {
                    "Steering…".clone_into(&mut entry.label);
                }
            }
            "session/cancel" => {
                if let Some(entry) = state.entries.get_mut(session_id)
                    && entry.label != "Steering…"
                {
                    "Stopping…".clone_into(&mut entry.label);
                }
            }
            _ => {}
        }
    }

    fn observe_stdout_notification(&self, method: &str, value: &Value) {
        let Some(sid) = extract_param_session_id(value) else {
            return;
        };
        let mut state = self.lock_inner();
        let Some(entry) = state.entries.get_mut(sid) else {
            return;
        };
        match method {
            "session/update" => {
                if let Some(update) = value.get("params").and_then(|p| p.get("update"))
                    && let Some(next_label) = compute_update_activity_label(update, &entry.label)
                {
                    entry.label = next_label;
                }
            }
            "session/request_permission" | "elicitation/create" | "session/create_elicitation" => {
                "Waiting for input…".clone_into(&mut entry.label);
            }
            _ => {}
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) -> (Option<String>, Option<String>) {
        let has_active = !self.lock_inner().entries.is_empty();
        let has_loading = self.loads.has_any();
        if !has_active && !has_loading {
            return (None, None);
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return (None, None);
        };
        let loading_sid = (has_loading
            && value.get("method").and_then(Value::as_str) == Some("session/update"))
        .then(|| {
            extract_param_session_id(&value)
                .filter(|sid| self.loads.is_loading(sid))
                .map(str::to_owned)
        })
        .flatten();
        if has_loading
            && value.get("method").is_none()
            && let Some(resp_id) = value.get("id")
        {
            self.loads.complete_by_response_id(resp_id);
        }
        if !has_active {
            return (None, loading_sid);
        }
        if let Some(method) = value.get("method").and_then(Value::as_str) {
            self.observe_stdout_notification(method, &value);
            return (None, loading_sid);
        }
        let Some(resp_id) = value.get("id") else {
            return (None, loading_sid);
        };
        if value.get("result").is_none() && value.get("error").is_none_or(Value::is_null) {
            return (None, loading_sid);
        }
        let (finished_sid, notify_idle) = self.complete_prompt_response(resp_id, &value);
        if notify_idle {
            self.idle_notify.notify_waiters();
        }
        (finished_sid, loading_sid)
    }

    fn complete_prompt_response(&self, resp_id: &Value, value: &Value) -> (Option<String>, bool) {
        let finish_info = extract_turn_finish_info(value);
        let mut finished_sid = None;
        let mut notify_idle = false;
        let mut state = self.lock_inner();
        state.entries.retain(|sid, entry| {
            if let Some(pos) = entry.prompt_ids.iter().position(|p| p == resp_id) {
                entry.prompt_ids.remove(pos);
                if entry.prompt_ids.is_empty() {
                    notify_idle = true;
                    if entry.steer_pending == 0 {
                        finished_sid = Some(sid.clone());
                        return false;
                    }
                    if let Some(info) = finish_info.clone() {
                        entry.suppressed_finish = Some(info);
                    }
                }
            }
            true
        });
        (finished_sid, notify_idle)
    }

    pub(crate) fn snapshot(&self) -> Vec<ActiveTurnInfo> {
        self.lock_inner()
            .entries
            .iter()
            .map(|(session_id, entry)| ActiveTurnInfo {
                session_id: session_id.clone(),
                label: entry.label.clone(),
                started_at: entry.started_at,
            })
            .collect()
    }

    pub(crate) fn is_loading_session(&self, session_id: &str) -> bool {
        self.loads.is_loading(session_id)
    }

    pub(crate) fn has_active_turn(&self, session_id: &str) -> bool {
        self.lock_inner().entries.contains_key(session_id)
    }

    pub(crate) fn try_handle_active_session_load(&self, line: &str) -> Option<String> {
        try_short_circuit_active_session_load(line, |sid| self.has_active_turn(sid))
    }

    pub(crate) fn reset(&self) -> Vec<String> {
        let interrupted: Vec<String> = {
            let mut state = self.lock_inner();
            state.reset_gen = state.reset_gen.wrapping_add(1);
            state.entries.drain().map(|(sid, _)| sid).collect()
        };
        self.loads.clear();
        self.idle_notify.notify_waiters();
        interrupted
    }
}
