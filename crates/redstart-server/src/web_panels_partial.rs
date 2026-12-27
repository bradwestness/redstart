//! Server-rendered Maud/HTMX partial for Dynamic Agent Panels in the Web UI Workspace Deck.
//!
//! All HTML escaping, Lucide SVG icons, pure-Rust SVG sparklines, and sanitized Mermaid SVGs are
//! produced on the server so the Web client stays thin and XSS-free.

use std::fmt::Write as _;

use maud::{Html, html};
use redstart_protocol::dynamic_panel::{
    PanelAction, PanelActionKind, PanelBlock, PanelIcon, PanelKeyValue, PanelMetric, PanelTone,
    SessionPanelRecord, normalize_sparkline_points,
};

use crate::render_svg::render_svg_cached_with_width;
use crate::web::{ICON_X, lucide};

const ICON_LAYOUT_GRID: &str = r#"<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>"#;
const ICON_ACTIVITY: &str = r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#;
const ICON_CHECK_SQUARE: &str = r#"<path d="m9 11 3 3L22 4"/><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/>"#;
const ICON_TABLE: &str = r#"<path d="M12 3v18"/><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/><path d="M3 15h18"/>"#;
const ICON_CODE: &str =
    r#"<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>"#;
const ICON_TERMINAL: &str =
    r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#;
const ICON_GIT_BRANCH: &str = r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#;
const ICON_CPU: &str = r#"<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/><path d="M15 2v2"/><path d="M15 20v2"/><path d="M2 15h2"/><path d="M2 9h2"/><path d="M20 15h2"/><path d="M20 9h2"/><path d="M9 2v2"/><path d="M9 20v2"/>"#;
const ICON_ALERT_TRIANGLE: &str = r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#;
const ICON_SPARKLES: &str = r#"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>"#;
const ICON_LIST: &str = r#"<line x1="8" x2="21" y1="6" y2="6"/><line x1="8" x2="21" y1="12" y2="12"/><line x1="8" x2="21" y1="18" y2="18"/><line x1="3" x2="3.01" y1="6" y2="6"/><line x1="3" x2="3.01" y1="12" y2="12"/><line x1="3" x2="3.01" y1="18" y2="18"/>"#;
const ICON_FILE_TEXT: &str = r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#;
const ICON_GAUGE: &str = r#"<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>"#;
const ICON_COPY: &str = r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#;
const ICON_EXTERNAL: &str = r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#;

/// Renders the `Panels` inspector tab chip with live badge slot.
#[must_use]
pub(crate) fn render_panels_inspector_tab() -> Html {
    html! {
        button type="button" class="rs-chip rs-panels-tab-btn" id="rs-inspector-tab-panels" data-tab="panels" title="Agent-authored dynamic workspace panels" {
            span { "Panels" }
            span class="rs-tab-badge" id="rs-panels-tab-badge" hidden {}
        }
    }
}

/// Renders the initial hidden `Panels` inspector body container with `hx-sync="this:replace"`.
#[must_use]
pub(crate) fn render_panels_inspector_body() -> Html {
    html! {
        div class="rs-inspector-panel" id="rs-inspector-panel-panels" data-panel="panels" hx-sync="this:replace" hidden {
            div class="rs-muted" { "Loading panels…" }
        }
    }
}

const fn icon_svg_path(icon: PanelIcon) -> &'static str {
    match icon {
        PanelIcon::LayoutGrid => ICON_LAYOUT_GRID,
        PanelIcon::Activity => ICON_ACTIVITY,
        PanelIcon::CheckSquare => ICON_CHECK_SQUARE,
        PanelIcon::Table => ICON_TABLE,
        PanelIcon::Code => ICON_CODE,
        PanelIcon::Terminal => ICON_TERMINAL,
        PanelIcon::GitBranch => ICON_GIT_BRANCH,
        PanelIcon::Cpu => ICON_CPU,
        PanelIcon::AlertTriangle => ICON_ALERT_TRIANGLE,
        PanelIcon::Sparkles => ICON_SPARKLES,
        PanelIcon::List => ICON_LIST,
        PanelIcon::FileText => ICON_FILE_TEXT,
        PanelIcon::Gauge => ICON_GAUGE,
    }
}

const fn tone_class(tone: PanelTone) -> &'static str {
    match tone {
        PanelTone::Neutral => "rs-tone-neutral",
        PanelTone::Info => "rs-tone-info",
        PanelTone::Ok => "rs-tone-ok",
        PanelTone::Warn => "rs-tone-warn",
        PanelTone::Error => "rs-tone-error",
    }
}

/// Renders the full Panels Deck partial for a session.
#[must_use]
pub fn render_panels_deck(session_id: &str, panels: &[SessionPanelRecord], dark: bool) -> Html {
    let min_refresh = panels
        .iter()
        .filter_map(|p| p.live_binding.as_ref().and_then(|b| b.refresh_secs))
        .min();

    html! {
        div class="rs-panels-deck"
            data-panels-session-id=(session_id)
            data-panels-count=(panels.len())
            data-panels-refresh-secs=[min_refresh] {
            @if panels.is_empty() {
                div class="rs-panels-empty" {
                    div class="rs-panels-empty-icon" { (lucide(ICON_LAYOUT_GRID, 24)) }
                    strong { "No dynamic panels yet" }
                    p class="rs-muted" {
                        "Agents can pin live dashboards, checklists, tables, Mermaid diagrams, and interactive controls here."
                    }
                }
            } @else {
                @for panel in panels {
                    (render_panel_card(panel, dark))
                }
            }
        }
    }
}

fn render_panel_card(panel: &SessionPanelRecord, dark: bool) -> Html {
    let refresh_secs = panel.live_binding.as_ref().and_then(|b| b.refresh_secs);
    html! {
        article class="rs-panel-card"
            data-panel-id=(panel.panel_id)
            data-panel-title=(panel.title)
            data-panel-icon=(panel.icon.as_str())
            data-panel-live=(if panel.live_binding.is_some() { "true" } else { "false" })
            data-panel-rev=(panel.revision)
            data-panel-placement=(panel.placement.as_str()) {
            header class="rs-panel-card-hdr" {
                div class="rs-panel-card-title-wrap" {
                    span class="rs-panel-card-icon" { (lucide(icon_svg_path(panel.icon), 15)) }
                    div class="rs-panel-card-heading" {
                        div class="rs-panel-card-title-row" {
                            strong class="rs-panel-card-title" { (panel.title) }
                            @if let Some(binding) = panel.live_binding.as_ref() {
                                span class="rs-panel-live-pill rs-mono" {
                                    "LIVE"
                                    @if let Some(secs) = refresh_secs {
                                        " · " (secs) "s"
                                    }
                                    " · " (binding.source.as_str())
                                }
                            }
                        }
                        @if let Some(sub) = panel.subtitle.as_deref() {
                            div class="rs-panel-card-sub rs-muted" { (sub) }
                        }
                    }
                }
                button type="button"
                    class="rs-icon-btn rs-panel-dismiss-btn"
                    data-panel-dismiss=(panel.panel_id)
                    title="Dismiss panel"
                    aria-label=(format!("Dismiss panel {}", panel.title)) {
                    (lucide(ICON_X, 14))
                }
            }

            @if let Some(err) = panel.live_error.as_deref() {
                div class="rs-panel-callout rs-tone-warn" {
                    "Live source note: " (err)
                }
            }

            div class="rs-panel-blocks" {
                @for block in &panel.live_blocks {
                    (render_panel_block(&panel.panel_id, block, dark))
                }
                @for block in &panel.blocks {
                    (render_panel_block(&panel.panel_id, block, dark))
                }
            }
        }
    }
}

fn render_block_title(title: Option<&str>) -> Html {
    html! {
        @if let Some(t) = title {
            div class="rs-panel-block-title" { (t) }
        }
    }
}

fn render_panel_block(panel_id: &str, block: &PanelBlock, dark: bool) -> Html {
    match block {
        PanelBlock::Metrics { title, items } => render_metrics_block(title.as_deref(), items),
        PanelBlock::KeyValues { title, items } => render_kv_block(title.as_deref(), items),
        PanelBlock::Table {
            title,
            columns,
            rows,
        } => render_table_block(title.as_deref(), columns, rows),
        PanelBlock::Checklist {
            id, title, items, ..
        } => render_checklist_block(panel_id, id, title.as_deref(), items),
        PanelBlock::Text { title, body, tone } => html! {
            section class="rs-panel-block" {
                (render_block_title(title.as_deref()))
                div class=(format!("rs-panel-callout {}", tone_class(*tone))) { (body) }
            }
        },
        PanelBlock::Code {
            title,
            language,
            content,
            file_path,
        } => render_code_block(
            title.as_deref(),
            language.as_deref(),
            content,
            file_path.as_deref(),
        ),
        PanelBlock::Mermaid { title, diagram } => {
            render_mermaid_block(title.as_deref(), diagram, dark)
        }
        PanelBlock::Actions { title, items } => {
            render_actions_block(panel_id, title.as_deref(), items)
        }
    }
}

fn render_sparkline_svg(values: &[f64]) -> Html {
    let pts = normalize_sparkline_points(values);
    if pts.len() < 2 {
        return html! {};
    }
    let width = 88.0;
    let height = 22.0;
    let pad = 2.0;
    let mut coords = String::new();
    for (idx, pt) in pts.iter().enumerate() {
        if idx > 0 {
            coords.push(' ');
        }
        let x = pad + pt.x * (width - 2.0 * pad);
        let y = (height - pad) - pt.y * (height - 2.0 * pad);
        let _ = write!(coords, "{x:.1},{y:.1}");
    }
    html! {
        svg class="rs-panel-sparkline"
            viewBox="0 0 88 22"
            width="88"
            height="22"
            aria-hidden="true" {
            polyline fill="none"
                stroke="currentColor"
                stroke-width="1.75"
                stroke-linecap="round"
                stroke-linejoin="round"
                points=(coords) {}
        }
    }
}

fn render_metrics_block(title: Option<&str>, items: &[PanelMetric]) -> Html {
    html! {
        section class="rs-panel-block" {
            (render_block_title(title))
            div class="rs-panel-metrics-grid" {
                @for m in items {
                    div class=(format!("rs-panel-metric {}", tone_class(m.tone))) {
                        div class="rs-panel-metric-label" { (m.label) }
                        div class="rs-panel-metric-val rs-mono" { (m.value) }
                        @if let Some(delta) = m.delta.as_deref() {
                            div class="rs-panel-metric-delta rs-mono" { (delta) }
                        }
                        @if m.sparkline.len() >= 2 {
                            (render_sparkline_svg(&m.sparkline))
                        }
                    }
                }
            }
        }
    }
}

fn render_kv_block(title: Option<&str>, items: &[PanelKeyValue]) -> Html {
    html! {
        section class="rs-panel-block" {
            (render_block_title(title))
            div class="rs-panel-kv-list" {
                @for kv in items {
                    div class=(format!("rs-panel-kv-row {}", tone_class(kv.tone))) {
                        div class="rs-panel-kv-top" {
                            span class="rs-panel-kv-key" { (kv.key) }
                            div class="rs-panel-kv-val-wrap" {
                                span class="rs-panel-kv-val rs-mono" { (kv.value) }
                                @if kv.copyable {
                                    button type="button"
                                        class="rs-icon-btn rs-panel-copy-btn"
                                        data-panel-copy=(kv.value)
                                        title="Copy value"
                                        aria-label=(format!("Copy {}", kv.key)) {
                                        (lucide(ICON_COPY, 12))
                                    }
                                }
                            }
                        }
                        @if let Some(pct) = kv.progress_pct {
                            div class="rs-panel-progress" role="progressbar" aria-valuenow=(pct) aria-valuemin="0" aria-valuemax="100" {
                                div class="rs-panel-progress-fill" style=(format!("width:{}%", pct.min(100))) {}
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_table_block(title: Option<&str>, columns: &[String], rows: &[Vec<String>]) -> Html {
    html! {
        section class="rs-panel-block" {
            (render_block_title(title))
            div class="rs-panel-table-wrap" {
                table class="rs-panel-table" {
                    thead {
                        tr {
                            @for col in columns {
                                th { (col) }
                            }
                        }
                    }
                    tbody {
                        @if rows.is_empty() {
                            tr {
                                td colspan=(columns.len().max(1)) class="rs-muted" { "No rows" }
                            }
                        } @else {
                            @for row in rows {
                                tr {
                                    @for cell in row {
                                        td { (cell) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_checklist_block(
    panel_id: &str,
    checklist_id: &str,
    title: Option<&str>,
    items: &[redstart_protocol::dynamic_panel::PanelChecklistItem],
) -> Html {
    html! {
        section class="rs-panel-block" {
            (render_block_title(title))
            div class="rs-panel-checklist" {
                @for item in items {
                    label class=(format!("rs-panel-check-item {} {}", tone_class(item.tone), if item.checked { "is-checked" } else { "" })) {
                        input type="checkbox"
                            class="rs-panel-check-input"
                            checked[item.checked]
                            data-panel-id=(panel_id)
                            data-panel-checklist=(checklist_id)
                            data-panel-item=(item.id);
                        span class="rs-panel-check-text" {
                            span class="rs-panel-check-label" { (item.label) }
                            @if let Some(detail) = item.detail.as_deref() {
                                span class="rs-panel-check-detail rs-muted" { (detail) }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_code_block(
    title: Option<&str>,
    language: Option<&str>,
    content: &str,
    file_path: Option<&str>,
) -> Html {
    html! {
        section class="rs-panel-block" {
            div class="rs-panel-code-hdr" {
                div class="rs-panel-code-meta" {
                    @if let Some(t) = title {
                        span class="rs-panel-block-title" { (t) }
                    }
                    @if let Some(lang) = language {
                        span class="rs-panel-lang-pill rs-mono" { (lang) }
                    }
                }
                div class="rs-panel-code-btns" {
                    @if let Some(path) = file_path {
                        button type="button"
                            class="rs-mini-btn outline secondary"
                            data-panel-open-file=(path)
                            title=(format!("Open {path}")) {
                            (lucide(ICON_EXTERNAL, 12))
                            span { "Open" }
                        }
                    }
                    button type="button"
                        class="rs-icon-btn rs-panel-copy-btn"
                        data-panel-copy=(content)
                        title="Copy snippet"
                        aria-label="Copy snippet" {
                        (lucide(ICON_COPY, 12))
                    }
                }
            }
            pre class="rs-panel-code rs-mono" { code { (content) } }
        }
    }
}

fn render_mermaid_block(title: Option<&str>, diagram: &str, dark: bool) -> Html {
    let rendered = render_svg_cached_with_width("mermaid", diagram, dark, Some(360));
    html! {
        section class="rs-panel-block" {
            (render_block_title(title))
            @if let Some(svg) = rendered {
                // XSS-SAFETY: `svg` is produced by the server's sanitized Mermaid SVG renderer.
                div class="rs-panel-mermaid-svg" { (Html::from_already_escaped(svg.as_ref().to_owned())) }
            } @else {
                pre class="rs-panel-code rs-mono" { code { (diagram) } }
            }
        }
    }
}

fn render_actions_block(panel_id: &str, title: Option<&str>, items: &[PanelAction]) -> Html {
    html! {
        section class="rs-panel-block" {
            (render_block_title(title))
            div class="rs-panel-actions" {
                @for act in items {
                    @match act.kind {
                        PanelActionKind::Button => {
                            button type="button"
                                class=(format!("rs-sm-btn rs-panel-action-btn {}", tone_class(act.tone)))
                                data-panel-id=(panel_id)
                                data-panel-action-id=(act.id)
                                data-panel-confirm=[act.confirm_prompt.as_deref()] {
                                @if act.suggest_command.is_some() {
                                    (lucide(ICON_TERMINAL, 12))
                                }
                                span { (act.label) }
                            }
                        }
                        PanelActionKind::Input => {
                            @let default_val = act.default_value.as_deref().unwrap_or("");
                            form class="rs-panel-input-form"
                                data-panel-id=(panel_id)
                                data-panel-action-id=(act.id)
                                data-panel-confirm=[act.confirm_prompt.as_deref()] {
                                label class="rs-panel-action-lbl" { (act.label) }
                                div class="rs-panel-input-row" {
                                    input type="text"
                                        class="rs-panel-text-input"
                                        value=(default_val)
                                        placeholder=(act.placeholder.as_deref().unwrap_or("Enter value…"));
                                    button type="submit"
                                        class="rs-sm-btn rs-btn-accent"
                                        disabled[default_val.trim().is_empty()] {
                                        (act.submit_label.as_deref().unwrap_or("Submit"))
                                    }
                                }
                            }
                        }
                        PanelActionKind::Pick => {
                            div class="rs-panel-pick-group" {
                                div class="rs-panel-action-lbl" { (act.label) }
                                div class="rs-chips rs-panel-pick-chips" {
                                    @for opt in &act.options {
                                        button type="button"
                                            class="rs-chip rs-panel-pick-btn"
                                            data-panel-id=(panel_id)
                                            data-panel-action-id=(act.id)
                                            data-panel-pick-value=(opt.value)
                                            data-panel-confirm=[act.confirm_prompt.as_deref()] {
                                            (opt.label)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
