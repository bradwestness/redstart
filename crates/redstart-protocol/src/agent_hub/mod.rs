//! Unified Visual Session Tree & Live DAG Agent Hub models and deterministic semantic rail layout.
//!
//! Centralizes session lineage (`omp`/ACP forks, revisions, continuations, subagents) and durable
//! multi-agent Run DAGs into one coordinate-free topology snapshot shared across `redstart-server`,
//! `redstart-core` (`UniFFI`), Web UI, and Android.

mod layout;
mod rail;

pub use layout::{build_agent_hub_snapshot, filter_agent_hub_snapshot};

use serde::{Deserialize, Serialize};

use crate::pty_status::is_unsafe_terminal_char;

/// Canonical 8-color branch lane palette matching `git_rail_layout::RAIL_PALETTE`.
pub const AGENT_HUB_PALETTE: [&str; 8] = [
    "#f05a28", "#38bdf8", "#4ade80", "#c084fc", "#fbbf24", "#f472b6", "#2dd4bf", "#a3e635",
];

/// Maximum number of nodes emitted in a single Agent Hub snapshot.
pub const MAX_AGENT_HUB_NODES: usize = 160;

/// Maximum concurrent railway lanes allocated by the topology layout engine.
pub const MAX_AGENT_HUB_LANES: usize = 10;

/// Maximum characters preserved in node titles and subtitles.
pub const MAX_AGENT_HUB_TITLE_CHARS: usize = 160;

/// Maximum characters preserved in short identifiers/badges (agent, role, model).
pub const MAX_AGENT_HUB_BADGE_CHARS: usize = 64;

/// Unified kind of node in the Visual Session Tree & Live DAG Agent Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHubNodeKind {
    Session,
    Fork,
    Revision,
    Subagent,
    DagRun,
    DagChild,
}

impl AgentHubNodeKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Fork => "fork",
            Self::Revision => "revision",
            Self::Subagent => "subagent",
            Self::DagRun => "dag_run",
            Self::DagChild => "dag_child",
        }
    }

    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "session" | "main" => Some(Self::Session),
            "fork" => Some(Self::Fork),
            "revision" | "continuation" => Some(Self::Revision),
            "subagent" => Some(Self::Subagent),
            "dag_run" | "run" => Some(Self::DagRun),
            "dag_child" | "child" => Some(Self::DagChild),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_dag(self) -> bool {
        matches!(self, Self::DagRun | Self::DagChild)
    }

    #[must_use]
    pub const fn is_fork_or_revision(self) -> bool {
        matches!(self, Self::Fork | Self::Revision)
    }
}

/// Unified execution/liveness status of an Agent Hub node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHubNodeStatus {
    ActiveTurn,
    Running,
    WaitingChildren,
    Parked,
    Interrupted,
    LiveLocal,
    LiveExternal,
    Idle,
    Completed,
    Failed,
    Cancelled,
}

impl AgentHubNodeStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ActiveTurn => "active_turn",
            Self::Running => "running",
            Self::WaitingChildren => "waiting_children",
            Self::Parked => "parked",
            Self::Interrupted => "interrupted",
            Self::LiveLocal => "live_local",
            Self::LiveExternal => "live_external",
            Self::Idle => "idle",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "active_turn" => Some(Self::ActiveTurn),
            "running" => Some(Self::Running),
            "waiting_children" => Some(Self::WaitingChildren),
            "parked" => Some(Self::Parked),
            "interrupted" => Some(Self::Interrupted),
            "live_local" => Some(Self::LiveLocal),
            "live_external" => Some(Self::LiveExternal),
            "idle" => Some(Self::Idle),
            "completed" | "done" => Some(Self::Completed),
            "failed" | "error" => Some(Self::Failed),
            "cancelled" | "canceled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// True while a turn, durable run, or local/external agent session is actively live.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(
            self,
            Self::ActiveTurn
                | Self::Running
                | Self::WaitingChildren
                | Self::Parked
                | Self::LiveLocal
                | Self::LiveExternal
        )
    }

    /// True when the node requires human attention (interrupted, waiting on children, or failed).
    #[must_use]
    pub const fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::Interrupted | Self::WaitingChildren | Self::Parked | Self::Failed
        )
    }

    /// Ordering rank used to float active/attention trees ahead of idle/completed history.
    #[must_use]
    pub const fn priority_rank(self) -> u8 {
        match self {
            Self::ActiveTurn | Self::Running => 4,
            Self::WaitingChildren | Self::Parked | Self::Interrupted => 3,
            Self::LiveLocal | Self::LiveExternal => 2,
            Self::Failed => 1,
            Self::Idle | Self::Completed | Self::Cancelled => 0,
        }
    }
}

/// Filter lens for narrowing the Agent Hub tree while preserving parent context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHubFilter {
    #[default]
    All,
    Active,
    Dag,
    Forks,
}

impl AgentHubFilter {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Active => "active",
            Self::Dag => "dag",
            Self::Forks => "forks",
        }
    }

    #[must_use]
    pub fn parse_lossy(raw: Option<&str>) -> Self {
        match raw
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
            .unwrap_or("all")
        {
            "active" | "live" => Self::Active,
            "dag" | "dags" | "runs" => Self::Dag,
            "fork" | "forks" | "branches" => Self::Forks,
            _ => Self::All,
        }
    }
}

/// Compact per-session `turn_telemetry` summary surfaced directly on tree nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentHubTelemetrySummary {
    pub turns: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_per_sec: Option<f64>,
    pub tool_calls: u32,
}

/// Host-evaluated action affordances for a node so thin clients never duplicate eligibility rules.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHubAvailableActions {
    pub can_jump: bool,
    pub can_steer: bool,
    pub can_fork: bool,
    pub can_wake_dag: bool,
    pub can_rewind_retry: bool,
    pub can_cancel: bool,
}

/// Coordinate-free railway track segment kind (wire-compatible with `SemanticRailRow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHubRailTrackKind {
    PassThrough,
    InStraight,
    InMerge,
    OutStraight,
    OutFork,
    OutJoin,
}

/// Coordinate-free node dot kind (wire-compatible with `SemanticRailRow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHubRailNodeKind {
    Commit,
    Merge,
    Root,
    Tip,
}

/// Single railway track piece inside an Agent Hub row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHubRailTrack {
    pub kind: AgentHubRailTrackKind,
    pub from_lane: usize,
    pub to_lane: usize,
    pub color_idx: usize,
}

/// Semantic node dot descriptor inside an Agent Hub row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHubRailNode {
    pub lane: usize,
    pub color_idx: usize,
    pub kind: AgentHubRailNodeKind,
}

/// Coordinate-free semantic railway specification for one row in the Agent Hub tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHubRailRow {
    pub lanes: usize,
    pub node: AgentHubRailNode,
    pub tracks: Vec<AgentHubRailTrack>,
}

/// Raw unlaid-out node input fed into [`build_agent_hub_snapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentHubNodeInput {
    pub node_id: String,
    #[serde(default)]
    pub parent_ids: Vec<String>,
    pub kind: AgentHubNodeKind,
    pub status: AgentHubNodeStatus,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<AgentHubTelemetrySummary>,
    #[serde(default)]
    pub actions: AgentHubAvailableActions,
}

/// Topologically ordered, rail-annotated node ready for Web SVG or Android Canvas rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentHubNode {
    pub node_id: String,
    #[serde(default)]
    pub parent_ids: Vec<String>,
    pub kind: AgentHubNodeKind,
    pub status: AgentHubNodeStatus,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub updated_at: i64,
    pub depth: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<AgentHubTelemetrySummary>,
    pub actions: AgentHubAvailableActions,
    pub rail: AgentHubRailRow,
}

/// Summary counters across the snapshot for toolbar pills and filter chips.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHubCounts {
    pub total: u32,
    pub active: u32,
    pub waiting_children: u32,
    pub interrupted: u32,
    pub forks: u32,
    pub dag_runs: u32,
}

/// Complete Visual Session Tree & Live DAG Agent Hub response snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentHubSnapshot {
    pub generated_at_ms: i64,
    pub palette: Vec<String>,
    pub counts: AgentHubCounts,
    pub nodes: Vec<AgentHubNode>,
}

/// Strips unsafe control/bidi characters, collapses whitespace runs, and bounds length.
#[must_use]
pub fn sanitize_hub_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    let mut count = 0usize;
    let mut prev_ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                if count >= max_chars {
                    break;
                }
                out.push(' ');
                count += 1;
                prev_ws = true;
            }
            continue;
        }
        if is_unsafe_terminal_char(ch) {
            continue;
        }
        if count >= max_chars {
            break;
        }
        out.push(ch);
        count += 1;
        prev_ws = false;
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Maps canonical ACP agent IDs (and `remote_<host>_<agent>_<hash>` tunnel IDs) to
/// human-readable display names, falling back to the raw ID when unknown.
#[must_use]
pub fn agent_display_label(agent_id: &str) -> &str {
    let canonical = {
        let mut parts = agent_id.split('_');
        match (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            (Some("remote"), Some(_), Some(agent_part), Some(_), None) => agent_part,
            _ => agent_id,
        }
    };
    match canonical {
        "agy" | "antigravity" => "Antigravity",
        "qwen" | "qwen-code" => "Qwen Code",
        "claude" | "claude-code" => "Claude Code",
        "codex" => "Codex",
        "gemini" => "Gemini",
        "opencode" => "OpenCode",
        "goose" => "Goose",
        "omp" | "oh-my-pi" => "Oh My Pi",
        _ => agent_id,
    }
}

/// Formats a millisecond duration compactly (`3.2s`, `45s`, `12m 31s`, `50h 10m`).
#[must_use]
pub fn format_duration_compact(duration_ms: u64) -> String {
    if duration_ms < 10_000 {
        let tenths = (duration_ms + 50) / 100;
        return format!("{}.{}s", tenths / 10, tenths % 10);
    }
    let whole_secs = (duration_ms / 1000) + u64::from(duration_ms % 1000 >= 500);
    if whole_secs < 60 {
        format!("{whole_secs}s")
    } else if whole_secs < 3600 {
        let mins = whole_secs / 60;
        let secs = whole_secs % 60;
        if secs == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {secs}s")
        }
    } else {
        let hours = whole_secs / 3600;
        let mins = (whole_secs % 3600) / 60;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {mins}m")
        }
    }
}

/// Formats a compact human-readable telemetry badge (e.g. `"claude-sonnet · 1.2k out · 48 tok/s · 2m 15s"`).
#[must_use]
pub fn format_telemetry_compact(t: &AgentHubTelemetrySummary) -> String {
    let mut parts = Vec::new();
    if let Some(model) = t
        .model_id
        .as_deref()
        .and_then(|m| sanitize_hub_text(m, MAX_AGENT_HUB_BADGE_CHARS))
    {
        parts.push(model);
    }
    if t.turns > 0 {
        parts.push(if t.turns == 1 {
            "1 turn".to_owned()
        } else {
            format!("{} turns", t.turns)
        });
    }
    let total_tok = t.input_tokens.saturating_add(t.output_tokens);
    if total_tok > 0 {
        parts.push(format!("{} tok", format_compact_count(total_tok)));
    }
    if let Some(tps) = t.tokens_per_sec.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("{tps:.0} t/s"));
    }
    if t.duration_ms > 0 {
        parts.push(format_duration_compact(t.duration_ms));
    }
    if t.tool_calls > 0 {
        parts.push(format!("{} tools", t.tool_calls));
    }
    parts.join(" · ")
}

fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        let tenths = (n + 50_000) / 100_000;
        format!("{}.{}M", tenths / 10, tenths % 10)
    } else if n >= 1_000 {
        let tenths = (n + 50) / 100;
        format!("{}.{}k", tenths / 10, tenths % 10)
    } else {
        n.to_string()
    }
}
