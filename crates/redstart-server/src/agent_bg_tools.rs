//! Bounded per-session registry of open background-capable ACP tool calls (`run_workflow`,
//! `invoke_subagent`, `send_message`, `schedule`, and backgrounded `run_command`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant as StdInstant};

use serde_json::Value;

use crate::agent_prompt_wait::{ActiveTurnInfo, now_unix_secs};

pub(crate) const MAX_BG_TOOL_SESSIONS: usize = 128;
const MAX_BG_TOOLS_PER_SESSION: usize = 32;
pub(crate) const BG_TOOL_TTL: Duration = Duration::from_hours(2);
const BG_CMD_SCAN_MAX_BYTES: usize = 512;

/// Normalized lifecycle status of an observed ACP `tool_call` / `tool_call_update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BgToolStatus {
    Active,
    Completed,
    FailedOrCancelled,
}

#[derive(Debug, Clone)]
struct BgToolEntry {
    label: String,
    last_seen: StdInstant,
    started_at: u64,
    retained_until_turn_end: bool,
}

/// Tracks open background-capable tool calls (`run_workflow`, `invoke_subagent`, `send_message`,
/// `schedule`, and backgrounded `run_command`) per session so long-running workflows remain
/// visible across clients and keep prompt liveness alive past the idle silence window.
///
/// Async fire-and-forget spawns that immediately return `status: "completed"` while a
/// `session/prompt` is still unreplied are marked `retained_until_turn_end` and cleared only when
/// the prompt completes, `session/cancel` or `session/close` is issued, or the child resets.
#[derive(Default)]
pub(crate) struct BgToolRegistry {
    sessions: HashMap<String, HashMap<String, BgToolEntry>>,
    open_command_ids: HashMap<String, VecDeque<String>>,
}

impl BgToolRegistry {
    /// Observes a parsed ACP `tool_call` / `tool_call_update` payload; returns `true` when the
    /// visible background-turn set or label changed.
    pub(crate) fn observe_update(
        &mut self,
        sid: &str,
        tool_id: &str,
        upd: &Value,
        retain_on_complete: bool,
        now: StdInstant,
    ) -> bool {
        let name = upd.get("name").and_then(Value::as_str).unwrap_or("");
        let title = upd.get("title").and_then(Value::as_str).unwrap_or("");
        let mut status = parse_bg_tool_status(upd);
        let is_named_cmd = matches_tool(name, title, "run_command");
        let is_cmd = if status == BgToolStatus::Active {
            if is_named_cmd {
                self.record_open_command(sid, tool_id);
                true
            } else {
                false
            }
        } else {
            let was_open = self.take_open_command(sid, tool_id);
            is_named_cmd || was_open
        };
        if status == BgToolStatus::Completed && is_cmd && command_update_exited(upd) {
            status = BgToolStatus::FailedOrCancelled;
        }
        let label = bg_tool_label(name, title).or_else(|| {
            (is_cmd && is_backgrounded_command_update(upd)).then_some("Running command…")
        });
        self.observe(sid, tool_id, label, status, retain_on_complete, now)
    }

    /// Updates background tool state; returns `true` when the visible background-turn set or
    /// label changed (requiring an [`crate::agent_session_world::AgentSessionSnapshot`] refresh).
    pub(crate) fn observe(
        &mut self,
        sid: &str,
        tool_id: &str,
        label: Option<&'static str>,
        status: BgToolStatus,
        retain_on_complete: bool,
        now: StdInstant,
    ) -> bool {
        let mut changed = self.prune_expired(now);
        let should_remove = match status {
            BgToolStatus::FailedOrCancelled => true,
            BgToolStatus::Completed => !retain_on_complete,
            BgToolStatus::Active => false,
        };
        if should_remove {
            if let Some(tools) = self.sessions.get_mut(sid)
                && tools.remove(tool_id).is_some()
            {
                changed = true;
                if tools.is_empty() {
                    self.sessions.remove(sid);
                }
            }
            return changed;
        }
        let retain_flag = status == BgToolStatus::Completed;
        if let Some(entry) = self.sessions.get_mut(sid).and_then(|t| t.get_mut(tool_id)) {
            entry.last_seen = now;
            entry.retained_until_turn_end = retain_flag;
            if let Some(lbl) = label
                && entry.label != lbl
            {
                lbl.clone_into(&mut entry.label);
                changed = true;
            }
        } else if let Some(lbl) = label {
            self.insert(sid, tool_id, lbl, retain_flag, now);
            changed = true;
        }
        changed
    }

    pub(crate) fn remove_session(&mut self, sid: &str) -> bool {
        self.open_command_ids.remove(sid);
        self.sessions.remove(sid).is_some()
    }

    /// Clears entries retained solely for a fire-and-forget spawn completed within the turn,
    /// preserving still-`in_progress` detached background workflows.
    pub(crate) fn clear_completed_spawns(&mut self, sid: &str) -> bool {
        let Some(tools) = self.sessions.get_mut(sid) else {
            return false;
        };
        let before = tools.len();
        tools.retain(|_, e| !e.retained_until_turn_end);
        let removed = tools.len() != before;
        if tools.is_empty() {
            self.sessions.remove(sid);
        }
        removed
    }

    /// Clears all background tools on cancelled/errored prompt completion, or only
    /// `retained_until_turn_end` fire-and-forget spawns on normal completion.
    pub(crate) fn finish_prompt(&mut self, sid: &str, clear_all: bool) -> bool {
        if clear_all {
            self.remove_session(sid)
        } else {
            self.clear_completed_spawns(sid)
        }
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
        let _ = self.prune_expired(now);
        self.open_turns_unexpired_at(now)
    }

    #[must_use]
    pub(crate) fn open_turns_unexpired_at(&self, now: StdInstant) -> Vec<ActiveTurnInfo> {
        self.sessions
            .iter()
            .filter_map(|(sid, tools)| {
                let mut latest: Option<&BgToolEntry> = None;
                let mut started_at: Option<u64> = None;
                for entry in tools.values() {
                    if now.saturating_duration_since(entry.last_seen) >= BG_TOOL_TTL {
                        continue;
                    }
                    if latest.is_none_or(|cur| entry.last_seen > cur.last_seen) {
                        latest = Some(entry);
                    }
                    started_at =
                        Some(started_at.map_or(entry.started_at, |s| s.min(entry.started_at)));
                }
                let latest = latest?;
                Some(ActiveTurnInfo {
                    session_id: sid.clone(),
                    label: latest.label.clone(),
                    started_at: started_at.unwrap_or(latest.started_at),
                })
            })
            .collect()
    }

    fn insert(
        &mut self,
        sid: &str,
        tool_id: &str,
        label: &str,
        retained_until_turn_end: bool,
        now: StdInstant,
    ) {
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
                retained_until_turn_end,
            },
        );
    }

    fn record_open_command(&mut self, sid: &str, tool_id: &str) {
        if !self.open_command_ids.contains_key(sid)
            && self.open_command_ids.len() >= MAX_BG_TOOL_SESSIONS
            && let Some(evict_sid) = self.open_command_ids.keys().next().cloned()
        {
            self.open_command_ids.remove(&evict_sid);
        }
        let ids = self.open_command_ids.entry(sid.to_owned()).or_default();
        if !ids.iter().any(|id| id == tool_id) {
            if ids.len() >= MAX_BG_TOOLS_PER_SESSION {
                ids.pop_front();
            }
            ids.push_back(tool_id.to_owned());
        }
    }

    fn take_open_command(&mut self, sid: &str, tool_id: &str) -> bool {
        let Some(ids) = self.open_command_ids.get_mut(sid) else {
            return false;
        };
        let removed = ids
            .iter()
            .position(|id| id == tool_id)
            .is_some_and(|pos| ids.remove(pos).is_some());
        if ids.is_empty() {
            self.open_command_ids.remove(sid);
        }
        removed
    }

    fn prune_expired(&mut self, now: StdInstant) -> bool {
        let mut removed = false;
        self.sessions.retain(|_, tools| {
            let before = tools.len();
            tools.retain(|_, e| now.saturating_duration_since(e.last_seen) < BG_TOOL_TTL);
            if tools.len() != before {
                removed = true;
            }
            !tools.is_empty()
        });
        removed
    }
}

fn parse_bg_tool_status(upd: &Value) -> BgToolStatus {
    let status = upd
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if status.eq_ignore_ascii_case("completed") {
        BgToolStatus::Completed
    } else if status.eq_ignore_ascii_case("failed")
        || status.eq_ignore_ascii_case("error")
        || status.eq_ignore_ascii_case("cancelled")
        || status.eq_ignore_ascii_case("canceled")
    {
        BgToolStatus::FailedOrCancelled
    } else {
        BgToolStatus::Active
    }
}

fn matches_tool_token(candidate: &str, needle: &str) -> bool {
    if candidate.eq_ignore_ascii_case(needle) {
        return true;
    }
    candidate.len() > needle.len()
        && candidate.is_char_boundary(needle.len())
        && candidate[..needle.len()].eq_ignore_ascii_case(needle)
        && matches!(candidate.as_bytes()[needle.len()], b':' | b' ')
}

fn matches_tool(name: &str, title: &str, needle: &str) -> bool {
    let (n, t) = (name.trim(), title.trim());
    if n.eq_ignore_ascii_case(needle) || matches_tool_token(t, needle) {
        return true;
    }
    t.len() > 4
        && t.is_char_boundary(4)
        && t[..4].eq_ignore_ascii_case("run ")
        && matches_tool_token(t[4..].trim_start(), needle)
}

fn command_update_exited(upd: &Value) -> bool {
    if let Some(obj) = upd.get("rawOutput").and_then(Value::as_object)
        && (obj.get("exitCode").is_some_and(|v| !v.is_null())
            || obj.get("exit_code").is_some_and(|v| !v.is_null()))
    {
        return true;
    }
    upd.get("rawOutput")
        .and_then(Value::as_str)
        .is_some_and(text_starts_with_command_exit)
}

fn text_starts_with_command_exit(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    let end = trimmed.floor_char_boundary(64);
    let low = trimmed[..end].to_ascii_lowercase();
    low.starts_with("command exited")
        || low.starts_with("command failed")
        || low.starts_with("command timed out")
}

fn text_indicates_background_command(raw: &str) -> bool {
    if text_starts_with_command_exit(raw) {
        return false;
    }
    let trimmed = raw.trim_start();
    let end = trimmed.floor_char_boundary(BG_CMD_SCAN_MAX_BYTES);
    let low = trimmed[..end].to_ascii_lowercase();
    low.contains("running in the background")
        || low.contains("started in the background")
        || low.contains("continue running in the background")
        || low.contains("continues running in the background")
        || low.contains("background task")
        || low.contains("backgrounded")
        || low.contains("still running as task")
}

fn obj_has_true_flag(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter()
        .any(|k| obj.get(*k).and_then(Value::as_bool) == Some(true))
}

fn is_backgrounded_command_update(upd: &Value) -> bool {
    if command_update_exited(upd) {
        return false;
    }
    if let Some(inp) = upd.get("rawInput").and_then(Value::as_object)
        && obj_has_true_flag(
            inp,
            &["IsDaemon", "isDaemon", "run_in_background", "background"],
        )
    {
        return true;
    }
    match upd.get("rawOutput") {
        Some(Value::String(s)) if text_indicates_background_command(s) => return true,
        Some(Value::Object(obj))
            if obj_has_true_flag(
                obj,
                &["isBackground", "is_background", "backgrounded", "running"],
            ) || ["taskId", "task_id", "TaskId"].iter().any(|k| {
                obj.get(*k)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            }) || ["status", "message", "summary", "output", "text", "result"]
                .iter()
                .any(|k| {
                    obj.get(*k)
                        .and_then(Value::as_str)
                        .is_some_and(text_indicates_background_command)
                }) =>
        {
            return true;
        }
        _ => {}
    }
    match upd.get("content") {
        Some(Value::String(s)) => text_indicates_background_command(s),
        Some(Value::Object(obj)) => obj
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(text_indicates_background_command),
        Some(Value::Array(items)) => items.iter().take(8).any(|item| {
            item.get("content")
                .and_then(|c| c.get("text"))
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .is_some_and(text_indicates_background_command)
        }),
        _ => false,
    }
}

/// Returns the user-facing activity label if `name`/`title` identifies a background-capable tool.
#[must_use]
pub(crate) fn bg_tool_label(name: &str, title: &str) -> Option<&'static str> {
    if matches_tool(name, title, "run_workflow") {
        Some("Running workflow…")
    } else if matches_tool(name, title, "invoke_subagent")
        || matches_tool(name, title, "send_message")
    {
        Some("Running subagent…")
    } else if matches_tool(name, title, "schedule") {
        Some("Waiting on schedule…")
    } else {
        None
    }
}

#[cfg(test)]
#[path = "agent_bg_tools_tests.rs"]
mod tests;
