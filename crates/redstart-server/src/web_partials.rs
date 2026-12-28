use std::fmt::Write as _;

use chrono::{Local, TimeZone};
use maud::{Html, html};

use crate::git_graph::{GitGraphCommit, GitHistoryResponse};
use crate::git_rail_layout::{RailNodeKind, rail_color_at, render_semantic_rail_svg_paths};
use crate::web::{ICON_FOLDER, ICON_REFRESH, ICON_X, lucide};
pub use crate::web_git_changes::render_git_changes_panel;
pub use crate::web_host_partial::render_host_panel;
use crate::workspace::DirectoryListResponse;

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

/// Renders the Git History inspector panel partial with server-rendered SVG lane rails.
#[must_use]
pub fn render_git_history_panel(hist: &GitHistoryResponse, base_prefix: &str, cwd: &str) -> Html {
    let cwd_q = encode_query_component(cwd);
    let cp_q = if hist.include_checkpoints {
        "&include_checkpoints=1"
    } else {
        ""
    };
    let clear_url = format!("{base_prefix}/partials/git-history?cwd={cwd_q}{cp_q}");
    let toggle_next = if hist.include_checkpoints { "0" } else { "1" };
    let toggle_url =
        format!("{base_prefix}/partials/git-history?cwd={cwd_q}&include_checkpoints={toggle_next}");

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
        } @else if hist.is_repo {
            div style="display:flex;align-items:center;justify-content:flex-end;gap:0.35rem;margin-bottom:0.25rem;" {
                button type="button"
                    class=(if hist.include_checkpoints { "rs-chip active" } else { "rs-chip" })
                    id="rs-toggle-hist-checkpoints"
                    data-toggle-history-checkpoints=(toggle_next)
                    aria-pressed=(if hist.include_checkpoints { "true" } else { "false" })
                    title="Show hidden Redstart checkpoint commits (refs/redstart/*)"
                    hx-get=(toggle_url)
                    hx-target="#rs-inspector-panel-history"
                    hx-swap="innerHTML" {
                    "Checkpoints"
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

fn render_commit_row(c: &GitGraphCommit, palette: &[String]) -> Html {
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

fn render_commit_rail_svg(c: &GitGraphCommit, palette: &[String]) -> Html {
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
                // XSS-SAFETY: `paths` contains only server-formatted git-rail SVG primitives.
                (Html::from_already_escaped(paths))
            }
            span class=(dot_class) style=(dot_style) {}
        }
    }
}

/// Renders the New Session dialog's directory list partial + OOB `#rs-dir-current` breadcrumb.
#[must_use]
pub fn render_dirs_partial(listing: &DirectoryListResponse, base_prefix: &str, cwd: &str) -> Html {
    render_dirs_partial_for_host(listing, base_prefix, cwd, None)
}

/// Renders the New Session dialog's directory list partial scoped to self (`host_id = None`) or a
/// sibling fleet host (`host_id = Some(...)`), preserving `host_id` on declarative `hx-get` rows.
#[must_use]
pub fn render_dirs_partial_for_host(
    listing: &DirectoryListResponse,
    base_prefix: &str,
    cwd: &str,
    host_id: Option<&str>,
) -> Html {
    let current = if listing.current_dir.is_empty() {
        "/"
    } else {
        listing.current_dir.as_str()
    };
    let clean_host = host_id.map(str::trim).filter(|s| !s.is_empty());
    let host_q = clean_host.map(encode_query_component);
    let cwd_q = encode_query_component(cwd);

    html! {
        span id="rs-dir-current"
            class="rs-mono rs-muted"
            title=(current)
            data-parent-dir=(listing.parent_dir.as_deref().unwrap_or(""))
            data-host-id=(clean_host.unwrap_or(""))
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
                @let nav_url = if let Some(hq) = host_q.as_deref() {
                    format!(
                        "{base_prefix}/partials/dirs?host_id={hq}&path={}",
                        encode_query_component(&e.path)
                    )
                } else {
                    format!(
                        "{base_prefix}/partials/dirs?cwd={cwd_q}&path={}",
                        encode_query_component(&e.path)
                    )
                };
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

/// Renders a non-fatal directory-browser status partial (e.g. unreachable sibling host) + OOB
/// `#rs-dir-current` so HTMX clears stale entries instead of keeping another host's listing.
#[must_use]
pub fn render_dirs_error_partial(
    current_label: &str,
    message: &str,
    host_id: Option<&str>,
) -> Html {
    let current = if current_label.trim().is_empty() {
        "/"
    } else {
        current_label.trim()
    };
    let clean_host = host_id.map(str::trim).filter(|s| !s.is_empty());
    html! {
        span id="rs-dir-current"
            class="rs-mono rs-muted"
            title=(current)
            data-parent-dir=""
            data-host-id=(clean_host.unwrap_or(""))
            hx-swap-oob="outerHTML"
            style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1;min-width:0;" {
            (current)
        }
        div class="rs-muted" style="padding:0.55rem 0.65rem;font-size:0.78rem;" {
            (message)
        }
    }
}

const ICON_COPY_SM: &str = r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#;

/// Renders the inline warning banner shown when the active session is currently held open by an
/// external CLI/TUI process (`live_external`), clarifying ACP divergence behavior and offering
/// read-only refresh plus one-click copy of the native terminal resume command.
#[must_use]
pub(crate) fn render_external_cli_banner() -> Html {
    html! {
        div class="rs-external-cli-banner" id="rs-external-cli-banner" role="status" hidden {
            div class="rs-ext-cli-copy" {
                span class="rs-ext-cli-icon" aria-hidden="true" {
                    (lucide(crate::web_pty_dialog::ICON_TERMINAL, 15))
                }
                span class="rs-ext-cli-text" {
                    strong { "Open in local terminal" }
                    " — replying here creates a separate Redstart copy that your open terminal won’t see. Refresh to follow read-only, or resume in your terminal afterward."
                }
            }
            div class="rs-ext-cli-actions" {
                button type="button" class="rs-mini-btn" id="rs-ext-cli-refresh-btn" title="Refresh latest transcript without sending a prompt" {
                    (lucide(ICON_REFRESH, 13))
                    span { "Refresh" }
                }
                button type="button" class="rs-mini-btn" id="rs-ext-cli-copy-btn" title="Copy terminal resume command" hidden {
                    (lucide(ICON_COPY_SM, 13))
                    span { "Copy resume cmd" }
                }
                button type="button" class="rs-icon-btn" id="rs-ext-cli-dismiss-btn" title="Dismiss notice" aria-label="Dismiss external terminal notice" {
                    (lucide(ICON_X, 14))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{DirectoryEntry, GitFileChange, GitStatusResponse};

    #[test]
    fn git_changes_partial_emits_oob_branch_pill_and_rows() {
        let status = GitStatusResponse {
            is_repo: true,
            branch: Some("main".to_owned()),
            ahead: 1,
            behind: 0,
            files: vec![
                GitFileChange {
                    path: "src/lib.rs".to_owned(),
                    status: "M".to_owned(),
                    staged: false,
                    added: 12,
                    removed: 0,
                    binary: false,
                    generated: false,
                    vendored: false,
                    old_path: None,
                    index_status: None,
                    worktree_status: Some("M".to_owned()),
                },
                GitFileChange {
                    path: "assets/icon.png".to_owned(),
                    status: "??".to_owned(),
                    staged: false,
                    added: 0,
                    removed: 0,
                    binary: true,
                    generated: false,
                    vendored: false,
                    old_path: None,
                    index_status: None,
                    worktree_status: Some("?".to_owned()),
                },
            ],
        };
        let rendered = render_git_changes_panel(&status).into_string();
        assert!(rendered.contains(r#"id="rs-branch-pill""#));
        assert!(rendered.contains(r#"hx-swap-oob="outerHTML""#));
        assert!(rendered.contains("main* 2"));
        assert!(rendered.contains(r#"data-preview-diff="src/lib.rs""#));
        assert!(rendered.contains("rs-file-name"));
        assert!(rendered.contains("rs-git-icon mod"));
        assert!(rendered.contains("rs-git-icon add"));
        assert!(rendered.contains("BIN"));
        assert!(!rendered.contains("-0"));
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

    #[test]
    fn external_cli_banner_renders_actions_and_inspector_css_avoids_widow_stretch() {
        let rendered = render_external_cli_banner().into_string();
        assert!(rendered.contains(r#"id="rs-external-cli-banner""#));
        assert!(rendered.contains("Open in local terminal"));
        assert!(rendered.contains(r#"id="rs-ext-cli-refresh-btn""#));
        assert!(rendered.contains(r#"id="rs-ext-cli-copy-btn""#));
        assert!(rendered.contains(r#"id="rs-ext-cli-dismiss-btn""#));
        let css = crate::web_assets::web_css_source();
        assert!(css.contains(".rs-inspector-action-btn"));
        assert!(css.contains("flex: 0 0 auto;"));
        assert!(css.contains("grid-template-columns: repeat(3, minmax(0, 1fr));"));
    }
}
