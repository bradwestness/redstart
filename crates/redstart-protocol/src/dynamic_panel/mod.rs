//! Typed, declarative Dynamic Agent Panel protocol shared across `redstart-server`,
//! `redstart-core` (`UniFFI`), the MASH/HTMX Web UI, and Android Jetpack Compose.
//!
//! All schema bounds, sanitization, checklist mutations, sparkline normalization, and
//! structured action-callback formatting live here as the single source of truth.

mod ops;
mod validate;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use ops::{
    find_action_in_spec, format_checklist_toggle_prompt, format_panel_action_prompt,
    normalize_sparkline_points, toggle_checklist_item_in_spec,
};
pub use validate::{is_valid_panel_id, normalize_panel_spec};

/// Maximum concurrent dynamic panels stored per session.
pub const MAX_PANELS_PER_SESSION: usize = 8;
/// Maximum characters in a panel identifier (`[a-zA-Z0-9._-]`).
pub const MAX_PANEL_ID_CHARS: usize = 64;
/// Maximum characters in a panel title.
pub const MAX_PANEL_TITLE_CHARS: usize = 120;
/// Maximum characters in a panel subtitle.
pub const MAX_PANEL_SUBTITLE_CHARS: usize = 240;
/// Maximum declarative blocks in a single panel.
pub const MAX_BLOCKS_PER_PANEL: usize = 24;
/// Maximum items inside a single block (metrics, rows, checklist items, actions, options).
pub const MAX_ITEMS_PER_BLOCK: usize = 64;
/// Maximum columns in a table block.
pub const MAX_TABLE_COLUMNS: usize = 8;
/// Maximum points in a metric sparkline.
pub const MAX_SPARKLINE_POINTS: usize = 64;
/// Maximum characters in a prose/text block or mermaid diagram.
pub const MAX_TEXT_CHARS: usize = 4096;
/// Maximum characters in a code/log block.
pub const MAX_CODE_CHARS: usize = 16_384;
/// Maximum characters in a user-submitted action input value.
pub const MAX_ACTION_VALUE_CHARS: usize = 2048;
/// Minimum allowed auto-refresh interval in seconds for live host bindings.
pub const MIN_LIVE_REFRESH_SECS: u32 = 5;
/// Maximum allowed auto-refresh interval in seconds for live host bindings.
pub const MAX_LIVE_REFRESH_SECS: u32 = 300;

/// Semantic status tone shared across Web CSS classes and Android Material 3 colors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelTone {
    #[default]
    Neutral,
    Info,
    Ok,
    Warn,
    Error,
}

impl PanelTone {
    /// Canonical lowercase wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Info => "info",
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// Allowlisted semantic icon identifiers mapped to Lucide SVGs on Web and Material Icons on Android.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelIcon {
    #[default]
    LayoutGrid,
    Activity,
    CheckSquare,
    Table,
    Code,
    Terminal,
    GitBranch,
    Cpu,
    AlertTriangle,
    Sparkles,
    List,
    FileText,
    Gauge,
}

impl PanelIcon {
    /// Canonical lowercase wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LayoutGrid => "layout_grid",
            Self::Activity => "activity",
            Self::CheckSquare => "check_square",
            Self::Table => "table",
            Self::Code => "code",
            Self::Terminal => "terminal",
            Self::GitBranch => "git_branch",
            Self::Cpu => "cpu",
            Self::AlertTriangle => "alert_triangle",
            Self::Sparkles => "sparkles",
            Self::List => "list",
            Self::FileText => "file_text",
            Self::Gauge => "gauge",
        }
    }
}

/// Preferred workspace placement hint for desktop layouts (mobile renders all panels in the Panels deck).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelPlacement {
    #[default]
    Side,
    Banner,
    Bottom,
}

impl PanelPlacement {
    /// Canonical lowercase wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Side => "side",
            Self::Banner => "banner",
            Self::Bottom => "bottom",
        }
    }
}

/// Safe host-side data source evaluated by `redstart-server` between agent turns (zero token burn).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelLiveSourceKind {
    GitStatus,
    HostStats,
    GpuProcesses,
    HomelabServices,
    RunDag,
    LspDiagnostics,
}

impl PanelLiveSourceKind {
    /// Canonical lowercase wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitStatus => "git_status",
            Self::HostStats => "host_stats",
            Self::GpuProcesses => "gpu_processes",
            Self::HomelabServices => "homelab_services",
            Self::RunDag => "run_dag",
            Self::LspDiagnostics => "lsp_diagnostics",
        }
    }
}

/// Live host-binding specification attached to a dynamic panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelLiveBinding {
    pub source: PanelLiveSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// Single KPI metric card inside a [`PanelBlock::Metrics`] block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelMetric {
    pub label: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(default)]
    pub tone: PanelTone,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sparkline: Vec<f64>,
}

/// Single key/value status row inside a [`PanelBlock::KeyValues`] block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelKeyValue {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub tone: PanelTone,
    #[serde(default)]
    pub copyable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_pct: Option<u8>,
}

/// Single interactive item inside a [`PanelBlock::Checklist`] block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelChecklistItem {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub tone: PanelTone,
}

/// Selectable option for a [`PanelActionKind::Pick`] control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelSelectOption {
    pub value: String,
    pub label: String,
}

/// Interactive control kind inside a [`PanelBlock::Actions`] block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelActionKind {
    #[default]
    Button,
    Input,
    Pick,
}

impl PanelActionKind {
    /// Canonical lowercase wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Input => "input",
            Self::Pick => "pick",
        }
    }
}

/// Single interactive control inside a [`PanelBlock::Actions`] block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub kind: PanelActionKind,
    #[serde(default)]
    pub tone: PanelTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggest_command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PanelSelectOption>,
}

/// Typed declarative content block inside a dynamic panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PanelBlock {
    Metrics {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        items: Vec<PanelMetric>,
    },
    KeyValues {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        items: Vec<PanelKeyValue>,
    },
    Table {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Checklist {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        notify_on_toggle: bool,
        items: Vec<PanelChecklistItem>,
    },
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        body: String,
        #[serde(default)]
        tone: PanelTone,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_path: Option<String>,
    },
    Mermaid {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        diagram: String,
    },
    Actions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        items: Vec<PanelAction>,
    },
}

/// Persisted declarative specification for one agent-authored panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelSpec {
    pub panel_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub icon: PanelIcon,
    #[serde(default)]
    pub placement: PanelPlacement,
    #[serde(default)]
    pub sort_order: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_binding: Option<PanelLiveBinding>,
    #[serde(default)]
    pub blocks: Vec<PanelBlock>,
}

/// Resolved panel wire payload served by `/api/sessions/{id}/panels` to Web, Android, and iOS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionPanelRecord {
    pub session_id: String,
    pub panel_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub icon: PanelIcon,
    #[serde(default)]
    pub placement: PanelPlacement,
    #[serde(default)]
    pub sort_order: i32,
    pub revision: u64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_binding: Option<PanelLiveBinding>,
    #[serde(default)]
    pub blocks: Vec<PanelBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_blocks: Vec<PanelBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_error: Option<String>,
}

/// Coordinate-free normalized sparkline point (`x` and `y` in `0.0..=1.0`, `y = 0.0` at bottom,
/// `y = 1.0` at top) shared between Web SVG and Android Compose Canvas sparkline painters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedSparklinePoint {
    pub x: f64,
    pub y: f64,
}

/// Validation errors returned when normalizing an untrusted [`PanelSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PanelValidationError {
    #[error("invalid `panel_id`: must be 1..={MAX_PANEL_ID_CHARS} ASCII `[a-zA-Z0-9._-]` chars")]
    InvalidPanelId,
    #[error("`title` must be non-empty")]
    EmptyTitle,
    #[error("panel must declare at least one block or a `live_binding`")]
    EmptyPanel,
    #[error("too many blocks: maximum is {MAX_BLOCKS_PER_PANEL}")]
    TooManyBlocks,
    #[error("invalid block `{field}`: {reason}")]
    InvalidBlock { field: String, reason: String },
}
