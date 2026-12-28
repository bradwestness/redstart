use maud::{Html, html};

use crate::git_status::{GitFileChange, GitStatusResponse};
use crate::web::{ICON_ARROW_DOWN, ICON_ARROW_UP, lucide};

const ICON_FILE: &str = r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#;
const ICON_FILE_PLUS: &str = r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M9 15h6"/><path d="M12 18v-6"/>"#;
const ICON_FILE_MINUS: &str = r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M9 15h6"/>"#;
const ICON_FILE_DIFF: &str = r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M9 10h6"/><path d="M12 13V7"/><path d="M9 17h6"/>"#;
const ICON_FILE_INPUT: &str = r#"<path d="M4 22h14a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v4"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M2 15h10"/><path d="m9 18 3-3-3-3"/>"#;
const ICON_GIT_BRANCH: &str = r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitChangeKind {
    Added,
    Deleted,
    Renamed,
    Modified,
    Clean,
}

impl GitChangeKind {
    #[must_use]
    pub fn from_status(status: &str) -> Self {
        let trimmed = status.trim();
        if trimmed.is_empty() {
            return Self::Clean;
        }
        if trimmed.contains('D') {
            Self::Deleted
        } else if trimmed.contains('R') || trimmed.contains('C') {
            Self::Renamed
        } else if trimmed.contains('A') || trimmed.contains('?') {
            Self::Added
        } else {
            Self::Modified
        }
    }

    #[must_use]
    pub const fn css_class(self) -> &'static str {
        match self {
            Self::Added => "add",
            Self::Deleted => "del",
            Self::Renamed => "ren",
            Self::Modified => "mod",
            Self::Clean => "clean",
        }
    }

    #[must_use]
    pub const fn icon_svg(self) -> &'static str {
        match self {
            Self::Added => ICON_FILE_PLUS,
            Self::Deleted => ICON_FILE_MINUS,
            Self::Renamed => ICON_FILE_INPUT,
            Self::Modified => ICON_FILE_DIFF,
            Self::Clean => ICON_FILE,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Added => "Added",
            Self::Deleted => "Deleted",
            Self::Renamed => "Renamed",
            Self::Modified => "Modified",
            Self::Clean => "Clean",
        }
    }
}

/// Splits a workspace-relative path into `(Option<dir_without_trailing_slash>, filename)`.
#[must_use]
pub fn split_leading_path(raw: &str) -> (Option<&str>, &str) {
    let trimmed = raw.trim_start_matches('/');
    match trimmed.rsplit_once('/') {
        Some((dir, name)) if !name.is_empty() => (Some(dir), name),
        _ => (None, trimmed),
    }
}

/// Computes `(green_blocks, red_blocks, neutral_blocks)` for a 5-block proportional diffstat bar.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn diffstat_five_blocks(added: u32, removed: u32) -> (usize, usize, usize) {
    let total = u64::from(added) + u64::from(removed);
    if total == 0 {
        return (0, 0, 5);
    }
    if added > 0 && removed == 0 {
        return (5, 0, 0);
    }
    if removed > 0 && added == 0 {
        return (0, 5, 0);
    }
    let ratio = f64::from(added) / total as f64;
    let green = (ratio * 5.0).round().clamp(1.0, 4.0) as usize;
    (green, 5 - green, 0)
}

fn render_diffstat_blocks(added: u32, removed: u32) -> Html {
    let (green, red, neutral) = diffstat_five_blocks(added, removed);
    html! {
        span class="rs-diffstat-blocks" aria-hidden="true" {
            @for _ in 0..green {
                span class="rs-diffstat-blk add" {}
            }
            @for _ in 0..red {
                span class="rs-diffstat-blk del" {}
            }
            @for _ in 0..neutral {
                span class="rs-diffstat-blk mut" {}
            }
        }
    }
}

fn format_file_tooltip(f: &GitFileChange, kind: GitChangeKind) -> String {
    let status_desc = if f.status == "??" {
        "Untracked"
    } else if f.index_status.is_some() && f.worktree_status.is_some() {
        "Staged & unstaged"
    } else if f.staged {
        "Staged"
    } else {
        kind.label()
    };
    let prefix = match (f.generated, f.vendored) {
        (true, true) => "Generated · Vendored · ",
        (true, false) => "Generated · ",
        (false, true) => "Vendored · ",
        (false, false) => "",
    };
    match f.old_path.as_deref() {
        Some(old) => format!("{prefix}{status_desc}: {old} → {}", f.path),
        None => format!("{prefix}{status_desc}: {}", f.path),
    }
}

fn render_git_file_row(f: &GitFileChange) -> Html {
    let kind = GitChangeKind::from_status(&f.status);
    let (dir_part, file_name) = split_leading_path(&f.path);
    let tooltip = format_file_tooltip(f, kind);
    let is_secondary = f.generated || f.vendored;
    let row_class = if is_secondary {
        "rs-file-row rs-file-generated"
    } else {
        "rs-file-row"
    };
    html! {
        div class=(row_class)
            title=(tooltip)
            data-preview-diff=(f.path)
            data-git-status=(f.status)
            data-git-staged=(if f.staged { "1" } else { "0" })
            data-git-index-status=[f.index_status.as_deref()]
            data-git-worktree-status=[f.worktree_status.as_deref()]
            data-git-added=(f.added)
            data-git-removed=(f.removed)
            data-git-binary=(if f.binary { "1" } else { "0" })
            data-git-generated=(if f.generated { "1" } else { "0" })
            data-git-vendored=(if f.vendored { "1" } else { "0" })
            data-git-old-path=[f.old_path.as_deref()] {
            span class=(format!("rs-git-icon {}", kind.css_class()))
                aria-label=(kind.label()) {
                (lucide(kind.icon_svg(), 14))
            }
            span class="rs-file-path" {
                @if let Some(dir) = dir_part {
                    span class="rs-file-dir" {
                        bdi { (dir) }
                    }
                    span class="rs-file-sep" { "/" }
                }
                span class="rs-file-name" { (file_name) }
            }
            span class="rs-file-stats" {
                @if f.generated {
                    span class="rs-diff-gen" title="Marked linguist-generated in .gitattributes" { "GEN" }
                }
                @if f.vendored {
                    span class="rs-diff-gen" title="Marked linguist-vendored in .gitattributes" { "VENDOR" }
                }
                @if f.binary {
                    span class="rs-diff-bin" { "BIN" }
                } @else {
                    @if f.added > 0 {
                        span class="rs-diff-add" { "+" (f.added) }
                    }
                    @if f.removed > 0 {
                        span class="rs-diff-del" { "-" (f.removed) }
                    }
                }
            }
        }
    }
}

fn summarize_git_changes(files: &[GitFileChange]) -> (String, u32, u32) {
    let primary: Vec<&GitFileChange> = files
        .iter()
        .filter(|f| !f.generated && !f.vendored)
        .collect();
    let gen_count = files.iter().filter(|f| f.generated).count();
    let vendor_count = files.iter().filter(|f| f.vendored && !f.generated).count();
    let secondary_count = files.len().saturating_sub(primary.len());
    let (added, removed) = if primary.is_empty() {
        files.iter().fold((0u32, 0u32), |(a, r), f| {
            (a.saturating_add(f.added), r.saturating_add(f.removed))
        })
    } else {
        primary.iter().fold((0u32, 0u32), |(a, r), f| {
            (a.saturating_add(f.added), r.saturating_add(f.removed))
        })
    };
    let secondary_noun = match (gen_count > 0, vendor_count > 0) {
        (true, true) => "generated/vendored",
        (false, true) => "vendored",
        _ => "generated",
    };
    let label = if secondary_count == 0 {
        format!(
            "{} {}",
            files.len(),
            if files.len() == 1 { "file" } else { "files" }
        )
    } else if primary.is_empty() {
        format!("{secondary_count} {secondary_noun}")
    } else {
        format!(
            "{} {} ({} {})",
            primary.len(),
            if primary.len() == 1 { "file" } else { "files" },
            secondary_count,
            secondary_noun
        )
    };
    (label, added, removed)
}

/// Renders the Git Changes inspector panel partial plus an HTMX OOB update for `#rs-branch-pill`.
#[must_use]
pub fn render_git_changes_panel(g: &GitStatusResponse) -> Html {
    let branch_name = g.branch.as_deref().unwrap_or("HEAD");
    let show_pill = g.is_repo && g.branch.as_deref().is_some_and(|b| !b.is_empty());
    let pill_text = if g.files.is_empty() {
        branch_name.to_owned()
    } else {
        format!("{branch_name}* {}", g.files.len())
    };
    let (summary_label, total_added, total_removed) = summarize_git_changes(&g.files);

    html! {
        // Out-of-band update keeps the composer's branch badge synced on every HTMX refresh.
        span class="rs-branch-pill rs-mono" id="rs-branch-pill" hx-swap-oob="outerHTML" hidden[!show_pill] {
            @if show_pill { (pill_text) }
        }
        @if !g.is_repo {
            div class="rs-muted" { "Not a git repository." }
        } @else {
            div class="rs-git-header rs-mono"
                data-git-is-repo="1"
                data-git-branch=(branch_name)
                data-git-ahead=(g.ahead)
                data-git-behind=(g.behind) {
                button type="button" class="rs-git-branch rs-git-branch-btn"
                    data-git-action="branches"
                    title="Switch or create Git branch" {
                    span class="rs-git-branch-icon" { (lucide(ICON_GIT_BRANCH, 13)) }
                    strong { (branch_name) }
                }
                @if g.ahead > 0 {
                    span class="rs-git-delta add" title="Commits ahead" {
                        (lucide(ICON_ARROW_UP, 12))
                        (g.ahead)
                    }
                }
                @if g.behind > 0 {
                    span class="rs-git-delta mod" title="Commits behind" {
                        (lucide(ICON_ARROW_DOWN, 12))
                        (g.behind)
                    }
                }
                span class="rs-git-header-actions" {
                    @if !g.files.is_empty() {
                        button type="button" class="outline secondary rs-mini-btn"
                            data-preview-all-diff="working"
                            title="View all working-tree changes stacked" {
                            "All diff"
                        }
                    }
                    button type="button" class="outline secondary rs-mini-btn"
                        data-preview-all-diff="branch"
                        title="Compare current branch against base (base...HEAD)" {
                        "Branch"
                    }
                }
            }
            @if g.files.is_empty() {
                div class="rs-muted" { "Working tree clean." }
            } @else {
                div class="rs-git-summary rs-mono" {
                    span class="rs-muted" {
                        (summary_label)
                    }
                    @if total_added > 0 || total_removed > 0 {
                        span class="rs-git-summary-stats" {
                            @if total_added > 0 {
                                span class="rs-diff-add" { "+" (total_added) }
                            }
                            @if total_removed > 0 {
                                span class="rs-diff-del" { "-" (total_removed) }
                            }
                            (render_diffstat_blocks(total_added, total_removed))
                        }
                    }
                }
                div class="rs-file-list" {
                    @for f in &g.files {
                        (render_git_file_row(f))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_git_statuses_and_splits_leading_paths() {
        assert_eq!(GitChangeKind::from_status("??"), GitChangeKind::Added);
        assert_eq!(GitChangeKind::from_status("A"), GitChangeKind::Added);
        assert_eq!(GitChangeKind::from_status("D"), GitChangeKind::Deleted);
        assert_eq!(GitChangeKind::from_status("R"), GitChangeKind::Renamed);
        assert_eq!(GitChangeKind::from_status("RM"), GitChangeKind::Renamed);
        assert_eq!(GitChangeKind::from_status("M"), GitChangeKind::Modified);
        assert_eq!(GitChangeKind::from_status("MM"), GitChangeKind::Modified);
        assert_eq!(GitChangeKind::from_status(""), GitChangeKind::Clean);

        assert_eq!(
            split_leading_path("android/app/MainActivity.kt"),
            (Some("android/app"), "MainActivity.kt")
        );
        assert_eq!(split_leading_path("README.md"), (None, "README.md"));
    }

    #[test]
    fn computes_five_block_diffstat_proportions() {
        assert_eq!(diffstat_five_blocks(0, 0), (0, 0, 5));
        assert_eq!(diffstat_five_blocks(12, 0), (5, 0, 0));
        assert_eq!(diffstat_five_blocks(0, 8), (0, 5, 0));
        assert_eq!(diffstat_five_blocks(1, 99), (1, 4, 0));
        assert_eq!(diffstat_five_blocks(99, 1), (4, 1, 0));
        assert_eq!(diffstat_five_blocks(50, 50), (3, 2, 0));
    }
}
