//! `UniFFI` data models for the cross-agent Needs Attention Inbox (`/api/attention*`).

/// Outcome of an attention inbox action POST request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreAttentionActionOutcome {
    Resolved,
    AlreadyResolved,
    Failed,
}

/// Per-category item counts in the Needs Attention Inbox.
#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct CoreAttentionCounts {
    pub total: i32,
    pub permissions: i32,
    pub elicitations: i32,
    pub interrupted_runs: i32,
    pub parked_waits: i32,
    pub waiting_human: i32,
    pub unread_turns: i32,
}

/// Selectable permission option inside an attention permission card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// Pending permission metadata inside an attention item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionPermission {
    pub request_id_json: String,
    pub title: String,
    pub options: Vec<CoreAttentionPermissionOption>,
    pub has_questions: bool,
}

/// Pending elicitation metadata inside an attention item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionElicitation {
    pub request_id_json: String,
    pub elicitation_id: Option<String>,
    pub mode: String,
    pub message: String,
    pub url: Option<String>,
    pub fields_count: i32,
    pub required_fields_count: i32,
}

/// Interrupted durable run metadata inside an attention item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionInterruptedRun {
    pub run_id: String,
    pub last_tool_title: Option<String>,
    pub last_plan_step: Option<String>,
    pub diff_summary: Option<String>,
    pub has_checkpoint: bool,
    pub checkpoint_ref: Option<String>,
    pub interrupt_reason: Option<String>,
    pub recovery_policy: String,
    pub worktree_path: Option<String>,
    pub attempt_count: i32,
}

/// Parked durable wait metadata inside an attention item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionParkedWait {
    pub wait_id: String,
    pub run_id: String,
    pub wait_kind: String,
    pub title: String,
    pub prompt: String,
    pub input_kind: Option<String>,
    pub options: Vec<String>,
    pub topic: Option<String>,
    pub wake_at_ms: Option<i64>,
    pub hibernated: bool,
}

/// Single Needs Attention Inbox item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionItem {
    pub id: String,
    pub kind: String,
    pub priority: i32,
    pub agent_id: String,
    pub agent_label: String,
    pub session_id: String,
    pub session_title: String,
    pub cwd: Option<String>,
    pub schedule_name: Option<String>,
    pub summary: String,
    pub status: Option<String>,
    pub created_at_ms: i64,
    pub permission: Option<CoreAttentionPermission>,
    pub elicitation: Option<CoreAttentionElicitation>,
    pub interrupted_run: Option<CoreAttentionInterruptedRun>,
    pub parked_wait: Option<CoreAttentionParkedWait>,
}

/// Response snapshot from `GET /api/attention`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreAttentionInbox {
    pub counts: CoreAttentionCounts,
    pub items: Vec<CoreAttentionItem>,
}

/// Request payload for resolving a parked wait (`respond` / `wake` / `cancel`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreParkedWaitActionRequest {
    pub action: String,
    pub approved: Option<bool>,
    pub text: Option<String>,
    pub selected_option: Option<String>,
}
