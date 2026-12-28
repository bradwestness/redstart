//! Typed `UniFFI` DTOs shared across Android, iOS, and future native Redstart clients
//! for workspace, git, schedules, semantic highlighting, and session-state REST endpoints.

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitFileChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub added: i32,
    pub removed: i32,
    pub binary: bool,
    pub generated: bool,
    pub vendored: bool,
    pub old_path: Option<String>,
    pub index_status: Option<String>,
    pub worktree_status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitStatus {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub ahead: i32,
    pub behind: i32,
    pub files: Vec<CoreGitFileChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFileNestingGroup {
    pub parent: String,
    pub children: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreWorkspaceFiles {
    pub files: Vec<String>,
    pub truncated: bool,
    pub nested_children: Vec<CoreFileNestingGroup>,
    pub compact_folders: bool,
    pub nested_expand_default: bool,
    pub excluded_count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreDirectoryEntry {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreDirectoryList {
    pub current_dir: String,
    pub parent_dir: Option<String>,
    pub filter: String,
    pub exists: bool,
    pub entries: Vec<CoreDirectoryEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreSemanticSpan {
    pub start: i32,
    pub length: i32,
    pub kind: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreIntralineRange {
    pub start: i32,
    pub length: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreFoldRange {
    pub start: i32,
    pub end: i32,
    pub kind: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSemanticHighlight {
    pub language: String,
    pub lines: Vec<Vec<CoreSemanticSpan>>,
    pub intraline: Vec<Vec<CoreIntralineRange>>,
    pub folds: Vec<CoreFoldRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreGraphEdge {
    pub from_col: i32,
    pub to_col: i32,
    pub color_idx: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreRailTrackKind {
    PassThrough,
    InStraight,
    InMerge,
    OutStraight,
    OutFork,
    OutJoin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreRailNodeKind {
    Commit,
    Merge,
    Root,
    Tip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreRailTrack {
    pub kind: CoreRailTrackKind,
    pub from_lane: i32,
    pub to_lane: i32,
    pub color_idx: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreRailNode {
    pub lane: i32,
    pub color_idx: i32,
    pub kind: CoreRailNodeKind,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSemanticRailRow {
    pub lanes: i32,
    pub node: CoreRailNode,
    pub tracks: Vec<CoreRailTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitGraphCommit {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub timestamp: i64,
    pub subject: String,
    pub refs: Vec<String>,
    pub col: i32,
    pub color_idx: i32,
    pub pass_through: Vec<i32>,
    pub in_edges: Vec<CoreGraphEdge>,
    pub out_edges: Vec<CoreGraphEdge>,
    pub rail: Option<CoreSemanticRailRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreGitHistory {
    pub is_repo: bool,
    pub path: Option<String>,
    pub include_checkpoints: bool,
    pub max_lanes: i32,
    pub commits: Vec<CoreGitGraphCommit>,
    pub rail_palette: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreCommitFileStat {
    pub path: String,
    pub added: i32,
    pub removed: i32,
    pub binary: bool,
    pub status: Option<String>,
    pub old_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreCommitDetail {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub subject: String,
    pub body: String,
    pub files: Vec<CoreCommitFileStat>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFilePreview {
    pub path: String,
    pub content: String,
    pub is_diff: bool,
    pub truncated: bool,
    pub is_binary: bool,
    pub mime_type: String,
    pub size_bytes: i64,
    pub raw_bytes: Option<Vec<u8>>,
    pub commit_detail: Option<CoreCommitDetail>,
    pub highlight: Option<CoreSemanticHighlight>,
    pub tab_size: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreScheduledTask {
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
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreKeyValuePair {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreClientState {
    pub active_agent_id: Option<String>,
    pub active_session_id: Option<String>,
    pub active_cwd: Option<String>,
    pub last_sessions_by_agent: Vec<CoreKeyValuePair>,
    pub busy_send_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSessionMetaLists {
    pub pinned: Vec<String>,
    pub archived: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreActiveTurn {
    pub agent_id: String,
    pub session_id: String,
    pub label: String,
    pub started_at: i64,
}
