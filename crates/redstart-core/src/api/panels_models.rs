//! Shared `UniFFI` models for Dynamic Agent Panels converted directly from
//! [`redstart_protocol::dynamic_panel`] wire types.

use redstart_protocol::dynamic_panel::{
    NormalizedSparklinePoint, PanelAction, PanelBlock, PanelChecklistItem, PanelKeyValue,
    PanelMetric, PanelSelectOption, SessionPanelRecord, normalize_sparkline_points,
};

/// Normalized coordinate-free sparkline point (`x` and `y` in `0.0..=1.0`, `y=1.0` at top).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreSparklinePoint {
    pub x: f64,
    pub y: f64,
}

impl From<NormalizedSparklinePoint> for CoreSparklinePoint {
    fn from(pt: NormalizedSparklinePoint) -> Self {
        Self { x: pt.x, y: pt.y }
    }
}

/// KPI metric card inside a [`CorePanelBlock::Metrics`] block.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CorePanelMetric {
    pub label: String,
    pub value: String,
    pub delta: Option<String>,
    pub tone: String,
    pub sparkline_points: Vec<CoreSparklinePoint>,
}

/// Key/value status row inside a [`CorePanelBlock::KeyValues`] block.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePanelKeyValue {
    pub key: String,
    pub value: String,
    pub tone: String,
    pub copyable: bool,
    pub progress_pct: Option<u8>,
}

/// Interactive checklist row inside a [`CorePanelBlock::Checklist`] block.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePanelChecklistItem {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub checked: bool,
    pub tone: String,
}

/// Selectable option for a [`CorePanelAction`] with `kind == "pick"`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePanelSelectOption {
    pub value: String,
    pub label: String,
}

/// Interactive button, text input, or picker control inside a [`CorePanelBlock::Actions`] block.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePanelAction {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub tone: String,
    pub placeholder: Option<String>,
    pub default_value: Option<String>,
    pub submit_label: Option<String>,
    pub confirm_prompt: Option<String>,
    pub suggest_command: Option<String>,
    pub options: Vec<CorePanelSelectOption>,
}

/// Typed declarative content block rendered natively on Android and iOS.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum CorePanelBlock {
    Metrics {
        title: Option<String>,
        items: Vec<CorePanelMetric>,
    },
    KeyValues {
        title: Option<String>,
        items: Vec<CorePanelKeyValue>,
    },
    Table {
        title: Option<String>,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Checklist {
        id: String,
        title: Option<String>,
        notify_on_toggle: bool,
        items: Vec<CorePanelChecklistItem>,
    },
    Text {
        title: Option<String>,
        body: String,
        tone: String,
    },
    Code {
        title: Option<String>,
        language: Option<String>,
        content: String,
        file_path: Option<String>,
    },
    Mermaid {
        title: Option<String>,
        diagram: String,
    },
    Actions {
        title: Option<String>,
        items: Vec<CorePanelAction>,
    },
}

/// Resolved dynamic agent panel attached to a Redstart session.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreSessionPanel {
    pub session_id: String,
    pub panel_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: String,
    pub placement: String,
    pub sort_order: i32,
    pub revision: u64,
    pub updated_at: i64,
    pub live_source: Option<String>,
    pub live_refresh_secs: Option<u32>,
    pub blocks: Vec<CorePanelBlock>,
    pub live_blocks: Vec<CorePanelBlock>,
    pub live_error: Option<String>,
}

/// Result returned by panel checklist toggle or action invocation endpoints.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePanelActionOutcome {
    pub ok: bool,
    pub mode: String,
    pub panel_id: String,
    pub revision: Option<u64>,
    pub prompt: Option<String>,
    pub command: Option<String>,
    pub error: Option<String>,
}

fn map_metric(m: PanelMetric) -> CorePanelMetric {
    let sparkline_points = normalize_sparkline_points(&m.sparkline)
        .into_iter()
        .map(CoreSparklinePoint::from)
        .collect();
    CorePanelMetric {
        label: m.label,
        value: m.value,
        delta: m.delta,
        tone: m.tone.as_str().to_owned(),
        sparkline_points,
    }
}

fn map_kv(kv: PanelKeyValue) -> CorePanelKeyValue {
    CorePanelKeyValue {
        key: kv.key,
        value: kv.value,
        tone: kv.tone.as_str().to_owned(),
        copyable: kv.copyable,
        progress_pct: kv.progress_pct,
    }
}

fn map_check(item: PanelChecklistItem) -> CorePanelChecklistItem {
    CorePanelChecklistItem {
        id: item.id,
        label: item.label,
        detail: item.detail,
        checked: item.checked,
        tone: item.tone.as_str().to_owned(),
    }
}

fn map_option(opt: PanelSelectOption) -> CorePanelSelectOption {
    CorePanelSelectOption {
        value: opt.value,
        label: opt.label,
    }
}

fn map_action(act: PanelAction) -> CorePanelAction {
    CorePanelAction {
        id: act.id,
        label: act.label,
        kind: act.kind.as_str().to_owned(),
        tone: act.tone.as_str().to_owned(),
        placeholder: act.placeholder,
        default_value: act.default_value,
        submit_label: act.submit_label,
        confirm_prompt: act.confirm_prompt,
        suggest_command: act.suggest_command,
        options: act.options.into_iter().map(map_option).collect(),
    }
}

pub(crate) fn map_panel_block(block: PanelBlock) -> CorePanelBlock {
    match block {
        PanelBlock::Metrics { title, items } => CorePanelBlock::Metrics {
            title,
            items: items.into_iter().map(map_metric).collect(),
        },
        PanelBlock::KeyValues { title, items } => CorePanelBlock::KeyValues {
            title,
            items: items.into_iter().map(map_kv).collect(),
        },
        PanelBlock::Table {
            title,
            columns,
            rows,
        } => CorePanelBlock::Table {
            title,
            columns,
            rows,
        },
        PanelBlock::Checklist {
            id,
            title,
            notify_on_toggle,
            items,
        } => CorePanelBlock::Checklist {
            id,
            title,
            notify_on_toggle,
            items: items.into_iter().map(map_check).collect(),
        },
        PanelBlock::Text { title, body, tone } => CorePanelBlock::Text {
            title,
            body,
            tone: tone.as_str().to_owned(),
        },
        PanelBlock::Code {
            title,
            language,
            content,
            file_path,
        } => CorePanelBlock::Code {
            title,
            language,
            content,
            file_path,
        },
        PanelBlock::Mermaid { title, diagram } => CorePanelBlock::Mermaid { title, diagram },
        PanelBlock::Actions { title, items } => CorePanelBlock::Actions {
            title,
            items: items.into_iter().map(map_action).collect(),
        },
    }
}

pub(crate) fn map_session_panel(rec: SessionPanelRecord) -> CoreSessionPanel {
    let live_source = rec
        .live_binding
        .as_ref()
        .map(|b| b.source.as_str().to_owned());
    let live_refresh_secs = rec.live_binding.as_ref().and_then(|b| b.refresh_secs);
    CoreSessionPanel {
        session_id: rec.session_id,
        panel_id: rec.panel_id,
        title: rec.title,
        subtitle: rec.subtitle,
        icon: rec.icon.as_str().to_owned(),
        placement: rec.placement.as_str().to_owned(),
        sort_order: rec.sort_order,
        revision: rec.revision,
        updated_at: rec.updated_at,
        live_source,
        live_refresh_secs,
        blocks: rec.blocks.into_iter().map(map_panel_block).collect(),
        live_blocks: rec.live_blocks.into_iter().map(map_panel_block).collect(),
        live_error: rec.live_error,
    }
}
