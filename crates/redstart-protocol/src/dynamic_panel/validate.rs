use std::collections::HashSet;
use std::path::{Component, Path};

use crate::sanitize_terminal_command;

use super::ops::{sanitize_multiline, sanitize_single_line};
use super::{
    MAX_BLOCKS_PER_PANEL, MAX_CODE_CHARS, MAX_ITEMS_PER_BLOCK, MAX_LIVE_REFRESH_SECS,
    MAX_PANEL_ID_CHARS, MAX_PANEL_SUBTITLE_CHARS, MAX_PANEL_TITLE_CHARS, MAX_SPARKLINE_POINTS,
    MAX_TABLE_COLUMNS, MAX_TEXT_CHARS, MIN_LIVE_REFRESH_SECS, PanelAction, PanelActionKind,
    PanelBlock, PanelChecklistItem, PanelKeyValue, PanelLiveBinding, PanelMetric,
    PanelSelectOption, PanelSpec, PanelValidationError,
};

const MAX_ITEM_ID_CHARS: usize = 64;
const MAX_LABEL_CHARS: usize = 160;
const MAX_VALUE_CHARS: usize = 512;
const MAX_DELTA_CHARS: usize = 48;
const MAX_CELL_CHARS: usize = 256;
const MAX_PATH_CHARS: usize = 1024;

/// Returns `true` when `id` is a valid non-empty identifier (`[a-zA-Z0-9._-]`, `<= 64` chars).
#[must_use]
pub fn is_valid_panel_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_PANEL_ID_CHARS
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_valid_item_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_ITEM_ID_CHARS
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

fn opt_single_line(raw: Option<&str>, max_chars: usize) -> Option<String> {
    raw.map(|s| sanitize_single_line(s, max_chars))
        .filter(|s| !s.is_empty())
}

fn invalid_block(field: &str, reason: impl Into<String>) -> PanelValidationError {
    PanelValidationError::InvalidBlock {
        field: field.to_owned(),
        reason: reason.into(),
    }
}

/// Validates, bounds, and sanitizes an untrusted [`PanelSpec`] into a canonical persisted form.
///
/// # Errors
/// Returns [`PanelValidationError`] when identifiers, required fields, or block bounds are invalid.
pub fn normalize_panel_spec(raw: PanelSpec) -> Result<PanelSpec, PanelValidationError> {
    let panel_id = raw.panel_id.trim().to_owned();
    if !is_valid_panel_id(&panel_id) {
        return Err(PanelValidationError::InvalidPanelId);
    }
    let title = sanitize_single_line(&raw.title, MAX_PANEL_TITLE_CHARS);
    if title.is_empty() {
        return Err(PanelValidationError::EmptyTitle);
    }
    let subtitle = opt_single_line(raw.subtitle.as_deref(), MAX_PANEL_SUBTITLE_CHARS);
    let live_binding = raw
        .live_binding
        .as_ref()
        .map(normalize_live_binding)
        .transpose()?;
    if raw.blocks.is_empty() && live_binding.is_none() {
        return Err(PanelValidationError::EmptyPanel);
    }
    if raw.blocks.len() > MAX_BLOCKS_PER_PANEL {
        return Err(PanelValidationError::TooManyBlocks);
    }

    let mut seen_checklist_ids = HashSet::new();
    let mut seen_action_ids = HashSet::new();
    let mut blocks = Vec::with_capacity(raw.blocks.len());
    for block in raw.blocks {
        blocks.push(normalize_block(
            block,
            &mut seen_checklist_ids,
            &mut seen_action_ids,
        )?);
    }

    Ok(PanelSpec {
        panel_id,
        title,
        subtitle,
        icon: raw.icon,
        placement: raw.placement,
        sort_order: raw.sort_order.clamp(-1000, 1000),
        live_binding,
        blocks,
    })
}

fn normalize_live_binding(
    raw: &PanelLiveBinding,
) -> Result<PanelLiveBinding, PanelValidationError> {
    if raw.cwd.as_deref().is_some_and(|s| s.contains('\0')) {
        return Err(invalid_block(
            "live_binding.cwd",
            "path must not contain NUL bytes",
        ));
    }
    let cwd = opt_single_line(raw.cwd.as_deref(), MAX_PATH_CHARS);
    if let Some(ref path_str) = cwd {
        let has_parent_dir = Path::new(path_str)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
            || path_str.split(['/', '\\']).any(|seg| seg == "..");
        if has_parent_dir {
            return Err(invalid_block(
                "live_binding.cwd",
                "path must not contain parent-directory traversal (`..`)",
            ));
        }
    }
    Ok(PanelLiveBinding {
        source: raw.source,
        refresh_secs: raw
            .refresh_secs
            .map(|s| s.clamp(MIN_LIVE_REFRESH_SECS, MAX_LIVE_REFRESH_SECS)),
        cwd,
    })
}

fn normalize_block(
    block: PanelBlock,
    seen_checklist_ids: &mut HashSet<String>,
    seen_action_ids: &mut HashSet<String>,
) -> Result<PanelBlock, PanelValidationError> {
    match block {
        PanelBlock::Metrics { title, items } => normalize_metrics(title.as_deref(), items),
        PanelBlock::KeyValues { title, items } => normalize_key_values(title.as_deref(), items),
        PanelBlock::Table {
            title,
            columns,
            rows,
        } => normalize_table(title.as_deref(), columns, rows),
        PanelBlock::Checklist {
            id,
            title,
            notify_on_toggle,
            items,
        } => normalize_checklist(
            &id,
            title.as_deref(),
            notify_on_toggle,
            items,
            seen_checklist_ids,
        ),
        PanelBlock::Text { title, body, tone } => normalize_text(title.as_deref(), &body, tone),
        PanelBlock::Code {
            title,
            language,
            content,
            file_path,
        } => normalize_code(
            title.as_deref(),
            language.as_deref(),
            &content,
            file_path.as_deref(),
        ),
        PanelBlock::Mermaid { title, diagram } => normalize_mermaid(title.as_deref(), &diagram),
        PanelBlock::Actions { title, items } => {
            normalize_actions(title.as_deref(), items, seen_action_ids)
        }
    }
}

fn normalize_metrics(
    title: Option<&str>,
    items: Vec<PanelMetric>,
) -> Result<PanelBlock, PanelValidationError> {
    if items.is_empty() || items.len() > MAX_ITEMS_PER_BLOCK {
        return Err(invalid_block(
            "metrics.items",
            format!("must contain 1..={MAX_ITEMS_PER_BLOCK} items"),
        ));
    }
    let mut normalized = Vec::with_capacity(items.len());
    for item in items {
        let label = sanitize_single_line(&item.label, MAX_LABEL_CHARS);
        let value = sanitize_single_line(&item.value, MAX_VALUE_CHARS);
        if label.is_empty() || value.is_empty() {
            return Err(invalid_block(
                "metrics.items",
                "metric label and value must be non-empty",
            ));
        }
        let sparkline = item
            .sparkline
            .into_iter()
            .filter(|v| v.is_finite())
            .take(MAX_SPARKLINE_POINTS)
            .collect();
        normalized.push(PanelMetric {
            label,
            value,
            delta: opt_single_line(item.delta.as_deref(), MAX_DELTA_CHARS),
            tone: item.tone,
            sparkline,
        });
    }
    Ok(PanelBlock::Metrics {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        items: normalized,
    })
}

fn normalize_key_values(
    title: Option<&str>,
    items: Vec<PanelKeyValue>,
) -> Result<PanelBlock, PanelValidationError> {
    if items.is_empty() || items.len() > MAX_ITEMS_PER_BLOCK {
        return Err(invalid_block(
            "key_values.items",
            format!("must contain 1..={MAX_ITEMS_PER_BLOCK} items"),
        ));
    }
    let mut normalized = Vec::with_capacity(items.len());
    for item in items {
        let key = sanitize_single_line(&item.key, MAX_LABEL_CHARS);
        let value = sanitize_single_line(&item.value, MAX_VALUE_CHARS);
        if key.is_empty() {
            return Err(invalid_block("key_values.items", "key must be non-empty"));
        }
        normalized.push(PanelKeyValue {
            key,
            value,
            tone: item.tone,
            copyable: item.copyable,
            progress_pct: item.progress_pct.map(|p| p.min(100)),
        });
    }
    Ok(PanelBlock::KeyValues {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        items: normalized,
    })
}

fn normalize_table(
    title: Option<&str>,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
) -> Result<PanelBlock, PanelValidationError> {
    if columns.is_empty() || columns.len() > MAX_TABLE_COLUMNS {
        return Err(invalid_block(
            "table.columns",
            format!("must contain 1..={MAX_TABLE_COLUMNS} columns"),
        ));
    }
    if rows.len() > MAX_ITEMS_PER_BLOCK {
        return Err(invalid_block(
            "table.rows",
            format!("maximum is {MAX_ITEMS_PER_BLOCK} rows"),
        ));
    }
    let col_count = columns.len();
    let norm_cols: Vec<String> = columns
        .into_iter()
        .map(|c| sanitize_single_line(&c, MAX_LABEL_CHARS))
        .collect();
    if norm_cols.iter().any(String::is_empty) {
        return Err(invalid_block(
            "table.columns",
            "column headers must be non-empty",
        ));
    }
    let norm_rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|row| {
            let mut cells: Vec<String> = row
                .into_iter()
                .take(col_count)
                .map(|cell| sanitize_single_line(&cell, MAX_CELL_CHARS))
                .collect();
            cells.resize_with(col_count, String::new);
            cells
        })
        .collect();
    Ok(PanelBlock::Table {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        columns: norm_cols,
        rows: norm_rows,
    })
}

fn normalize_checklist(
    id: &str,
    title: Option<&str>,
    notify_on_toggle: bool,
    items: Vec<PanelChecklistItem>,
    seen_checklist_ids: &mut HashSet<String>,
) -> Result<PanelBlock, PanelValidationError> {
    let cid = id.trim().to_owned();
    if !is_valid_item_id(&cid) || !seen_checklist_ids.insert(cid.clone()) {
        return Err(invalid_block(
            "checklist.id",
            "must be a unique ASCII identifier",
        ));
    }
    if items.is_empty() || items.len() > MAX_ITEMS_PER_BLOCK {
        return Err(invalid_block(
            "checklist.items",
            format!("must contain 1..={MAX_ITEMS_PER_BLOCK} items"),
        ));
    }
    let mut seen_items = HashSet::new();
    let mut normalized = Vec::with_capacity(items.len());
    for item in items {
        let item_id = item.id.trim().to_owned();
        if !is_valid_item_id(&item_id) || !seen_items.insert(item_id.clone()) {
            return Err(invalid_block(
                "checklist.items.id",
                "each item must have a unique ASCII identifier",
            ));
        }
        let label = sanitize_single_line(&item.label, MAX_LABEL_CHARS);
        if label.is_empty() {
            return Err(invalid_block(
                "checklist.items.label",
                "label must be non-empty",
            ));
        }
        normalized.push(PanelChecklistItem {
            id: item_id,
            label,
            detail: opt_single_line(item.detail.as_deref(), MAX_PANEL_SUBTITLE_CHARS),
            checked: item.checked,
            tone: item.tone,
        });
    }
    Ok(PanelBlock::Checklist {
        id: cid,
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        notify_on_toggle,
        items: normalized,
    })
}

fn normalize_text(
    title: Option<&str>,
    body: &str,
    tone: super::PanelTone,
) -> Result<PanelBlock, PanelValidationError> {
    let clean = sanitize_multiline(body, MAX_TEXT_CHARS);
    if clean.is_empty() {
        return Err(invalid_block("text.body", "body must be non-empty"));
    }
    Ok(PanelBlock::Text {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        body: clean,
        tone,
    })
}

fn normalize_code(
    title: Option<&str>,
    language: Option<&str>,
    content: &str,
    file_path: Option<&str>,
) -> Result<PanelBlock, PanelValidationError> {
    let clean = sanitize_multiline(content, MAX_CODE_CHARS);
    if clean.is_empty() {
        return Err(invalid_block("code.content", "content must be non-empty"));
    }
    let lang = opt_single_line(language, 32).filter(|s| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'#' | b'-' | b'_' | b'.'))
    });
    Ok(PanelBlock::Code {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        language: lang,
        content: clean,
        file_path: opt_single_line(file_path, MAX_PATH_CHARS),
    })
}

fn normalize_mermaid(
    title: Option<&str>,
    diagram: &str,
) -> Result<PanelBlock, PanelValidationError> {
    let clean = sanitize_multiline(diagram, MAX_TEXT_CHARS);
    if clean.is_empty() {
        return Err(invalid_block(
            "mermaid.diagram",
            "diagram must be non-empty",
        ));
    }
    Ok(PanelBlock::Mermaid {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        diagram: clean,
    })
}

fn normalize_actions(
    title: Option<&str>,
    items: Vec<PanelAction>,
    seen_action_ids: &mut HashSet<String>,
) -> Result<PanelBlock, PanelValidationError> {
    if items.is_empty() || items.len() > MAX_ITEMS_PER_BLOCK {
        return Err(invalid_block(
            "actions.items",
            format!("must contain 1..={MAX_ITEMS_PER_BLOCK} items"),
        ));
    }
    let mut normalized = Vec::with_capacity(items.len());
    for action in items {
        normalized.push(normalize_single_action(action, seen_action_ids)?);
    }
    Ok(PanelBlock::Actions {
        title: opt_single_line(title, MAX_PANEL_TITLE_CHARS),
        items: normalized,
    })
}

fn normalize_single_action(
    action: PanelAction,
    seen_action_ids: &mut HashSet<String>,
) -> Result<PanelAction, PanelValidationError> {
    let aid = action.id.trim().to_owned();
    if !is_valid_item_id(&aid) || !seen_action_ids.insert(aid.clone()) {
        return Err(invalid_block(
            "actions.items.id",
            "each action must have a unique ASCII identifier",
        ));
    }
    let label = sanitize_single_line(&action.label, MAX_LABEL_CHARS);
    if label.is_empty() {
        return Err(invalid_block(
            "actions.items.label",
            "action label must be non-empty",
        ));
    }
    let suggest_command = action
        .suggest_command
        .as_deref()
        .and_then(sanitize_terminal_command);
    let mut options = Vec::new();
    if action.kind == PanelActionKind::Pick {
        if action.options.is_empty() || action.options.len() > MAX_ITEMS_PER_BLOCK {
            return Err(invalid_block(
                "actions.items.options",
                format!("pick action must contain 1..={MAX_ITEMS_PER_BLOCK} options"),
            ));
        }
        for opt in action.options {
            let value = sanitize_single_line(&opt.value, MAX_VALUE_CHARS);
            let opt_label = sanitize_single_line(&opt.label, MAX_LABEL_CHARS);
            if value.is_empty() || opt_label.is_empty() {
                return Err(invalid_block(
                    "actions.items.options",
                    "pick option value and label must be non-empty",
                ));
            }
            options.push(PanelSelectOption {
                value,
                label: opt_label,
            });
        }
    }
    Ok(PanelAction {
        id: aid,
        label,
        kind: action.kind,
        tone: action.tone,
        placeholder: opt_single_line(action.placeholder.as_deref(), MAX_LABEL_CHARS),
        default_value: opt_single_line(action.default_value.as_deref(), MAX_VALUE_CHARS),
        submit_label: opt_single_line(action.submit_label.as_deref(), 48),
        confirm_prompt: opt_single_line(action.confirm_prompt.as_deref(), MAX_PANEL_SUBTITLE_CHARS),
        suggest_command,
        options,
    })
}
