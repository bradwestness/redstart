//! `UniFFI` records for prompt queue (`/api/queue`), turn telemetry
//! (`/api/sessions/{id}/telemetry`), and Git worktree (`/api/worktrees`, `/workspace/worktrees`)
//! REST endpoints.

use crate::types::{PromptAudioAttachment, PromptImageAttachment, PromptResourceAttachment};

/// One queued follow-up prompt returned by `GET /api/queue`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreQueuedFollowUp {
    pub id: String,
    pub text: String,
    pub display_label: String,
    pub attachment_count: i32,
}

/// Payload for enqueueing a follow-up prompt via `POST /api/queue`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreEnqueuePromptRequest {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub cwd: String,
    pub text: String,
    pub images: Vec<PromptImageAttachment>,
    pub resources: Vec<PromptResourceAttachment>,
    pub audio_clip: Option<PromptAudioAttachment>,
}

/// Image block extracted from a taken queued prompt.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTakenQueuedImage {
    pub mime_type: String,
    pub data_base64: String,
    pub label: String,
}

/// Parsed payload returned when taking a queued prompt back into the composer (`DELETE /api/queue/{id}`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTakenQueuedPrompt {
    pub text: String,
    pub images: Vec<CoreTakenQueuedImage>,
    pub resources: Vec<PromptResourceAttachment>,
}

/// Outcome of `DELETE /api/queue/{id}` when taking a queued prompt back to edit.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CoreTakeQueuedPromptOutcome {
    Taken { prompt: CoreTakenQueuedPrompt },
    NotFound,
    Failed,
}

/// Persisted per-turn telemetry record from `GET /api/sessions/{id}/telemetry`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreTurnTelemetry {
    pub id: i64,
    pub session_id: String,
    pub turn_index: i32,
    pub agent_id: Option<String>,
    pub model_id: Option<String>,
    pub stop_reason: Option<String>,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub thinking_ms: i64,
    pub streaming_ms: i64,
    pub tool_ms: i64,
    pub tool_count: i32,
    pub input_tokens: Option<i64>,
    pub output_tokens: i64,
    pub thought_tokens: i64,
    pub cached_read_tokens: Option<i64>,
    pub cached_write_tokens: Option<i64>,
    pub cost_amount: Option<f64>,
    pub cost_currency: Option<String>,
    pub is_estimated: bool,
    pub active_tps_x10: Option<i64>,
    pub e2e_tps_x10: Option<i64>,
    pub sparkline_tps_x10: Vec<i64>,
}

/// One Git worktree entry from `/api/worktrees` or `/workspace/worktrees`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreWorktreeInfo {
    pub path: String,
    pub main_repo_path: String,
    pub branch: Option<String>,
    pub head_sha: String,
    pub is_main: bool,
    pub is_managed: bool,
    pub is_dirty: bool,
    pub is_merged: bool,
    pub base_ref: Option<String>,
    pub ahead: i32,
    pub behind: i32,
    pub locked: bool,
    pub prunable: bool,
}

/// Result of `GET /workspace/worktrees`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreWorktreeListResult {
    pub is_repo: bool,
    pub main_repo_path: Option<String>,
    pub default_base_ref: Option<String>,
    pub worktrees: Vec<CoreWorktreeInfo>,
}

/// Result of `POST /workspace/worktrees/cleanup`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreWorktreeCleanupResult {
    pub removed_path: String,
    pub main_repo_path: String,
    pub deleted_branch: Option<String>,
    pub pruned: bool,
    pub branch_delete_warning: Option<String>,
}
