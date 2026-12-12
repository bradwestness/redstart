use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionMeta {
    pub session_id: String,
    pub pinned: bool,
    pub archived: bool,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHit {
    pub session_id: String,
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// Structured timeline item persisted in `SQLite` so Web and mobile clients can hydrate and
/// reconcile full conversation transcripts even when ACP `session/load` replay is partial or absent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedSessionEvent {
    pub item_key: String,
    pub kind: String,
    pub tool_call_id: Option<String>,
    pub title: Option<String>,
    pub tool_kind: Option<String>,
    pub status: Option<String>,
    pub thought: String,
    pub body: String,
    pub raw_json: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientState {
    pub active_agent_id: Option<String>,
    pub active_session_id: Option<String>,
    pub active_cwd: Option<String>,
    pub last_sessions_by_agent: HashMap<String, String>,
    pub busy_send_mode: String,
}

impl Default for ClientState {
    fn default() -> Self {
        Self {
            active_agent_id: None,
            active_session_id: None,
            active_cwd: None,
            last_sessions_by_agent: HashMap::new(),
            busy_send_mode: "queue".to_owned(),
        }
    }
}

/// Normalizes a client-supplied `busy_send_mode` value to `"queue"` or `"interrupt"`.
#[must_use]
pub fn normalize_busy_send_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "queue" => Some("queue"),
        "interrupt" => Some("interrupt"),
        _ => None,
    }
}

/// Persistent cron-scheduled prompt stored in `redstart-server`'s `SQLite` database.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduledTask {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub cron_expr: String,
    pub agent_id: Option<String>,
    pub cwd: String,
    pub reuse_session: bool,
    pub enabled: bool,
    pub last_run_at: Option<i64>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub last_session_id: Option<String>,
    pub last_preview: Option<String>,
    pub next_run_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A shared cross-agent memory entry persisted in `SQLite` so all ACP agents on the host
/// can share homelab notes, repository conventions, and deployment tips.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentMemory {
    pub scope: String,
    pub key: String,
    pub content: String,
    pub tags: Vec<String>,
    pub updated_at: i64,
}

/// Input parameters for creating or updating a [`ScheduledTask`].
#[derive(Debug, Clone)]
pub struct UpsertScheduledTask {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub cron_expr: String,
    pub agent_id: Option<String>,
    pub cwd: String,
    pub reuse_session: bool,
    pub enabled: bool,
    pub next_run_at: Option<i64>,
}

/// A follow-up prompt queued in `SQLite` on the host so it drains automatically when the active
/// turn finishes—even if all browser/mobile clients switch sessions, background, or disconnect.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueuedPromptRecord {
    pub id: String,
    pub session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub text: String,
    pub blocks_json: String,
    pub display_label: String,
    pub attachment_count: i64,
    pub created_at: i64,
    #[serde(default, skip_serializing)]
    pub requeue_count: i64,
    #[serde(default, skip_serializing)]
    pub dispatched_once: bool,
}

/// Lightweight metadata-only view of a queued prompt (omits `blocks_json` and caps `text` length)
/// used for queue listings and live WebSocket push snapshots without RAM/frame amplification.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueuedPromptSummary {
    pub id: String,
    pub session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub text: String,
    pub display_label: String,
    pub attachment_count: i64,
    pub created_at: i64,
}
