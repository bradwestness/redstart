//! `UniFFI` records for host-owned session catalog (`GET /api/sessions`) and reconciled session
//! open/snapshot (`POST /api/sessions/{id}/open`, `GET /api/sessions/{id}/snapshot`) responses.

use crate::types::{ConfigOptionInfo, PlanStep, SlashCommandInfo};
use crate::usage_parse::CoreContextUsage;
use crate::workspace_api_models::CoreActiveTurn;

/// One session entry returned by `GET /api/sessions`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSessionCatalogEntry {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub pinned: bool,
    pub archived: bool,
    pub active_turn: Option<CoreActiveTurn>,
    pub updated_at: i64,
    pub session_role: Option<String>,
    pub parent_session_id: Option<String>,
    pub live_state: Option<String>,
    pub message_count: Option<i64>,
    pub revision_count: Option<i32>,
}

/// Parsed response from `GET /api/sessions`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSessionCatalog {
    pub agent_id: String,
    pub sessions: Vec<CoreSessionCatalogEntry>,
    pub active_turns: Vec<CoreActiveTurn>,
    pub catalog_rev: u64,
}

/// One timeline item inside a reconciled session snapshot (`"user"`, `"agent"`, or `"tool"`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSnapshotItem {
    pub kind: String,
    pub id: String,
    pub body: String,
    pub thought: String,
    pub tool_call_id: Option<String>,
    pub title: Option<String>,
    pub tool_kind: Option<String>,
    pub status: Option<String>,
    pub detail: Option<String>,
    pub raw_json: Option<String>,
    pub attachments_json: Option<String>,
}

/// Parsed response from `POST /api/sessions/{id}/open` or `GET /api/sessions/{id}/snapshot`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreSessionSnapshot {
    pub session_id: String,
    pub cwd: Option<String>,
    pub loaded_from_agent: bool,
    pub short_circuited: bool,
    pub replay_seq: i64,
    pub items: Vec<CoreSnapshotItem>,
    pub pending_permissions_json: Vec<String>,
    pub pending_elicitations_json: Vec<String>,
    pub plan: Vec<PlanStep>,
    pub config_options: Vec<ConfigOptionInfo>,
    pub available_commands: Vec<SlashCommandInfo>,
    pub active_turn: Option<CoreActiveTurn>,
    pub usage: Option<CoreContextUsage>,
    pub catalog_rev: u64,
}
