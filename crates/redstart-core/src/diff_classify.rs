//! Shared unified-diff boundary detection, hunk line classification, and diff summaries.
//!
//! Exported across `UniFFI` so Android, iOS, and future native clients share one parser.

/// Classification of a single line inside a unified diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreDiffLineRole {
    Add,
    Del,
    Hunk,
    FileHeader,
    Context,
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
    line.starts_with("diff --git ")
        || line.starts_with("diff --cc ")
        || line.starts_with("diff --combined ")
}

/// Extracts the destination path from the remainder after `"diff --git "`.
///
/// Checks symmetric `a/<X> b/<X>` and noprefix `<X> <X>` forms first so paths
/// containing `" b/"` (e.g. `docs/part b/spec.md`) parse accurately.
#[uniffi::export]
#[must_use]
pub fn parse_git_diff_boundary_path(rest: &str) -> String {
    let bytes = rest.as_bytes();
    if let Some(after_a) = rest.strip_prefix("a/")
        && bytes.len() >= 7
        && (bytes.len() - 5).is_multiple_of(2)
    {
        let path_len = (bytes.len() - 5) / 2;
        if after_a.is_char_boundary(path_len)
            && after_a[path_len..].starts_with(" b/")
            && after_a[..path_len] == after_a[path_len + 3..]
        {
            return after_a[..path_len].to_owned();
        }
    }
    if let Some(after_a) = rest.strip_prefix("a/")
        && let Some(sep) = after_a.find(" b/")
        && sep > 0
        && sep + 3 < after_a.len()
    {
        return after_a[sep + 3..].to_owned();
    }
    if bytes.len() >= 3 && (bytes.len() - 1).is_multiple_of(2) {
        let mid = (bytes.len() - 1) / 2;
        if rest.is_char_boundary(mid) && bytes[mid] == b' ' && rest[..mid] == rest[mid + 1..] {
            return rest[..mid].to_owned();
        }
    }
    rest.trim().to_owned()
}

/// Extracts the display file path from any `diff --git` / `diff --cc` / `diff --combined` header.
#[uniffi::export]
#[must_use]
pub fn parse_diff_file_boundary_path(line: &str) -> String {
    if let Some(rest) = line.strip_prefix("diff --git ") {
        parse_git_diff_boundary_path(rest)
    } else if let Some(rest) = line.strip_prefix("diff --cc ") {
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            "diff".to_owned()
        } else {
            trimmed.to_owned()
        }
    } else if let Some(rest) = line.strip_prefix("diff --combined ") {
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            "diff".to_owned()
        } else {
            trimmed.to_owned()
        }
    } else {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            "diff".to_owned()
        } else {
            trimmed.to_owned()
        }
    }
}

/// Returns `true` when `line` begins with `@@` (or `@@@` for combined diffs) followed by space or EOL.
#[uniffi::export]
#[must_use]
pub fn is_diff_hunk_header(line: &str) -> bool {
    let at_count = line.bytes().take_while(|b| *b == b'@').count();
    if at_count < 2 {
        return false;
    }
    matches!(line.as_bytes().get(at_count), None | Some(b' '))
}

/// Returns `true` when `line` begins with `@@ ` (or `@@@ `).
#[uniffi::export]
#[must_use]
pub fn is_diff_hunk_header_with_space(line: &str) -> bool {
    let at_count = line.bytes().take_while(|b| *b == b'@').count();
    at_count >= 2 && matches!(line.as_bytes().get(at_count), Some(b' '))
}

fn parse_range_count(token: &str, prefix: u8) -> Option<u32> {
    let rest = token.strip_prefix(prefix as char)?;
    if let Some((start, count)) = rest.split_once(',') {
        if start.is_empty() || !start.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        count.parse::<u32>().ok()
    } else {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(1)
    }
}

/// Parses `(old_count, new_count)` from a standard `@@ -a[,b] +c[,d] @@` hunk header.
#[uniffi::export]
#[must_use]
pub fn parse_diff_hunk_counts(line: &str) -> Option<CoreDiffHunkCounts> {
    let rest = line.strip_prefix("@@ ")?;
    let mut parts = rest.split(' ');
    let old_tok = parts.next()?;
    let new_tok = parts.next()?;
    let close_tok = parts.next()?;
    if close_tok != "@@" {
        return None;
    }
    let old_count = parse_range_count(old_tok, b'-')?;
    let new_count = parse_range_count(new_tok, b'+')?;
    Some(CoreDiffHunkCounts {
        old_count,
        new_count,
    })
}

fn is_diff_file_header_transition(lines: &[String], idx: usize) -> bool {
    idx + 2 < lines.len()
        && lines[idx].starts_with("--- ")
        && lines[idx + 1].starts_with("+++ ")
        && is_diff_hunk_header_with_space(&lines[idx + 2])
}

fn decrement_remaining(rem: u32) -> u32 {
    if rem > 0 && rem != u32::MAX {
        rem - 1
    } else {
        rem
    }
}

/// Classifies every line in a unified diff into add/del/hunk/file-header/context roles.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn classify_diff_lines(lines: Vec<String>) -> Vec<CoreDiffLineRole> {
    let mut out = Vec::with_capacity(lines.len());
    let mut old_rem: u32 = 0;
    let mut new_rem: u32 = 0;

    for (idx, line) in lines.iter().enumerate() {
        let in_hunk = old_rem > 0 || new_rem > 0;
        if is_diff_file_boundary(line) || (in_hunk && is_diff_file_header_transition(&lines, idx)) {
            old_rem = 0;
            new_rem = 0;
        }
        let in_hunk = old_rem > 0 || new_rem > 0;
        let role = if is_diff_hunk_header(line) {
            if let Some(counts) = parse_diff_hunk_counts(line) {
                old_rem = counts.old_count;
                new_rem = counts.new_count;
            } else {
                old_rem = u32::MAX;
                new_rem = u32::MAX;
            }
            CoreDiffLineRole::Hunk
        } else if !in_hunk && (line.starts_with("--- ") || line.starts_with("+++ ")) {
            CoreDiffLineRole::FileHeader
        } else if line.starts_with('+') {
            new_rem = decrement_remaining(new_rem);
            CoreDiffLineRole::Add
        } else if line.starts_with('-') {
            old_rem = decrement_remaining(old_rem);
            CoreDiffLineRole::Del
        } else {
            if in_hunk && line.starts_with(' ') {
                old_rem = decrement_remaining(old_rem);
                new_rem = decrement_remaining(new_rem);
            }
            CoreDiffLineRole::Context
        };
        out.push(role);
    }

    out
}

/// Heuristically detects whether a fenced code block contains a unified diff.
#[uniffi::export]
#[must_use]
pub fn is_unified_diff(language: &str, code: &str) -> bool {
    let lang = language.trim().to_ascii_lowercase();
    if lang == "diff" || lang == "patch" {
        return true;
    }
    if !lang.is_empty() {
        return false;
    }
    let mut has_hunk = false;
    let mut has_headers = false;
    let mut prev_minus_header = false;
    for line in code.lines().take(48) {
        if is_diff_file_boundary(line) || is_diff_hunk_header_with_space(line) {
            has_hunk = true;
        }
        if line.starts_with("--- ") {
            prev_minus_header = true;
        } else if prev_minus_header && line.starts_with("+++ ") {
            has_headers = true;
            prev_minus_header = false;
        } else {
            prev_minus_header = false;
        }
    }
    has_hunk || has_headers
}

/// Counts added and removed lines in a unified diff block.
#[uniffi::export]
#[must_use]
pub fn summarize_diff(code: &str) -> CoreDiffSummary {
    let lines: Vec<String> = code.lines().map(ToOwned::to_owned).collect();
    let roles = classify_diff_lines(lines);
    let mut added = 0u32;
    let mut removed = 0u32;
    for role in roles {
        match role {
            CoreDiffLineRole::Add => added = added.saturating_add(1),
            CoreDiffLineRole::Del => removed = removed.saturating_add(1),
            CoreDiffLineRole::Hunk | CoreDiffLineRole::FileHeader | CoreDiffLineRole::Context => {}
        }
    }
    CoreDiffSummary { added, removed }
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
