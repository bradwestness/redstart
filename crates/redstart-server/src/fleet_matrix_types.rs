//! Shared types, OS/arch target matching, and repo build/test preset detection for
//! the Cross-OS Build/Verify Matrix (`POST /api/fleet/matrix` & `run_matrix_verify` MCP tool).

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Maximum parallel legs permitted in one matrix verification run.
pub const MAX_MATRIX_LEGS: usize = 8;
/// Maximum completed/running matrix runs retained in memory.
pub const MAX_MATRIX_RUNS: usize = 32;
/// Maximum stdout or stderr tail bytes retained per matrix leg (128 KiB).
pub const MAX_MATRIX_LOG_BYTES: usize = 128 * 1024;
/// Maximum build artifacts pulled back per matrix leg.
pub const MAX_MATRIX_ARTIFACTS_PER_LEG: usize = 8;
/// Default per-leg command timeout in seconds.
pub const DEFAULT_MATRIX_TIMEOUT_SECS: u64 = 300;
/// Hard ceiling for per-leg command timeout in seconds.
pub const MAX_MATRIX_TIMEOUT_SECS: u64 = 900;
/// Maximum command string length accepted for matrix legs.
pub const MAX_MATRIX_COMMAND_BYTES: usize = 4096;

const fn default_true() -> bool {
    true
}

/// Normalizes user/agent OS selectors (`darwin`, `osx`, `macos`, `win32`, etc.) to `std::env::consts::OS`.
#[must_use]
pub fn normalize_os_selector(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "linux" => Some("linux"),
        "macos" | "darwin" | "osx" | "mac" => Some("macos"),
        "windows" | "win" | "win32" | "win64" => Some("windows"),
        _ => None,
    }
}

/// Normalizes architecture selectors (`arm64`, `amd64`, etc.) to `std::env::consts::ARCH`.
#[must_use]
pub fn normalize_arch_selector(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" | "x64" => Some("x86_64"),
        "aarch64" | "arm64" => Some("aarch64"),
        _ => None,
    }
}

/// Detects common build/test command presets for a repository root.
#[must_use]
pub fn detect_repo_command_presets(repo_root: &Path) -> Vec<MatrixCommandPreset> {
    let mut presets = Vec::new();
    if repo_root.join("Cargo.toml").is_file() {
        presets.push(MatrixCommandPreset {
            label: "cargo test".to_owned(),
            command: "cargo test".to_owned(),
        });
        presets.push(MatrixCommandPreset {
            label: "cargo clippy".to_owned(),
            command: "cargo clippy --all-targets -- -D warnings".to_owned(),
        });
        presets.push(MatrixCommandPreset {
            label: "cargo build --release".to_owned(),
            command: "cargo build --release".to_owned(),
        });
    }
    if repo_root.join("package.json").is_file() {
        presets.push(MatrixCommandPreset {
            label: "npm test".to_owned(),
            command: "npm test".to_owned(),
        });
    }
    if repo_root.join("go.mod").is_file() {
        presets.push(MatrixCommandPreset {
            label: "go test ./...".to_owned(),
            command: "go test ./...".to_owned(),
        });
    }
    if repo_root.join("pyproject.toml").is_file() || repo_root.join("pytest.ini").is_file() {
        presets.push(MatrixCommandPreset {
            label: "pytest".to_owned(),
            command: "pytest".to_owned(),
        });
    }
    if repo_root.join("android").join("gradlew").is_file() {
        presets.push(MatrixCommandPreset {
            label: "Android test + APK".to_owned(),
            command: "./android/gradlew -p android testDebugUnitTest assembleDebug".to_owned(),
        });
    }
    presets
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixCommandPreset {
    pub label: String,
    pub command: String,
}

/// Summary of one candidate host returned by `GET /api/fleet/matrix/targets`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixTargetHost {
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    pub online: bool,
    pub os: String,
    pub arch: String,
    pub has_repo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub agents: Vec<String>,
}

/// Response returned by `GET /api/fleet/matrix/targets`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixTargetsResponse {
    pub self_host_id: String,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub is_dirty: bool,
    pub hosts: Vec<MatrixTargetHost>,
    pub presets: Vec<MatrixCommandPreset>,
}

/// One leg requested in a cross-OS build/verify matrix run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixLegSpec {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub artifact_paths: Vec<String>,
    #[serde(default)]
    pub label: Option<String>,
}

/// Request posted to `POST /api/fleet/matrix`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixRunRequest {
    pub cwd: String,
    pub legs: Vec<MatrixLegSpec>,
    #[serde(default = "default_true")]
    pub include_wip: bool,
    #[serde(default)]
    pub keep_worktree: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Request sent to `POST /api/fleet/matrix/exec` on a receiving host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixExecRequest {
    pub worktree_path: String,
    pub command: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub artifact_paths: Vec<String>,
}

const fn default_timeout() -> u64 {
    DEFAULT_MATRIX_TIMEOUT_SECS
}

/// Artifact digest entry reported by `POST /api/fleet/matrix/exec` prior to binary pull-back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixExecArtifactDigest {
    pub rel_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Response returned by `POST /api/fleet/matrix/exec`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixExecResponse {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub stdout_tail: String,
    pub stderr_tail: String,
    #[serde(default)]
    pub artifacts: Vec<MatrixExecArtifactDigest>,
}

/// Request posted to `POST /api/fleet/matrix/fetch-artifact`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixFetchArtifactRequest {
    pub worktree_path: String,
    pub rel_path: String,
}

/// One SHA-256-verified artifact pulled back into the originating workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PulledMatrixArtifact {
    pub rel_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_path: Option<String>,
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatrixLegStatus {
    Queued,
    Teleporting,
    Running,
    Passed,
    Failed,
}

/// Live state and final outcome for a single matrix verification leg.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixLegResult {
    pub leg_id: String,
    pub label: String,
    pub host_id: String,
    pub host_name: String,
    pub host_web_url: String,
    pub is_self: bool,
    pub os: String,
    pub arch: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub status: MatrixLegStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    #[serde(default)]
    pub stdout_tail: String,
    #[serde(default)]
    pub stderr_tail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    pub worktree_cleaned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub bundle_bytes: usize,
    #[serde(default)]
    pub artifacts: Vec<PulledMatrixArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
}

/// Snapshot of a cross-OS matrix verification run (`GET /api/fleet/matrix/{id}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixRunSnapshot {
    pub matrix_id: String,
    pub repo_name: String,
    pub branch: String,
    pub head_sha: String,
    pub cwd: String,
    pub status: String,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    pub legs: Vec<MatrixLegResult>,
}

impl MatrixRunSnapshot {
    pub fn recompute_overall_status(&mut self, now: i64) {
        let any_active = self.legs.iter().any(|l| {
            matches!(
                l.status,
                MatrixLegStatus::Queued | MatrixLegStatus::Teleporting | MatrixLegStatus::Running
            )
        });
        if any_active {
            "running".clone_into(&mut self.status);
            return;
        }
        let passed = self
            .legs
            .iter()
            .filter(|l| l.status == MatrixLegStatus::Passed)
            .count();
        let failed = self
            .legs
            .iter()
            .filter(|l| l.status == MatrixLegStatus::Failed)
            .count();
        self.status = if failed == 0 {
            "passed".to_owned()
        } else if passed == 0 {
            "failed".to_owned()
        } else {
            "partial".to_owned()
        };
        if self.finished_at.is_none() {
            self.finished_at = Some(now);
        }
    }
}

/// Returns MCP tool definitions for `teleport_worktree` and `run_matrix_verify`.
#[must_use]
pub fn teleport_and_matrix_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "teleport_worktree",
            "description": "Teleports the current Git repository state (commits + uncommitted WIP + hidden checkpoints) directly over the tailnet to a sibling Redstart host without pushing to a remote forge, creating an isolated linked worktree on the destination host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "Target fleet host name or ID." },
                    "cwd": { "type": "string", "description": "Optional local Git repository path to teleport (defaults to the session working directory)." },
                    "include_wip": { "type": "boolean", "description": "Include staged, unstaged, and untracked non-ignored changes (default true)." },
                    "include_checkpoints": { "type": "boolean", "description": "Include recent refs/redstart/checkpoints/* refs (default true)." },
                    "dest_repo_path": { "type": "string", "description": "Optional explicit destination repository path on the target host." },
                    "branch_hint": { "type": "string", "description": "Optional branch slug hint for the teleported worktree." }
                },
                "required": ["host"]
            }
        }),
        json!({
            "name": "run_matrix_verify",
            "description": "Teleports the current Git worktree (including uncommitted WIP) to one or more fleet hosts selected by host name or OS/arch, runs build/test commands (gated by a single human Approve/Deny confirmation) or durable DAG prompts in parallel, and pulls back SHA-256-verified build artifacts into .redstart-artifacts/.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "legs": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 8,
                        "items": {
                            "type": "object",
                            "properties": {
                                "host": { "type": "string", "description": "Explicit target host name/ID (or 'self')." },
                                "os": { "type": "string", "description": "Target OS selector: linux, macos, or windows." },
                                "arch": { "type": "string", "description": "Optional target arch selector: x86_64 or aarch64." },
                                "command": { "type": "string", "description": "Shell build/test command to execute inside the teleported worktree (human-approval gated)." },
                                "prompt": { "type": "string", "description": "Optional agentic verification prompt to run via durable DAG child inside the teleported worktree." },
                                "agent": { "type": "string", "description": "Optional ACP agent ID for prompt legs." },
                                "artifact_paths": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "description": "Optional relative paths inside the remote worktree to pull back with SHA-256 verification."
                                },
                                "label": { "type": "string", "description": "Optional display label for this leg." }
                            }
                        }
                    },
                    "include_wip": { "type": "boolean", "description": "Include uncommitted working-tree changes (default true)." },
                    "cwd": { "type": "string", "description": "Optional local Git repository path to teleport (defaults to the session working directory)." },
                    "keep_worktree": { "type": "boolean", "description": "Keep remote worktrees after passing (default false; failed worktrees are always kept)." },
                    "timeout_secs": { "type": "integer", "description": "Per-leg command timeout in seconds (default 300, max 900)." },
                    "reason": { "type": "string", "description": "Concise human-readable reason shown in the Approve/Deny prompt." }
                },
                "required": ["legs"]
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_os_and_arch_selectors() {
        assert_eq!(normalize_os_selector("Darwin"), Some("macos"));
        assert_eq!(normalize_os_selector("osx"), Some("macos"));
        assert_eq!(normalize_os_selector("linux"), Some("linux"));
        assert_eq!(normalize_os_selector("win64"), Some("windows"));
        assert_eq!(normalize_os_selector("freebsd"), None);

        assert_eq!(normalize_arch_selector("arm64"), Some("aarch64"));
        assert_eq!(normalize_arch_selector("amd64"), Some("x86_64"));
        assert_eq!(normalize_arch_selector("riscv64"), None);
    }
}
