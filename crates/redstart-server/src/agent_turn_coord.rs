use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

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
    label: String,
    started_at: u64,
}

/// Tracks active turns, `session/load` replays, and in-progress steer transitions for an ACP agent.
#[derive(Clone, Default)]
pub(crate) struct ActiveTurnTracker {
    inner: Arc<Mutex<HashMap<String, ActiveTurnEntry>>>,
    loading_sessions: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    idle_notify: Arc<Notify>,
}

/// RAII guard keeping `has_active_turn(session_id) == true` across the entire cancel -> settle ->
/// dispatch window of an interrupt/steer operation so neither clients nor `drain_loop` observe a
/// false idle gap between the cancelled turn and the newly steered prompt.
pub struct SteerTransitionGuard {
    tracker: ActiveTurnTracker,
    session_id: String,
}

impl Drop for SteerTransitionGuard {
    fn drop(&mut self) {
        self.tracker.end_steer_transition(&self.session_id);
    }
}

impl ActiveTurnTracker {
    fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, HashMap<String, ActiveTurnEntry>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_loads(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Value>>> {
        self.loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn begin_steer_transition(&self, session_id: &str) -> SteerTransitionGuard {
        let mut guard = self.lock_inner();
        let entry = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| ActiveTurnEntry {
                prompt_ids: Vec::new(),
                steer_pending: 0,
                label: "Steering…".to_owned(),
                started_at: Self::now_secs(),
            });
        entry.steer_pending = entry.steer_pending.saturating_add(1);
        "Steering…".clone_into(&mut entry.label);
        SteerTransitionGuard {
            tracker: self.clone(),
            session_id: session_id.to_owned(),
        }
    }

    fn end_steer_transition(&self, session_id: &str) {
        let mut guard = self.lock_inner();
        let remove = if let Some(entry) = guard.get_mut(session_id) {
            entry.steer_pending = entry.steer_pending.saturating_sub(1);
            entry.prompt_ids.is_empty() && entry.steer_pending == 0
        } else {
            false
        };
        if remove {
            guard.remove(session_id);
        }
        drop(guard);
        self.idle_notify.notify_waiters();
    }

    /// Pre-registers a pending client prompt synchronously before spawning its delivery task,
    /// closing the TOCTOU window where back-to-back prompts or `drain_loop` could see idle state.
    pub(crate) fn register_pending_prompt(&self, session_id: &str, id: Value) {
        let mut guard = self.lock_inner();
        let entry = guard
            .entry(session_id.to_owned())
            .or_insert_with(|| ActiveTurnEntry {
                prompt_ids: Vec::new(),
                steer_pending: 0,
                label: "Thinking…".to_owned(),
                started_at: Self::now_secs(),
            });
        if !entry.prompt_ids.contains(&id) {
            entry.prompt_ids.push(id);
        }
        "Thinking…".clone_into(&mut entry.label);
    }

    pub(crate) fn unregister_pending_prompt(&self, session_id: &str, id: &Value) {
        let mut became_idle = false;
        {
            let mut guard = self.lock_inner();
            if let Some(entry) = guard.get_mut(session_id) {
                entry.prompt_ids.retain(|p| p != id);
                if entry.prompt_ids.is_empty() {
                    became_idle = true;
                    if entry.steer_pending == 0 {
                        guard.remove(session_id);
                    }
                }
            }
        }
        if became_idle {
            self.idle_notify.notify_waiters();
        }
    }

    pub(crate) fn has_in_flight_prompts(&self, session_id: &str) -> bool {
        self.lock_inner()
            .get(session_id)
            .is_some_and(|e| !e.prompt_ids.is_empty())
    }

    /// Waits until `session_id` has no in-flight `prompt_ids` or `timeout` elapses.
    pub(crate) async fn wait_for_prompts_idle(
        &self,
        session_id: &str,
        gen_rx: &mut watch::Receiver<u64>,
        start_gen: u64,
        preempt_rx: &mut watch::Receiver<u64>,
        my_preempt_gen: u64,
        timeout: Duration,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if *gen_rx.borrow() != start_gen || *preempt_rx.borrow() != my_preempt_gen {
                return false;
            }
            if !self.has_in_flight_prompts(session_id) {
                return true;
            }
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                return false;
            }
            let notified = self.idle_notify.notified();
            // Re-check after registering the notification future to prevent lost wakeups.
            if !self.has_in_flight_prompts(session_id) {
                return true;
            }
            tokio::select! {
                () = notified => {}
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
        if !line.contains("\"session/prompt\"")
            && !line.contains("\"session/cancel\"")
            && !line.contains("\"session/load\"")
            && !line.contains("\"session/compact\"")
            && !line.contains("\"_session/steering\"")
        {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(session_id) = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        if method == "session/load" {
            if let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() {
                let mut loads = self.lock_loads();
                let ids = loads.entry(session_id.to_owned()).or_default();
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            return;
        }
        let mut guard = self.lock_inner();
        match method {
            "session/prompt" | "session/compact" => {
                let Some(id) = value.get("id").filter(|v| !v.is_null()).cloned() else {
                    return;
                };
                let label = if method == "session/compact" {
                    "Compacting context…"
                } else {
                    "Thinking…"
                };
                let entry = guard
                    .entry(session_id.to_owned())
                    .or_insert_with(|| ActiveTurnEntry {
                        prompt_ids: Vec::new(),
                        steer_pending: 0,
                        label: label.to_owned(),
                        started_at: Self::now_secs(),
                    });
                if !entry.prompt_ids.contains(&id) {
                    entry.prompt_ids.push(id);
                }
                label.clone_into(&mut entry.label);
            }
            "_session/steering" => {
                if let Some(entry) = guard.get_mut(session_id) {
                    "Steering…".clone_into(&mut entry.label);
                }
            }
            "session/cancel" => {
                if let Some(entry) = guard.get_mut(session_id)
                    && entry.steer_pending == 0
                {
                    "Stopping…".clone_into(&mut entry.label);
                }
            }
            _ => {}
        }
    }

    fn observe_stdout_notification(&self, method: &str, value: &Value) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match method {
            "session/update" => {
                let Some(params) = value.get("params") else {
                    return;
                };
                let Some(sid) = params.get("sessionId").and_then(Value::as_str) else {
                    return;
                };
                let Some(entry) = guard.get_mut(sid) else {
                    return;
                };
                let Some(update) = params.get("update") else {
                    return;
                };
                let kind = update
                    .get("sessionUpdate")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match kind {
                    "agent_thought_chunk" => {
                        if update
                            .get("content")
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                            .is_some_and(|t| !t.is_empty())
                        {
                            "Thinking…".clone_into(&mut entry.label);
                        }
                    }
                    "agent_message_chunk" => {
                        if update
                            .get("content")
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                            .is_some_and(|t| !t.is_empty())
                        {
                            "Responding…".clone_into(&mut entry.label);
                        }
                    }
                    "tool_call" | "tool_call_update" => {
                        let raw_status = update.get("status").and_then(Value::as_str);
                        let raw_title = update
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|t| !t.trim().is_empty());
                        if kind == "tool_call_update" && raw_status.is_none() && raw_title.is_none()
                        {
                            return;
                        }
                        let status = raw_status.unwrap_or("in_progress");
                        if matches!(status, "completed" | "failed" | "error") {
                            "Working…".clone_into(&mut entry.label);
                        } else if let Some(title) = raw_title {
                            let short: String = title.chars().take(32).collect();
                            entry.label = format!("Running {short}…");
                        } else if !entry.label.starts_with("Running ") {
                            "Running tool…".clone_into(&mut entry.label);
                        }
                    }
                    _ => {}
                }
            }
            "session/request_permission" | "elicitation/create" | "session/create_elicitation" => {
                if let Some(sid) = value
                    .get("params")
                    .and_then(|p| p.get("sessionId"))
                    .and_then(Value::as_str)
                    && let Some(entry) = guard.get_mut(sid)
                {
                    "Waiting for input…".clone_into(&mut entry.label);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn observe_stdout_line(&self, line: &str) -> (Option<String>, Option<String>) {
        let has_active = !self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        let has_loading = !self
            .loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        if !has_active && !has_loading {
            return (None, None);
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return (None, None);
        };
        let loading_session_id = if has_loading
            && value.get("method").and_then(Value::as_str) == Some("session/update")
        {
            value
                .get("params")
                .and_then(|p| p.get("sessionId"))
                .and_then(Value::as_str)
                .filter(|sid| self.is_loading_session(sid))
                .map(str::to_owned)
        } else {
            None
        };
        if value.get("method").is_none()
            && let Some(resp_id) = value.get("id")
            && has_loading
        {
            let mut loads = self
                .loading_sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            loads.retain(|_, ids| {
                ids.retain(|id| id != resp_id);
                !ids.is_empty()
            });
        }
        if !has_active {
            return (None, loading_session_id);
        }
        if let Some(method) = value.get("method").and_then(Value::as_str) {
            self.observe_stdout_notification(method, &value);
            return (None, loading_session_id);
        }
        let Some(resp_id) = value.get("id") else {
            return (None, loading_session_id);
        };
        let has_result_or_error =
            value.get("result").is_some() || value.get("error").is_some_and(|e| !e.is_null());
        if !has_result_or_error {
            return (None, loading_session_id);
        }

        let mut finished_sid: Option<String> = None;
        let mut notify_idle = false;
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.retain(|sid, entry| {
                if let Some(pos) = entry.prompt_ids.iter().position(|p| p == resp_id) {
                    entry.prompt_ids.remove(pos);
                    if entry.prompt_ids.is_empty() {
                        notify_idle = true;
                        if entry.steer_pending == 0 {
                            finished_sid = Some(sid.clone());
                            return false;
                        }
                    }
                    return true;
                }
                true
            });
        }
        if notify_idle {
            self.idle_notify.notify_waiters();
        }
        (finished_sid, loading_session_id)
    }

    pub(crate) fn snapshot(&self) -> Vec<ActiveTurnInfo> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(session_id, entry)| ActiveTurnInfo {
                session_id: session_id.clone(),
                label: entry.label.clone(),
                started_at: entry.started_at,
            })
            .collect()
    }

    pub(crate) fn is_loading_session(&self, session_id: &str) -> bool {
        self.loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id)
    }

    pub(crate) fn has_active_turn(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id)
    }

    pub(crate) fn try_handle_active_session_load(&self, line: &str) -> Option<String> {
        if !line.contains("\"session/load\"") {
            return None;
        }
        let value = serde_json::from_str::<Value>(line).ok()?;
        if value.get("method").and_then(Value::as_str) != Some("session/load") {
            return None;
        }
        let session_id = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        if !self.has_active_turn(session_id) {
            return None;
        }
        let id = value.get("id")?.clone();
        serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "_redstartActiveTurn": true }
        }))
        .ok()
    }

    pub(crate) fn reset(&self) -> Vec<String> {
        let interrupted: Vec<String> = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .map(|(sid, _)| sid)
            .collect();
        self.loading_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.idle_notify.notify_waiters();
        interrupted
    }
}
