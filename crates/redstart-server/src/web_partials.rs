use std::fmt::Write as _;

use chrono::{Local, TimeZone};
use maud::{Markup, PreEscaped, html};

use crate::git_graph::{GitGraphCommit, GitHistoryResponse};
use crate::web::{ICON_ARROW_DOWN, ICON_ARROW_UP, ICON_FOLDER, lucide};
use crate::workspace::{DirectoryListResponse, GitStatusResponse, GpuStats, HostStatsResponse};

const RAIL_COLORS: [&str; 8] = [
    "#f05a28", "#38bdf8", "#4ade80", "#c084fc", "#fbbf24", "#f472b6", "#2dd4bf", "#a3e635",
];

/// Percent-encodes a single URL query component per RFC 3986 unreserved characters.
#[must_use]
pub fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn format_local_date(unix_secs: i64) -> String {
    if unix_secs == 0 {
        return String::new();
    }
    Local
        .timestamp_opt(unix_secs, 0)
        .single()
        .map_or_else(String::new, |dt| dt.format("%Y-%m-%d").to_string())
}

fn mb_to_gb(mb: u64) -> f64 {
    let tenths = mb.saturating_mul(10) / 1024;
    let whole = tenths / 10;
    let frac = tenths % 10;
    format!("{whole}.{frac}").parse::<f64>().unwrap_or(0.0)
}

/// Renders the Host Stats inspector panel partial.
#[must_use]
pub fn render_host_panel(h: &HostStatsResponse) -> Markup {
    let gpus: Vec<&GpuStats> = if h.gpus.is_empty() {
        h.gpu.iter().collect()
    } else {
        h.gpus.iter().collect()
    };

    html! {
        div class="rs-stat-card" {
            strong { (h.hostname) }
            div class="rs-muted rs-mono" {
                (h.os) "/" (h.arch) " · " (h.cpu_cores) " cores"
            }
            @if let Some(load) = h.load_avg {
                div class="rs-mono" {
                    "Load: " (format!("{:.2}  {:.2}  {:.2}", load[0], load[1], load[2]))
                }
            }
        }
        @if let (Some(used), Some(total)) = (h.mem_used_mb, h.mem_total_mb) {
            @if total > 0 {
                div class="rs-stat-card" {
                    strong { "Memory" }
                    div class="rs-mono" {
                        (format!("{:.1} / {:.1} GB", mb_to_gb(used), mb_to_gb(total)))
                    }
                    progress value=(used) max=(total) {}
                }
            }
        }
        @if let (Some(used), Some(total)) = (h.disk_used_gb, h.disk_total_gb) {
            @if total > 0.0 {
                div class="rs-stat-card" {
                    strong { "Disk" }
                    div class="rs-mono" { (format!("{used:.0} / {total:.0} GB")) }
                    progress value=(format!("{used:.1}")) max=(format!("{total:.1}")) {}
                }
            }
        }
        @for g in gpus {
            (render_gpu_card(g))
        }
    }
}

fn render_gpu_card(g: &GpuStats) -> Markup {
    let mut parts = Vec::new();
    if let Some(temp) = g.temp_c {
        parts.push(format!("{temp}°C"));
    }
    if let Some(util) = g.util_pct {
        parts.push(format!("{util}%"));
    }
    if let (Some(used), Some(total)) = (g.mem_used_mb, g.mem_total_mb)
        && total > 0
    {
        parts.push(format!("{:.1} / {:.1} GB", mb_to_gb(used), mb_to_gb(total)));
    }
    let summary = if parts.is_empty() {
        "Active".to_owned()
    } else {
        parts.join(" · ")
    };

    html! {
        div class="rs-stat-card" {
            strong { (g.name) }
            div class="rs-mono" { (summary) }
            @if let (Some(used), Some(total)) = (g.mem_used_mb, g.mem_total_mb) {
                @if total > 0 {
                    progress value=(used) max=(total) {}
                }
            } @else if let Some(util) = g.util_pct {
                progress value=(util) max="100" {}
            }
        }
    }
}

/// Renders the Git Changes inspector panel partial plus an HTMX OOB update for `#rs-branch-pill`.
#[must_use]
pub fn render_git_changes_panel(g: &GitStatusResponse) -> Markup {
    let branch_name = g.branch.as_deref().unwrap_or("HEAD");
    let show_pill = g.is_repo && g.branch.as_deref().is_some_and(|b| !b.is_empty());
    let pill_text = if g.files.is_empty() {
        branch_name.to_owned()
    } else {
        format!("{branch_name}* {}", g.files.len())
    };

    html! {
        // Out-of-band update keeps the composer's branch badge synced on every HTMX refresh.
        span class="rs-branch-pill rs-mono" id="rs-branch-pill" hx-swap-oob="outerHTML" hidden[!show_pill] {
            @if show_pill { (pill_text) }
        }
        @if !g.is_repo {
            div class="rs-muted" { "Not a git repository." }
        } @else {
            div class="rs-mono" style="display:flex;align-items:center;gap:0.45rem;flex-wrap:wrap;" {
                strong { (branch_name) }
                @if g.ahead > 0 {
                    span class="rs-git-delta" title="Commits ahead" {
                        (lucide(ICON_ARROW_UP, 12))
                        (g.ahead)
                    }
                }
                @if g.behind > 0 {
                    span class="rs-git-delta" title="Commits behind" {
                        (lucide(ICON_ARROW_DOWN, 12))
                        (g.behind)
                    }
                }
            }
            @if g.files.is_empty() {
                div class="rs-muted" { "Working tree clean." }
            } @else {
                @for f in &g.files {
                    div class="rs-file-row" data-preview-diff=(f.path) data-git-status=(f.status) {
                        span { (f.status) " " (f.path) }
                        span {
                            span class="rs-diff-add" { "+" (f.added) }
                            " "
                            span class="rs-diff-del" { "-" (f.removed) }
                        }
                    }
                }
            }
        }
    }
}

/// Renders the Git History inspector panel partial with server-rendered SVG lane rails.
#[must_use]
pub fn render_git_history_panel(hist: &GitHistoryResponse, base_prefix: &str, cwd: &str) -> Markup {
    let clear_url = format!(
        "{base_prefix}/partials/git-history?cwd={}",
        encode_query_component(cwd)
    );

    html! {
        @if let Some(path_filter) = hist.path.as_deref().filter(|p| !p.is_empty()) {
            div style="display:flex;align-items:center;justify-content:space-between;gap:0.4rem;margin-bottom:0.25rem;min-width:0;" {
                span class="rs-branch-pill rs-mono"
                    title=(path_filter)
                    style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" {
                    "File: " (path_filter)
                }
                button type="button"
                    class="outline secondary rs-mini-btn"
                    id="rs-clear-hist-path"
                    data-clear-history-path="1"
                    hx-get=(clear_url)
                    hx-target="#rs-inspector-panel-history"
                    hx-swap="innerHTML" {
                    "All repo"
                }
            }
        }
        @if !hist.is_repo {
            div class="rs-muted" { "Not a git repository." }
        } @else if hist.commits.is_empty() {
            div class="rs-muted" { "No commits found." }
        } @else {
            div style="display:flex;flex-direction:column;" {
                @for c in &hist.commits {
                    (render_commit_row(c, hist.max_lanes))
                }
            }
        }
    }
}

fn render_commit_row(c: &GitGraphCommit, max_lanes: usize) -> Markup {
    let date_str = format_local_date(c.timestamp);
    html! {
        div class="rs-graph-row" data-commit-hash=(c.hash) {
            (render_commit_rail_svg(c, max_lanes))
            div class="rs-graph-meta" {
                div class="rs-graph-subj" title=(c.subject) { (c.subject) }
                div class="rs-graph-sub" {
                    span class="rs-mono" { (c.short_hash) }
                    span { (c.author) }
                    span { (date_str) }
                    @for rf in c.refs.iter().take(2) {
                        span class="rs-ref-pill" { (rf) }
                    }
                }
            }
        }
    }
}

fn render_commit_rail_svg(c: &GitGraphCommit, max_lanes: usize) -> Markup {
    let lane_w: usize = 14;
    let h: usize = 100;
    let cy: usize = 50;
    let lanes = max_lanes.clamp(1, 10);
    let w = (lanes * lane_w + 10).max(24);
    let x_of = |col: usize| 10 + col * lane_w;

    let mut paths = String::new();
    for &col in &c.pass_through {
        let x = x_of(col);
        let color = RAIL_COLORS[col % RAIL_COLORS.len()];
        let _ = write!(
            paths,
            r#"<line x1="{x}" y1="0" x2="{x}" y2="{h}" stroke="{color}" stroke-width="2" stroke-opacity="0.78" vector-effect="non-scaling-stroke"/>"#
        );
    }
    for e in &c.in_edges {
        let x1 = x_of(e.from_col);
        let x2 = x_of(e.to_col);
        let color = RAIL_COLORS[e.color_idx % RAIL_COLORS.len()];
        if x1 == x2 {
            let _ = write!(
                paths,
                r#"<line x1="{x1}" y1="0" x2="{x2}" y2="{cy}" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
            );
        } else {
            let _ = write!(
                paths,
                r#"<path d="M {x1} 0 C {x1} 32.5, {x2} 17.5, {x2} {cy}" fill="none" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
            );
        }
    }
    for e in &c.out_edges {
        let x1 = x_of(e.from_col);
        let x2 = x_of(e.to_col);
        let color = RAIL_COLORS[e.color_idx % RAIL_COLORS.len()];
        if x1 == x2 {
            let _ = write!(
                paths,
                r#"<line x1="{x1}" y1="{cy}" x2="{x2}" y2="{h}" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
            );
        } else {
            let _ = write!(
                paths,
                r#"<path d="M {x1} {cy} C {x1} 82.5, {x2} 67.5, {x2} {h}" fill="none" stroke="{color}" stroke-width="2" vector-effect="non-scaling-stroke"/>"#
            );
        }
    }

    let cx = x_of(c.col);
    let node_color = RAIL_COLORS[c.color_idx % RAIL_COLORS.len()];
    let is_merge = c.parents.len() > 1;
    let dot_class = if is_merge {
        "rs-rail-dot merge"
    } else {
        "rs-rail-dot"
    };
    let dot_style = if is_merge {
        format!("left:{cx}px;border-color:{node_color};")
    } else {
        format!("left:{cx}px;background:{node_color};")
    };

    html! {
        div class="rs-rail-wrap" style=(format!("width:{w}px;")) {
            svg class="rs-rail-svg" viewBox=(format!("0 0 {w} {h}")) preserveAspectRatio="none" {
                (PreEscaped(paths))
            }
            span class=(dot_class) style=(dot_style) {}
        }
    }
}

/// Renders the New Session dialog's directory list partial + OOB `#rs-dir-current` breadcrumb.
#[must_use]
pub fn render_dirs_partial(
    listing: &DirectoryListResponse,
    base_prefix: &str,
    cwd: &str,
) -> Markup {
    let current = if listing.current_dir.is_empty() {
        "/"
    } else {
        listing.current_dir.as_str()
    };
    let cwd_q = encode_query_component(cwd);

    html! {
        span id="rs-dir-current"
            class="rs-mono rs-muted"
            title=(current)
            data-parent-dir=(listing.parent_dir.as_deref().unwrap_or(""))
            hx-swap-oob="outerHTML"
            style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1;min-width:0;" {
            (current)
        }
        @if listing.entries.is_empty() {
            div class="rs-muted" style="padding:0.55rem 0.65rem;font-size:0.78rem;" {
                @if listing.filter.is_empty() {
                    "No subdirectories"
                } @else {
                    "No folders matching \"" (listing.filter) "\""
                }
            }
        } @else {
            @for e in &listing.entries {
                @let nav_url = format!(
                    "{base_prefix}/partials/dirs?cwd={cwd_q}&path={}",
                    encode_query_component(&e.path)
                );
                button type="button"
                    class="rs-dir-row"
                    title=(e.path)
                    data-dir-path=(e.path)
                    hx-get=(nav_url)
                    hx-target="#rs-dir-list"
                    hx-swap="innerHTML" {
                    span style="display:inline-flex;align-items:center;gap:0.4rem;min-width:0;overflow:hidden;" {
                        span class="rs-muted" style="flex-shrink:0;" { (lucide(ICON_FOLDER, 14)) }
                        span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" { (e.name) }
                    }
                    @if e.is_git_repo {
                        span class="rs-git-badge" { "git" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{DirectoryEntry, GitFileChange};

    #[test]
    fn host_panel_renders_memory_disk_and_gpu_cards() {
        let stats = HostStatsResponse {
            hostname: "homelab".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            uptime_secs: Some(3600),
            load_avg: Some([0.42, 0.35, 0.28]),
            cpu_cores: 16,
            mem_used_mb: Some(8192),
            mem_total_mb: Some(32768),
            disk_used_gb: Some(120.0),
            disk_total_gb: Some(500.0),
            gpu: None,
            gpus: vec![GpuStats {
                name: "RTX 4090".to_owned(),
                temp_c: Some(41),
                util_pct: Some(12),
                mem_used_mb: Some(2048),
                mem_total_mb: Some(24576),
            }],
            running_agents: vec!["agy".to_owned()],
        };
        let rendered = render_host_panel(&stats).into_string();
        assert!(rendered.contains("homelab"));
        assert!(rendered.contains("16 cores"));
        assert!(rendered.contains("RTX 4090"));
        assert!(rendered.contains("<progress"));
    }

    #[test]
    fn git_changes_partial_emits_oob_branch_pill_and_rows() {
        let status = GitStatusResponse {
            is_repo: true,
            branch: Some("main".to_owned()),
            ahead: 1,
            behind: 0,
            files: vec![GitFileChange {
                path: "src/lib.rs".to_owned(),
                status: "M".to_owned(),
                staged: false,
                added: 12,
                removed: 3,
            }],
        };
        let rendered = render_git_changes_panel(&status).into_string();
        assert!(rendered.contains(r#"id="rs-branch-pill""#));
        assert!(rendered.contains(r#"hx-swap-oob="outerHTML""#));
        assert!(rendered.contains("main* 1"));
        assert!(rendered.contains(r#"data-preview-diff="src/lib.rs""#));
    }

    #[test]
    fn dirs_partial_emits_htmx_nav_and_oob_current_dir() {
        let listing = DirectoryListResponse {
            current_dir: "/home/dev/repos".to_owned(),
            parent_dir: Some("/home/dev".to_owned()),
            filter: String::new(),
            exists: true,
            entries: vec![DirectoryEntry {
                name: "redstart".to_owned(),
                path: "/home/dev/repos/redstart".to_owned(),
                is_git_repo: true,
            }],
        };
        let rendered = render_dirs_partial(&listing, "/acp", "/home/dev").into_string();
        assert!(rendered.contains(r#"id="rs-dir-current""#));
        assert!(rendered.contains(r#"hx-swap-oob="outerHTML""#));
        assert!(rendered.contains(r#"hx-get="/acp/partials/dirs?"#));
        assert!(rendered.contains("rs-git-badge"));
    }
}
