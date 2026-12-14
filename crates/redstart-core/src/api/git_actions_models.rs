//! `UniFFI` data models for Git workspace actions (`/workspace/git*`).

use crate::workspace_api_models::CoreGitStatus;

/// Branch entry inside `/workspace/git/meta`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitBranchEntry {
    pub name: String,
    pub is_current: bool,
    pub upstream: Option<String>,
    pub ahead: i32,
    pub behind: i32,
}

/// Stash entry inside `/workspace/git/meta`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitStashEntry {
    pub ref_name: String,
    pub index: i32,
    pub message: String,
    pub age: String,
}

/// Repository metadata returned by `GET /workspace/git/meta`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitRepoMeta {
    pub is_repo: bool,
    pub repo_root: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub upstream: Option<String>,
    pub remotes: Vec<String>,
    pub ahead: i32,
    pub behind: i32,
    pub branches: Vec<CoreGitBranchEntry>,
    pub stashes: Vec<CoreGitStashEntry>,
    pub staged_count: i32,
    pub unstaged_count: i32,
    pub untracked_count: i32,
}

/// Safe remote pull-request / compare URL extracted from git push output.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreRemoteActionUrl {
    pub url: String,
    pub label: String,
}

/// Outcome of a mutating `/workspace/git/*` POST action.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitActionResult {
    pub ok: bool,
    pub action: String,
    pub summary: String,
    pub output: String,
    pub remote_urls: Vec<CoreRemoteActionUrl>,
}

/// Conditional `ETag` poll result from `GET /workspace/git`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CoreGitStatusPollResult {
    NotModified,
    Updated {
        status: CoreGitStatus,
        etag: Option<String>,
    },
    Error,
}
