use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

pub const MAX_RUN_ID_BYTES: usize = 64;
pub const MAX_RUN_PROMPT_BYTES: usize = 16 * 1024;
pub const MAX_STEP_SUMMARY_BYTES: usize = 512;
pub const MAX_STEP_DETAIL_BYTES: usize = 4 * 1024;
pub const MAX_STEPS_PER_RUN: usize = 256;
pub const MAX_LIST_RUNS: usize = 64;
pub const MAX_AUTO_RECOVERY_ATTEMPTS: i64 = 2;

/// Lifecycle state of a durable agent run persisted in SQLite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Running,
    Parked,
    Interrupted,
    Completed,
    Failed,
    Cancelled,
}

impl RunStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Parked => "parked",
            Self::Interrupted => "interrupted",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" => Ok(Self::Running),
            "parked" => Ok(Self::Parked),
            "interrupted" => Ok(Self::Interrupted),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" | "canceled" => Ok(Self::Cancelled),
            other => bail!("unsupported run status `{other}`"),
        }
    }
}

/// Policy governing how Redstart handles a run stranded across a server reboot or child crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryPolicy {
    /// Safe default: surface an Interrupted Run card in the Needs Attention Inbox for human confirmation.
    #[default]
    Ask,
    /// Opt-in for read-only or worktree-isolated runs: automatically resume once on boot/crash.
    Auto,
    /// Record interruption only; never auto-resume.
    Manual,
}

impl RecoveryPolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ask" => Ok(Self::Ask),
            "auto" => Ok(Self::Auto),
            "manual" => Ok(Self::Manual),
            other => bail!("unsupported recovery_policy `{other}` (expected ask, auto, or manual)"),
        }
    }
}

/// Workspace isolation mode recorded on a durable run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunIsolationMode {
    #[default]
    None,
    Worktree,
}

impl RunIsolationMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Worktree => "worktree",
        }
    }

    #[must_use]
    pub fn parse_lossy(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("worktree") {
            Self::Worktree
        } else {
            Self::None
        }
    }
}

/// Persisted durable agent run record (`agent_runs` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRunRecord {
    pub run_id: String,
    pub session_id: String,
    pub agent_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub prompt_text: String,
    pub status: RunStatus,
    pub recovery_policy: RecoveryPolicy,
    pub isolation_mode: RunIsolationMode,
    pub source: String,
    pub current_step: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_plan_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_turn_checkpoint_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_turn_commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_turn_checkpoint_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_turn_commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_summary: Option<String>,
    pub attempt_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
}

/// Append-only step record (`run_steps` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStepRecord {
    pub id: i64,
    pub run_id: String,
    pub step_index: i64,
    pub kind: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_ref: Option<String>,
    pub created_at: i64,
}

/// Parameters for creating a new durable run row when a turn starts.
#[derive(Debug, Clone)]
pub struct NewAgentRun {
    pub session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub title: Option<String>,
    pub prompt_text: String,
    pub recovery_policy: RecoveryPolicy,
    pub isolation_mode: RunIsolationMode,
    pub source: String,
}

/// Validates a durable `run_id` safe for SQLite keys, URL paths, and Git checkpoint ref names.
pub fn validate_run_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_RUN_ID_BYTES {
        bail!("run_id must be 1..={MAX_RUN_ID_BYTES} bytes");
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("run_id contains invalid characters");
    }
    Ok(trimmed.to_owned())
}

/// Sanitizes a concise single-line summary for durable run steps and inbox cards.
#[must_use]
pub fn sanitize_run_summary(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::db::truncate_utf8_bytes(&collapsed, max_bytes).to_owned()
}
