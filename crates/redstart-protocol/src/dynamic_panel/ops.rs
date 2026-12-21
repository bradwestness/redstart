//! Pure operations on [`PanelSpec`] shared across server, core (`UniFFI`), Web UI, and Android:
//! sparkline normalization, checklist mutation, action lookup, prompt formatting, and text hygiene.

use super::{
    MAX_ACTION_VALUE_CHARS, MAX_PANEL_TITLE_CHARS, MAX_SPARKLINE_POINTS, NormalizedSparklinePoint,
    PanelAction, PanelBlock, PanelSpec,
};

/// Normalizes raw finite sparkline values into `[0.0, 1.0]` coordinates (`y=1.0` = max, `y=0.0` = min).
///
/// Constant series are placed horizontally along `y = 0.5`; empty or single-point series return
/// an empty vec (too few points for a line segment).
#[must_use]
pub fn normalize_sparkline_points(values: &[f64]) -> Vec<NormalizedSparklinePoint> {
    let finite: Vec<f64> = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .take(MAX_SPARKLINE_POINTS)
        .collect();
    if finite.len() < 2 {
        return Vec::new();
    }
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in &finite {
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    let span = max_v - min_v;
    let denom_x = u32::try_from(finite.len() - 1).map_or(1.0, f64::from);
    finite
        .iter()
        .enumerate()
        .map(|(idx, &v)| {
            let x = u32::try_from(idx).map_or(0.0, f64::from) / denom_x;
            let y = if span.abs() <= f64::EPSILON {
                0.5
            } else {
                ((v - min_v) / span).clamp(0.0, 1.0)
            };
            NormalizedSparklinePoint { x, y }
        })
        .collect()
}

/// Toggles a checklist item inside `spec`, returning `(item_label, notify_on_toggle)` if found.
pub fn toggle_checklist_item_in_spec(
    spec: &mut PanelSpec,
    checklist_id: &str,
    item_id: &str,
    checked: bool,
) -> Option<(String, bool)> {
    for block in &mut spec.blocks {
        if let PanelBlock::Checklist {
            id,
            notify_on_toggle,
            items,
            ..
        } = block
            && id == checklist_id
            && let Some(item) = items.iter_mut().find(|entry| entry.id == item_id)
        {
            item.checked = checked;
            return Some((item.label.clone(), *notify_on_toggle));
        }
    }
    None
}

/// Looks up a declared [`PanelAction`] by `action_id` inside `spec`.
#[must_use]
pub fn find_action_in_spec<'a>(spec: &'a PanelSpec, action_id: &str) -> Option<&'a PanelAction> {
    for block in &spec.blocks {
        if let PanelBlock::Actions { items, .. } = block
            && let Some(action) = items.iter().find(|entry| entry.id == action_id)
        {
            return Some(action);
        }
    }
    None
}

/// Formats a bounded, unambiguous follow-up prompt when the user triggers a panel action.
#[must_use]
pub fn format_panel_action_prompt(
    panel_title: &str,
    panel_id: &str,
    action_id: &str,
    action_label: &str,
    value: Option<&str>,
) -> String {
    let title = sanitize_single_line(panel_title, MAX_PANEL_TITLE_CHARS);
    let label = sanitize_single_line(action_label, MAX_PANEL_TITLE_CHARS);
    let trimmed_value = value
        .map(|raw| sanitize_multiline(raw, MAX_ACTION_VALUE_CHARS))
        .filter(|s| !s.is_empty());
    match trimmed_value {
        Some(v) => format!(
            "[Panel action: {title} (`{panel_id}`) -> `{action_id}` ({label})]\nSelected/submitted value: {v}"
        ),
        None => {
            format!("[Panel action: {title} (`{panel_id}`) -> `{action_id}` ({label})]")
        }
    }
}

/// Formats a bounded follow-up prompt when a checklist with `notify_on_toggle: true` is toggled.
#[must_use]
pub fn format_checklist_toggle_prompt(
    panel_title: &str,
    panel_id: &str,
    checklist_id: &str,
    item_id: &str,
    item_label: &str,
    checked: bool,
) -> String {
    let title = sanitize_single_line(panel_title, MAX_PANEL_TITLE_CHARS);
    let label = sanitize_single_line(item_label, MAX_PANEL_TITLE_CHARS);
    let state = if checked { "checked" } else { "unchecked" };
    format!(
        "[Panel checklist update: {title} (`{panel_id}`) -> `{checklist_id}` / `{item_id}` ({label}) is now {state}]"
    )
}

pub(crate) fn sanitize_single_line(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter_map(|ch| {
            if matches!(ch, '\n' | '\r' | '\t') || ch.is_whitespace() {
                Some(' ')
            } else if is_bidi_or_control(ch) {
                None
            } else {
                Some(ch)
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

pub(crate) fn sanitize_multiline(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| ch == '\n' || ch == '\t' || !is_bidi_or_control(ch))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

const fn is_bidi_or_control(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
        )
}
