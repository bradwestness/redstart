//! `UniFFI` data models for cross-host worktree teleport & matrix verification (`/api/fleet/teleport`, `/api/fleet/matrix*`).

/// Suggested verification command preset for a repository.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreMatrixCommandPreset {
    pub label: String,
    pub command: String,
}

/// Candidate host for worktree teleport or matrix leg execution.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreMatrixTargetHost {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    pub online: bool,
    pub os: String,
    pub arch: String,
    pub has_repo: bool,
    pub repo_path: Option<String>,
    pub agents: Vec<String>,
}

/// Response from `GET /api/fleet/matrix/targets`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreMatrixTargetsSnapshot {
    pub self_host_id: String,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub is_dirty: bool,
    pub hosts: Vec<CoreMatrixTargetHost>,
    pub presets: Vec<CoreMatrixCommandPreset>,
}

/// Response from `POST /api/fleet/teleport`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTeleportResult {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub draft_id: Option<String>,
    pub handoff_prompt: Option<String>,
    pub worktree_path: String,
    pub branch: String,
    pub head_sha: String,
    pub wip_applied: bool,
    pub imported_checkpoints: i32,
    pub bundle_bytes: i32,
    pub files_changed_summary: Option<String>,
}

/// Verified artifact pulled back from a cross-OS matrix leg.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePulledMatrixArtifact {
    pub rel_path: String,
    pub local_path: Option<String>,
    pub bytes: i32,
    pub sha256: Option<String>,
    pub verified: bool,
    pub error: Option<String>,
}

/// Individual host leg status & output inside a matrix run.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreMatrixLegResult {
    pub leg_id: String,
    pub label: String,
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    pub os: String,
    pub arch: String,
    pub mode: String,
    pub command: Option<String>,
    pub prompt: Option<String>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: i64,
    pub stdout_tail: String,
    pub stderr_tail: String,
    pub error: Option<String>,
    pub worktree_path: Option<String>,
    pub worktree_cleaned: bool,
    pub branch: Option<String>,
    pub bundle_bytes: i32,
    pub artifacts: Vec<CorePulledMatrixArtifact>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
}

/// Response from `POST /api/fleet/matrix` and `GET /api/fleet/matrix/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreMatrixRunSnapshot {
    pub matrix_id: String,
    pub repo_name: String,
    pub branch: String,
    pub head_sha: String,
    pub cwd: String,
    pub status: String,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    pub legs: Vec<CoreMatrixLegResult>,
}

/// Request payload for `POST /api/fleet/teleport`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTeleportWorktreeRequest {
    pub target_host_id: String,
    pub cwd: String,
    pub session_id: Option<String>,
    pub source_agent_id: Option<String>,
    pub target_agent_id: Option<String>,
    pub include_wip: bool,
    pub include_checkpoints: bool,
}

/// Request payload for `POST /api/fleet/matrix`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreStartMatrixRunRequest {
    pub cwd: String,
    pub host_ids: Vec<String>,
    pub command: String,
    pub artifact_paths: Vec<String>,
    pub include_wip: bool,
    pub keep_worktree: bool,
}
