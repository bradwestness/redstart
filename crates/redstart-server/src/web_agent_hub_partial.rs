//! Server-rendered Maud/HTMX dialog and partial for the Visual Session Tree & Live DAG Agent Hub.
//!
//! Renders coordinate-free `AgentHubRailRow` specs into inline SVG rails and strictly uses inline
//! Lucide SVG icons (never raw Unicode glyphs or emoji).

use std::fmt::Write as _;

use maud::{Html, html};
use redstart_protocol::agent_hub::{
    AgentHubFilter, AgentHubNode, AgentHubNodeKind, AgentHubNodeStatus, AgentHubRailNodeKind,
    AgentHubRailRow, AgentHubRailTrackKind, AgentHubSnapshot, agent_display_label,
    format_telemetry_compact,
};

use crate::git_rail_layout::rail_color_at;
use crate::web::{ICON_X, lucide};

pub(crate) const ICON_AGENT_HUB: &str = r#"<circle cx="12" cy="12" r="3"/><circle cx="5" cy="6" r="2"/><circle cx="19" cy="6" r="2"/><circle cx="5" cy="18" r="2"/><circle cx="19" cy="18" r="2"/><line x1="9.8" y1="10.1" x2="6.6" y2="7.3"/><line x1="14.2" y1="10.1" x2="17.4" y2="7.3"/><line x1="9.8" y1="13.9" x2="6.6" y2="16.7"/><line x1="14.2" y1="13.9" x2="17.4" y2="16.7"/>"#;
const ICON_GIT_BRANCH: &str = r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#;
const ICON_BOT: &str = r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#;
const ICON_LAYERS: &str = r#"<path d="m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/>"#;
const ICON_REFRESH: &str = r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#;
const ICON_ARROW_RIGHT: &str = r#"<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>"#;
const ICON_SEND: &str = r#"<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/><path d="M6 12h16"/>"#;
const ICON_ZAP: &str = r#"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>"#;
const ICON_UNDO: &str = r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"/>"#;
const ICON_SQUARE: &str = r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#;
const ICON_ACTIVITY: &str = r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#;

/// Renders the compact topbar Agent Hub trigger pill (`Alt+A`) with live active count badge.
#[must_use]
pub(crate) fn render_agent_hub_topbar_btn() -> Html {
    html! {
        button type="button" class="rs-icon-btn rs-agent-hub-btn" id="rs-agent-hub-btn" title="Agent Hub: live sessions, forks & background tasks (Alt+A)" aria-label="Open Agent Hub" aria-haspopup="dialog" {
            (lucide(ICON_AGENT_HUB, 16))
            span id="rs-agent-hub-badge" class="rs-inbox-badge" hidden {}
        }
    }
}

/// Renders the `<dialog id="rs-agent-hub-dialog">` shell mounted in `web.rs`.
#[must_use]
pub(crate) fn render_agent_hub_dialog() -> Html {
    html! {
        dialog id="rs-agent-hub-dialog" class="rs-modal rs-agent-hub-dialog" aria-label="Agent Hub" {
            article class="rs-agent-hub-card" {
                header class="rs-agent-hub-hdr" {
                    div class="rs-agent-hub-title-wrap" {
                        span class="rs-agent-hub-hdr-icon" { (lucide(ICON_AGENT_HUB, 16)) }
                        strong { "Agent Hub" }
                        span class="rs-kbd-hint rs-mono" { "Alt+A" }
                    }
                    div class="rs-agent-hub-hdr-actions" {
                        button type="button" class="rs-icon-btn" id="rs-agent-hub-refresh-btn" title="Refresh active sessions, forks, and tasks" aria-label="Refresh Agent Hub" {
                            (lucide(ICON_REFRESH, 15))
                        }
                        button type="button" class="rs-icon-btn" id="rs-agent-hub-close-btn" title="Close Agent Hub" aria-label="Close Agent Hub" {
                            (lucide(ICON_X, 16))
                        }
                    }
                }
                div class="rs-agent-hub-feedback" id="rs-agent-hub-feedback" hidden {}
                div class="rs-agent-hub-body" id="rs-agent-hub-body" {
                    (render_agent_hub_loading_shimmer())
                }
            }
        }
    }
}

fn render_agent_hub_loading_shimmer() -> Html {
    const ROW_WIDTHS: [(u8, u8); 4] = [(44, 62), (56, 48), (38, 70), (50, 54)];
    html! {
        div class="rs-hub-shimmer" role="status" aria-label="Loading Agent Hub" {
            div class="rs-hub-shimmer-filters" {
                span class="rs-shimmer-pill" style="width:4.4rem;" {}
                span class="rs-shimmer-pill" style="width:4.8rem;" {}
                span class="rs-shimmer-pill" style="width:4.2rem;" {}
                span class="rs-shimmer-pill" style="width:4.4rem;" {}
            }
            @for (title_w, meta_w) in ROW_WIDTHS {
                div class="rs-hub-shimmer-row" {
                    div class="rs-hub-shimmer-rail" {
                        span class="rs-shimmer-dot" {}
                        span class="rs-hub-shimmer-track" {}
                    }
                    div class="rs-hub-shimmer-body" {
                        div class="rs-hub-shimmer-top" {
                            span class="rs-shimmer-pill" style="width:3.6rem;height:1.05rem;" {}
                            span class="rs-shimmer-line" style=(format!("width:{title_w}%;height:0.78rem;")) {}
                            span class="rs-shimmer-pill" style="width:3.8rem;height:1.05rem;margin-left:auto;" {}
                        }
                        span class="rs-shimmer-line" style=(format!("width:{meta_w}%;height:0.64rem;")) {}
                        div class="rs-hub-shimmer-actions" {
                            span class="rs-shimmer-pill" style="width:3.4rem;height:1.2rem;" {}
                            span class="rs-shimmer-pill" style="width:3.2rem;height:1.2rem;" {}
                        }
                    }
                }
            }
        }
    }
}

/// Renders the HTMX partial for `/partials/agent-hub`.
#[must_use]
pub(crate) fn render_agent_hub_partial(
    snapshot: &AgentHubSnapshot,
    active_filter: AgentHubFilter,
    active_scope: &str,
    self_host_id: &str,
    active_session_id: Option<&str>,
) -> Html {
    let counts = snapshot.counts;
    let multi_host = snapshot.host_count > 1;
    let is_all_scope = active_scope == "all";
    html! {
        div class="rs-agent-hub-content"
            data-active-count=(counts.active)
            data-total-count=(counts.total)
            data-host-count=(snapshot.host_count)
            data-reachable-hosts=(snapshot.reachable_hosts)
            data-scope=(active_scope) {
            @if multi_host {
                div class="rs-agent-hub-filters rs-hub-scope-bar" role="tablist" aria-label="Agent Hub host scope" {
                    button type="button"
                        class=(if is_all_scope { "rs-chip rs-hub-scope-chip active" } else { "rs-chip rs-hub-scope-chip" })
                        role="tab" aria-selected=(if is_all_scope { "true" } else { "false" })
                        data-hub-scope="all" {
                        span { "All Hosts" }
                        span class="rs-hub-chip-count rs-mono" { (snapshot.reachable_hosts) "/" (snapshot.host_count) }
                    }
                    button type="button"
                        class=(if is_all_scope { "rs-chip rs-hub-scope-chip" } else { "rs-chip rs-hub-scope-chip active" })
                        role="tab" aria-selected=(if is_all_scope { "false" } else { "true" })
                        data-hub-scope="local" {
                        span { "This Host" }
                    }
                }
            }
            div class="rs-agent-hub-filters" role="tablist" aria-label="Agent Hub filter" {
                (render_filter_chip("all", "All", counts.total, active_filter == AgentHubFilter::All))
                (render_filter_chip("active", "Live", counts.active, active_filter == AgentHubFilter::Active))
                (render_filter_chip("dag", "Tasks", counts.dag_runs, active_filter == AgentHubFilter::Dag))
                (render_filter_chip("forks", "Forks", counts.forks, active_filter == AgentHubFilter::Forks))
            }
            @if snapshot.nodes.is_empty() {
                div class="rs-agent-hub-empty rs-muted" {
                    (lucide(ICON_GIT_BRANCH, 24))
                    p { "No matching sessions, forks, or background tasks yet." }
                }
            } @else {
                div class="rs-agent-hub-tree" role="list" {
                    @for node in &snapshot.nodes {
                        (render_node_row(node, &snapshot.palette, self_host_id, multi_host, active_session_id))
                    }
                }
            }
        }
    }
}

fn render_filter_chip(filter_key: &str, label: &str, count: u32, active: bool) -> Html {
    let cls = if active {
        "rs-chip rs-hub-filter-chip active"
    } else {
        "rs-chip rs-hub-filter-chip"
    };
    html! {
        button type="button" class=(cls) role="tab" aria-selected=(if active { "true" } else { "false" }) data-hub-filter=(filter_key) {
            span { (label) }
            span class="rs-hub-chip-count rs-mono" { (count) }
        }
    }
}

fn render_node_row(
    node: &AgentHubNode,
    palette: &[String],
    self_host_id: &str,
    multi_host: bool,
    active_session_id: Option<&str>,
) -> Html {
    let is_self_host = node
        .host_id
        .as_deref()
        .is_none_or(|h| h.is_empty() || h == self_host_id);
    let is_current = is_self_host
        && active_session_id.is_some_and(|cur| node.session_id.as_deref() == Some(cur));
    let host_label = node
        .host_name
        .as_deref()
        .or(node.host_id.as_deref())
        .filter(|s| !s.is_empty());
    let row_cls = if is_current {
        "rs-hub-row is-current"
    } else if node.status.is_live() {
        "rs-hub-row is-live"
    } else {
        "rs-hub-row"
    };
    let kind_icon = match node.kind {
        AgentHubNodeKind::Fork | AgentHubNodeKind::Revision => ICON_GIT_BRANCH,
        AgentHubNodeKind::DagRun | AgentHubNodeKind::DagChild => ICON_LAYERS,
        AgentHubNodeKind::Subagent => ICON_ACTIVITY,
        AgentHubNodeKind::Session => ICON_BOT,
    };
    let kind_label = match node.kind {
        AgentHubNodeKind::Session => "Session",
        AgentHubNodeKind::Fork => "Fork",
        AgentHubNodeKind::Revision => "Revision",
        AgentHubNodeKind::Subagent => "Sub-agent",
        AgentHubNodeKind::DagRun => "Task",
        AgentHubNodeKind::DagChild => "Sub-task",
    };
    let status_cls = status_tone_class(node.status);
    let status_label = status_display_label(node.status);
    let tel_text = node.telemetry.as_ref().map(format_telemetry_compact);

    html! {
        div class=(row_cls) role="listitem" data-node-id=(node.node_id) {
            div class="rs-hub-rail-cell" {
                (render_agent_hub_rail_svg(&node.rail, palette))
            }
            div class="rs-hub-main" {
                div class="rs-hub-top" {
                    span class="rs-hub-kind-badge" title=(kind_label) {
                        (lucide(kind_icon, 12))
                        span { (kind_label) }
                    }
                    strong class="rs-hub-title" { (node.title) }
                    span class=(format!("rs-hub-status {status_cls}")) { (status_label) }
                }
                div class="rs-hub-meta rs-muted" {
                    @if let Some(ref agent) = node.agent_id {
                        span title=(agent) { (agent_display_label(agent)) }
                    }
                    @if let Some(ref role) = node.role {
                        span class="rs-hub-role-pill" { (role) }
                    }
                    @if (multi_host || !is_self_host) && let Some(host) = host_label {
                        span class="rs-host-pill rs-mono" { "@" (host) }
                    }
                    @if let Some(ref sub) = node.subtitle {
                        span class="rs-hub-subtitle" { (sub) }
                    }
                }
                @if let Some(ref tel) = tel_text {
                    @if !tel.is_empty() {
                        div class="rs-hub-telemetry rs-mono" { (tel) }
                    }
                }
                (render_node_actions(node, is_self_host))
            }
        }
    }
}

fn render_node_actions(node: &AgentHubNode, is_self_host: bool) -> Html {
    let remote_host_id = (!is_self_host)
        .then_some(node.host_id.as_deref())
        .flatten()
        .unwrap_or("");
    let host_web_url = node.host_web_url.as_deref().unwrap_or("");
    let is_self_flag = if is_self_host { "1" } else { "0" };
    html! {
        div class="rs-hub-actions" {
            @if node.actions.can_jump {
                button type="button" class="rs-hub-act-btn"
                    data-hub-action="jump"
                    data-session-id=(node.session_id.as_deref().unwrap_or(""))
                    data-agent-id=(node.agent_id.as_deref().unwrap_or(""))
                    data-host-id=(remote_host_id)
                    data-host-web-url=(host_web_url)
                    data-is-self=(is_self_flag) {
                    (lucide(ICON_ARROW_RIGHT, 12))
                    span { (if is_self_host { "Jump" } else { "Switch" }) }
                }
            }
            @if node.actions.can_steer {
                button type="button" class="rs-hub-act-btn"
                    data-hub-action="toggle-steer"
                    data-node-id=(node.node_id) {
                    (lucide(ICON_SEND, 12))
                    span { "Steer" }
                }
            }
            @if node.actions.can_fork {
                button type="button" class="rs-hub-act-btn"
                    data-hub-action="fork"
                    data-session-id=(node.session_id.as_deref().unwrap_or(""))
                    data-agent-id=(node.agent_id.as_deref().unwrap_or(""))
                    data-cwd=(node.cwd.as_deref().unwrap_or(""))
                    data-host-id=(remote_host_id)
                    data-host-web-url=(host_web_url)
                    data-is-self=(is_self_flag) {
                    (lucide(ICON_GIT_BRANCH, 12))
                    span { "Fork" }
                }
            }
            @if node.actions.can_wake_dag {
                button type="button" class="rs-hub-act-btn is-accent"
                    data-hub-action="wake-dag"
                    data-run-id=(node.run_id.as_deref().unwrap_or(""))
                    data-host-id=(remote_host_id) {
                    (lucide(ICON_ZAP, 12))
                    span { "Resume Early" }
                }
            }
            @if node.actions.can_rewind_retry {
                button type="button" class="rs-hub-act-btn is-warn"
                    data-hub-action="rewind-retry"
                    data-run-id=(node.run_id.as_deref().unwrap_or(""))
                    data-host-id=(remote_host_id) {
                    (lucide(ICON_UNDO, 12))
                    span { "Rewind & Retry" }
                }
            }
            @if node.actions.can_cancel {
                button type="button" class="rs-hub-act-btn is-danger"
                    data-hub-action="cancel"
                    data-session-id=(node.session_id.as_deref().unwrap_or(""))
                    data-run-id=(node.run_id.as_deref().unwrap_or(""))
                    data-agent-id=(node.agent_id.as_deref().unwrap_or(""))
                    data-host-id=(remote_host_id) {
                    (lucide(ICON_SQUARE, 11))
                    span { "Cancel" }
                }
            }
        }
        @if node.actions.can_steer {
            form class="rs-hub-steer-form"
                data-hub-steer-form=(node.node_id)
                data-session-id=(node.session_id.as_deref().unwrap_or(""))
                data-agent-id=(node.agent_id.as_deref().unwrap_or(""))
                data-cwd=(node.cwd.as_deref().unwrap_or(""))
                data-host-id=(remote_host_id)
                hidden {
                input type="text" class="rs-hub-steer-input" placeholder="Send mid-flight follow-up steer…" maxlength="4000" aria-label="Steer prompt";
                button type="submit" class="rs-hub-act-btn is-accent" {
                    (lucide(ICON_SEND, 12))
                    span { "Send" }
                }
            }
        }
    }
}

/// Renders a coordinate-free [`AgentHubRailRow`] as an inline SVG matching `git_rail_layout.rs`.
#[must_use]
pub(crate) fn render_agent_hub_rail_svg(rail: &AgentHubRailRow, palette: &[String]) -> Html {
    let lane_w: usize = 14;
    let width = (rail.lanes.max(1) * lane_w + 12).max(26);
    let h: usize = 100;
    let cy: usize = 50;
    let x_of = |lane: usize| 10 + lane * lane_w;

    let mut body = String::new();
    for track in &rail.tracks {
        let x1 = x_of(track.from_lane);
        let x2 = x_of(track.to_lane);
        let color = rail_color_at(palette, track.color_idx);
        match track.kind {
            AgentHubRailTrackKind::PassThrough => {
                let _ = write!(
                    body,
                    r#"<line x1="{x1}" y1="0" x2="{x1}" y2="{h}" stroke="{color}" stroke-width="2" stroke-opacity="0.78" vector-effect="non-scaling-stroke"/>"#
                );
            }
            AgentHubRailTrackKind::InStraight => {
                let _ = write!(
                    body,
                    r#"<line x1="{x1}" y1="0" x2="{x2}" y2="{cy}" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
            AgentHubRailTrackKind::InMerge => {
                let _ = write!(
                    body,
                    r#"<path d="M {x1} 0 C {x1} 32.5, {x2} 17.5, {x2} {cy}" fill="none" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
            AgentHubRailTrackKind::OutStraight => {
                let _ = write!(
                    body,
                    r#"<line x1="{x1}" y1="{cy}" x2="{x2}" y2="{h}" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
            AgentHubRailTrackKind::OutFork | AgentHubRailTrackKind::OutJoin => {
                let _ = write!(
                    body,
                    r#"<path d="M {x1} {cy} C {x1} 82.5, {x2} 67.5, {x2} {h}" fill="none" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
                );
            }
        }
    }

    let cx = x_of(rail.node.lane);
    let dot_color = rail_color_at(palette, rail.node.color_idx);
    match rail.node.kind {
        AgentHubRailNodeKind::Root | AgentHubRailNodeKind::Merge => {
            let _ = write!(
                body,
                r#"<circle cx="{cx}" cy="{cy}" r="5" fill="var(--rs-surface)" stroke="{dot_color}" stroke-width="2.5" vector-effect="non-scaling-stroke"/>"#
            );
        }
        AgentHubRailNodeKind::Commit | AgentHubRailNodeKind::Tip => {
            let _ = write!(
                body,
                r#"<circle cx="{cx}" cy="{cy}" r="4.2" fill="{dot_color}"/>"#
            );
        }
    }

    html! {
        svg class="rs-hub-rail-svg" width=(width) viewBox=(format!("0 0 {width} 100")) preserveAspectRatio="none" aria-hidden="true" {
            // XSS-SAFETY: `body` contains only server-formatted agent-hub rail SVG primitives.
            (Html::from_already_escaped(body))
        }
    }
}

const fn status_tone_class(status: AgentHubNodeStatus) -> &'static str {
    match status {
        AgentHubNodeStatus::ActiveTurn | AgentHubNodeStatus::Running => "is-running",
        AgentHubNodeStatus::WaitingChildren
        | AgentHubNodeStatus::Parked
        | AgentHubNodeStatus::Interrupted => "is-warn",
        AgentHubNodeStatus::LiveLocal
        | AgentHubNodeStatus::LiveExternal
        | AgentHubNodeStatus::Completed => "is-ok",
        AgentHubNodeStatus::Failed => "is-error",
        AgentHubNodeStatus::Idle | AgentHubNodeStatus::Cancelled => "is-muted",
    }
}

const fn status_display_label(status: AgentHubNodeStatus) -> &'static str {
    match status {
        AgentHubNodeStatus::ActiveTurn => "Working",
        AgentHubNodeStatus::Running => "Running",
        AgentHubNodeStatus::WaitingChildren => "Waiting on sub-tasks",
        AgentHubNodeStatus::Parked => "Waiting",
        AgentHubNodeStatus::Interrupted => "Interrupted",
        AgentHubNodeStatus::LiveLocal => "Live",
        AgentHubNodeStatus::LiveExternal => "External",
        AgentHubNodeStatus::Idle => "Idle",
        AgentHubNodeStatus::Completed => "Done",
        AgentHubNodeStatus::Failed => "Failed",
        AgentHubNodeStatus::Cancelled => "Cancelled",
    }
}
