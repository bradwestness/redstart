//! `UniFFI` bindings for shared unified-diff boundary detection, hunk line classification, and
//! diff summaries — thin wrappers delegating to [`redstart_protocol::diff_domain`].

use redstart_protocol::diff_domain::{self, DiffLineRole};

/// Classification of a single line inside a unified diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreDiffLineRole {
    Add,
    Del,
    Hunk,
    FileHeader,
    Context,
}

impl From<DiffLineRole> for CoreDiffLineRole {
    fn from(role: DiffLineRole) -> Self {
        match role {
            DiffLineRole::Add => Self::Add,
            DiffLineRole::Del => Self::Del,
            DiffLineRole::Hunk => Self::Hunk,
            DiffLineRole::FileHeader => Self::FileHeader,
            DiffLineRole::Context => Self::Context,
        }
    }
}

/// Old/new line counts parsed from a `@@ -a,b +c,d @@` unified diff hunk header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreDiffHunkCounts {
    pub old_count: u32,
    pub new_count: u32,
}

/// Added/removed line tally for a unified diff snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreDiffSummary {
    pub added: u32,
    pub removed: u32,
}

/// Returns `true` when `line` starts a multi-file git/combined diff boundary.
#[uniffi::export]
#[must_use]
pub fn is_diff_file_boundary(line: &str) -> bool {
    diff_domain::is_diff_file_boundary(line)
}

/// Extracts the destination path from the remainder after `"diff --git "`.
#[uniffi::export]
#[must_use]
pub fn parse_git_diff_boundary_path(rest: &str) -> String {
    diff_domain::parse_git_diff_boundary(rest).path
}

/// Extracts the display file path from any `diff --git` / `diff --cc` / `diff --combined` header.
#[uniffi::export]
#[must_use]
pub fn parse_diff_file_boundary_path(line: &str) -> String {
    diff_domain::parse_diff_file_boundary_path(line)
}

/// Returns `true` when `line` begins with `@@` (or `@@@` for combined diffs) followed by space or EOL.
#[uniffi::export]
#[must_use]
pub fn is_diff_hunk_header(line: &str) -> bool {
    diff_domain::is_diff_hunk_header(line)
}

/// Returns `true` when `line` begins with `@@ ` (or `@@@ `).
#[uniffi::export]
#[must_use]
pub fn is_diff_hunk_header_with_space(line: &str) -> bool {
    diff_domain::is_diff_hunk_header_with_space(line)
}

/// Parses `(old_count, new_count)` from a standard `@@ -a[,b] +c[,d] @@` hunk header.
#[uniffi::export]
#[must_use]
pub fn parse_diff_hunk_counts(line: &str) -> Option<CoreDiffHunkCounts> {
    diff_domain::parse_diff_hunk_counts(line).map(|c| CoreDiffHunkCounts {
        old_count: c.old_count,
        new_count: c.new_count,
    })
}

/// Classifies every line in a unified diff into add/del/hunk/file-header/context roles.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn classify_diff_lines(lines: Vec<String>) -> Vec<CoreDiffLineRole> {
    diff_domain::classify_diff_lines(&lines)
        .into_iter()
        .map(CoreDiffLineRole::from)
        .collect()
}

/// Heuristically detects whether a fenced code block contains a unified diff.
#[uniffi::export]
#[must_use]
pub fn is_unified_diff(language: &str, code: &str) -> bool {
    diff_domain::is_unified_diff(language, code)
}

/// Counts added and removed lines in a unified diff block.
#[uniffi::export]
#[must_use]
pub fn summarize_diff(code: &str) -> CoreDiffSummary {
    let s = diff_domain::summarize_diff(code);
    CoreDiffSummary {
        added: s.added,
        removed: s.removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_diff_paths_including_space_b_slash() {
        assert_eq!(
            parse_git_diff_boundary_path("a/docs/part b/spec.md b/docs/part b/spec.md"),
            "docs/part b/spec.md"
        );
        assert_eq!(parse_git_diff_boundary_path("a/old.rs b/new.rs"), "new.rs");
        assert_eq!(
            parse_git_diff_boundary_path("src/main.rs src/main.rs"),
            "src/main.rs"
        );
    }

    #[test]
    fn classifies_in_hunk_triple_minus_and_plus_lines_as_del_add() {
        let lines = vec![
            "--- a/foo.md".to_owned(),
            "+++ b/foo.md".to_owned(),
            "@@ -1,2 +1,2 @@".to_owned(),
            "--- ".to_owned(),
            "+++ ".to_owned(),
            " ctx".to_owned(),
        ];
        assert_eq!(
            classify_diff_lines(lines),
            vec![
                CoreDiffLineRole::FileHeader,
                CoreDiffLineRole::FileHeader,
                CoreDiffLineRole::Hunk,
                CoreDiffLineRole::Del,
                CoreDiffLineRole::Add,
                CoreDiffLineRole::Context,
            ]
        );
    }

    #[test]
    fn detects_and_summarizes_unified_diff() {
        let diff = "--- a/agent.rs\n+++ b/agent.rs\n@@ -10,2 +10,3 @@\n-let old = 1;\n+let next = 2;\n+let extra = 3;\n";
        assert!(is_unified_diff("", diff));
        assert!(!is_unified_diff("rust", "fn main() {}"));
        assert_eq!(
            summarize_diff(diff),
            CoreDiffSummary {
                added: 2,
                removed: 1
            }
        );
    }
}
