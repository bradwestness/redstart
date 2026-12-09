use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::truncate_utf8_bytes;

pub const MAX_WAIT_ID_BYTES: usize = 64;
pub const MAX_WAIT_TITLE_BYTES: usize = 160;
pub const MAX_WAIT_PROMPT_BYTES: usize = 4096;
pub const MAX_WAIT_HINT_BYTES: usize = 2048;
pub const MAX_WAIT_TOPIC_BYTES: usize = 128;
pub const MAX_WAIT_PAYLOAD_BYTES: usize = 32 * 1024;
pub const MAX_WAIT_OPTIONS: usize = 12;
pub const MAX_WAIT_OPTION_BYTES: usize = 120;
pub const MAX_PENDING_WAITS_TOTAL: i64 = 128;
pub const MAX_PENDING_WAITS_PER_RUN: i64 = 4;
pub const MAX_LIST_WAITS: usize = 64;
pub const MIN_SLEEP_SECS: u64 = 5;
pub const MAX_SLEEP_SECS: u64 = 30 * 86_400;
pub const DEFAULT_HUMAN_WAIT_TIMEOUT_SECS: u64 = 24 * 3600;

/// Kind of durable awakeable parked on a run (`durable_waits.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitKind {
    Human,
    Timer,
    Event,
}

impl WaitKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Timer => "timer",
            Self::Event => "event",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "human" => Ok(Self::Human),
            "timer" => Ok(Self::Timer),
            "event" => Ok(Self::Event),
            other => bail!("unsupported wait kind `{other}` (expected human, timer, or event)"),
        }
    }
}

/// Lifecycle status of a durable awakeable (`durable_waits.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitStatus {
    Pending,
    Resolved,
    Expired,
    Cancelled,
}

impl WaitStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Resolved => "resolved",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" => Ok(Self::Pending),
            "resolved" => Ok(Self::Resolved),
            "expired" => Ok(Self::Expired),
            "cancelled" | "canceled" => Ok(Self::Cancelled),
            other => bail!("unsupported wait status `{other}`"),
        }
    }
}

/// Input mode for `WaitKind::Human` durable waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HumanWaitInputKind {
    #[default]
    Confirm,
    Text,
    Choice,
}

impl HumanWaitInputKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Text => "text",
            Self::Choice => "choice",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "confirm" => Ok(Self::Confirm),
            "text" => Ok(Self::Text),
            "choice" => Ok(Self::Choice),
            other => bail!("unsupported input_kind `{other}` (expected confirm, text, or choice)"),
        }
    }
}

/// Persisted durable awakeable record (`durable_waits` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableWaitRecord {
    pub wait_id: String,
    pub run_id: String,
    pub session_id: String,
    pub agent_id: String,
    pub kind: WaitKind,
    pub status: WaitStatus,
    pub title: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_at_ms: Option<i64>,
    pub hibernated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_payload_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<i64>,
}

/// Parameters for creating a new durable wait when parking a run.
#[derive(Debug, Clone)]
pub struct NewDurableWait {
    pub kind: WaitKind,
    pub title: String,
    pub prompt: String,
    pub input_kind: Option<HumanWaitInputKind>,
    pub options: Vec<String>,
    pub topic: Option<String>,
    pub resume_hint: Option<String>,
    pub wake_at_ms: Option<i64>,
}

/// Payload delivered when a human responds to a parked `wait_for_human` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DurableHumanResponse {
    #[serde(default)]
    pub approved: Option<bool>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub selected_option: Option<String>,
}

/// Normalized wake resolution payload serialized into `durable_waits.resolved_payload_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitWakePayload {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_payload: Option<Value>,
}

/// Validates a `wait_id` safe for SQLite keys and URL path segments.
pub fn validate_wait_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_WAIT_ID_BYTES {
        bail!("wait_id must be 1..={MAX_WAIT_ID_BYTES} bytes");
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("wait_id contains invalid characters");
    }
    Ok(trimmed.to_owned())
}

/// Validates a normalized event topic (e.g. `ci/pr-42`, `watch/gpu_temp_c`).
pub fn validate_event_topic(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.len() > MAX_WAIT_TOPIC_BYTES {
        bail!("event topic must be 1..={MAX_WAIT_TOPIC_BYTES} bytes");
    }
    if trimmed.ends_with('/') || trimmed.contains("//") || trimmed.contains("..") {
        bail!("event topic contains invalid path segments");
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
    {
        bail!("event topic contains unsupported characters");
    }
    Ok(trimmed.to_owned())
}

/// Sanitizes options for a `choice` human wait.
#[must_use]
pub fn sanitize_wait_options(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw.into_iter().take(MAX_WAIT_OPTIONS) {
        let clean = crate::run_types::sanitize_run_summary(&item, MAX_WAIT_OPTION_BYTES);
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
        }
    }
    out
}

/// Sanitizes an optional UTF-8 text block, stripping control chars except newlines/tabs.
#[must_use]
pub fn sanitize_wait_text(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    truncate_utf8_bytes(cleaned.trim(), max_bytes).to_owned()
}
