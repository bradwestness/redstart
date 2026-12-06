use std::fmt::Write as _;

use chrono::{Local, TimeZone};
use maud::{Markup, PreEscaped, html};

use crate::git_graph::{GitGraphCommit, GitHistoryResponse};
use crate::git_rail_layout::{RailNodeKind, rail_color_at, render_semantic_rail_svg_paths};
use crate::web::{ICON_ARROW_DOWN, ICON_ARROW_UP, ICON_FOLDER, lucide};
pub use crate::web_host_partial::render_host_panel;
use crate::workspace::{DirectoryListResponse, GitStatusResponse};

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
                    (render_commit_row(c, &hist.rail_palette))
                }
            }
        }
    }
}

fn render_commit_row(c: &GitGraphCommit, palette: &[String]) -> Markup {
    let date_str = format_local_date(c.timestamp);
    html! {
        div class="rs-graph-row" data-commit-hash=(c.hash) {
            (render_commit_rail_svg(c, palette))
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

fn render_commit_rail_svg(c: &GitGraphCommit, palette: &[String]) -> Markup {
    let row = &c.rail;
    let lane_w: usize = 14;
    let w = (row.lanes.clamp(1, 10) * lane_w + 10).max(24);
    let paths = render_semantic_rail_svg_paths(row, palette);
    let node_color = rail_color_at(palette, row.node.color_idx);
    let cx = 10 + row.node.lane * lane_w;
    let is_merge = row.node.kind == RailNodeKind::Merge;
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
            svg class="rs-rail-svg" viewBox=(format!("0 0 {w} 100")) preserveAspectRatio="none" {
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
