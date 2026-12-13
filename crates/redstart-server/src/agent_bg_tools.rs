//! Bounded per-session registry of open background-capable ACP tool calls (`run_workflow`,
//! `invoke_subagent`, `schedule`).

use std::collections::HashMap;
use std::time::{Duration, Instant as StdInstant};

use crate::agent_prompt_wait::{ActiveTurnInfo, now_unix_secs};

pub(crate) const MAX_BG_TOOL_SESSIONS: usize = 128;
const MAX_BG_TOOLS_PER_SESSION: usize = 32;
pub(crate) const BG_TOOL_TTL: Duration = Duration::from_hours(2);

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
    /// Updates background tool state; returns `true` when the visible background-turn set or
    /// label changed (requiring an [`crate::agent_session_world::AgentSessionSnapshot`] refresh).
    pub(crate) fn observe(
        &mut self,
        sid: &str,
        tool_id: &str,
        name: &str,
        title: &str,
        is_terminal: bool,
        now: StdInstant,
    ) -> bool {
        let mut changed = self.prune_expired(now);
        if is_terminal {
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
        if let Some(entry) = self.sessions.get_mut(sid).and_then(|t| t.get_mut(tool_id)) {
            entry.last_seen = now;
            if let Some(lbl) = bg_tool_label(name, title)
                && entry.label != lbl
            {
                lbl.clone_into(&mut entry.label);
                changed = true;
            }
        } else if let Some(label) = bg_tool_label(name, title) {
            self.insert(sid, tool_id, label, now);
            changed = true;
        }
        changed
    }

    pub(crate) fn remove_session(&mut self, sid: &str) -> bool {
        self.sessions.remove(sid).is_some()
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
