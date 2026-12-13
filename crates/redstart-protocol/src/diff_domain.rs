//! Shared unified-diff boundary detection, hunk header parsing, line role classification,
//! and diff summaries.
//!
//! Single source of truth consumed by `redstart-server`, `redstart-core` (`UniFFI`), and verified
//! against Web UI TypeScript and Android Kotlin via shared golden JSON contract fixtures.

use serde::{Deserialize, Serialize};

/// Classification of a single line inside a unified diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineRole {
    Add,
    Del,
    Hunk,
    FileHeader,
    Context,
}

/// Parsed source and destination paths from a `diff --git` / `diff --cc` / `diff --combined` header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFileBoundary {
    pub path: String,
    #[serde(default)]
    pub old_path: Option<String>,
}

/// Old/new line counts parsed from a `@@ -a[,b] +c[,d] @@` unified diff hunk header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunkCounts {
    pub old_count: u32,
    pub new_count: u32,
}

/// Full parsed metadata for a standard `@@ -a[,b] +c[,d] @@[ context]` hunk header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunkHeader {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub context: String,
    pub label: String,
}

/// Added/removed line tally for a unified diff snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    pub added: u32,
    pub removed: u32,
}

/// Returns `true` when `line` starts a multi-file git or combined diff boundary.
#[must_use]
pub fn is_diff_file_boundary(line: &str) -> bool {
    line.starts_with("diff --git ")
        || line.starts_with("diff --cc ")
        || line.starts_with("diff --combined ")
}

/// Parses `(path, old_path)` from the remainder after `"diff --git "`.
///
/// Checks symmetric `a/<X> b/<X>` and noprefix `<X> <X>` forms first so paths
/// containing `" b/"` (e.g. `docs/part b/spec.md`) parse accurately.
#[must_use]
pub fn parse_git_diff_boundary(rest: &str) -> DiffFileBoundary {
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
            let path = after_a[..path_len].to_owned();
            return DiffFileBoundary {
                old_path: Some(path.clone()),
                path,
            };
        }
    }
    if let Some(after_a) = rest.strip_prefix("a/")
        && let Some(sep) = after_a.find(" b/")
        && sep > 0
        && sep + 3 < after_a.len()
    {
        return DiffFileBoundary {
            old_path: Some(after_a[..sep].to_owned()),
            path: after_a[sep + 3..].to_owned(),
        };
    }
    if bytes.len() >= 3 && (bytes.len() - 1).is_multiple_of(2) {
        let mid = (bytes.len() - 1) / 2;
        if rest.is_char_boundary(mid) && bytes[mid] == b' ' && rest[..mid] == rest[mid + 1..] {
            let path = rest[..mid].to_owned();
            return DiffFileBoundary {
                old_path: Some(path.clone()),
                path,
            };
        }
    }
    DiffFileBoundary {
        path: rest.trim().to_owned(),
        old_path: None,
    }
}

/// Parses a `diff --git` / `diff --cc` / `diff --combined` header line into a [`DiffFileBoundary`].
#[must_use]
pub fn parse_diff_file_boundary(line: &str) -> Option<DiffFileBoundary> {
    if let Some(rest) = line.strip_prefix("diff --git ") {
        Some(parse_git_diff_boundary(rest))
    } else if let Some(rest) = line
        .strip_prefix("diff --cc ")
        .or_else(|| line.strip_prefix("diff --combined "))
    {
        let trimmed = rest.trim();
        Some(DiffFileBoundary {
            path: if trimmed.is_empty() {
                "diff".to_owned()
            } else {
                trimmed.to_owned()
            },
            old_path: None,
        })
    } else {
        None
    }
}

/// Extracts the destination display path from any diff boundary line (falling back to `"diff"`).
#[must_use]
pub fn parse_diff_file_boundary_path(line: &str) -> String {
    if let Some(boundary) = parse_diff_file_boundary(line) {
        boundary.path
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
#[must_use]
pub fn is_diff_hunk_header(line: &str) -> bool {
    let at_count = line.bytes().take_while(|b| *b == b'@').count();
    at_count >= 2 && matches!(line.as_bytes().get(at_count), None | Some(b' '))
}

/// Returns `true` when `line` begins with `@@ ` (or `@@@ `).
#[must_use]
pub fn is_diff_hunk_header_with_space(line: &str) -> bool {
    let at_count = line.bytes().take_while(|b| *b == b'@').count();
    at_count >= 2 && matches!(line.as_bytes().get(at_count), Some(b' '))
}

fn parse_range_spec(token: &str, prefix: char) -> Option<(u32, u32)> {
    let rest = token.strip_prefix(prefix)?;
    if let Some((start, count)) = rest.split_once(',') {
        if start.is_empty()
            || !start.bytes().all(|b| b.is_ascii_digit())
            || count.is_empty()
            || !count.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        Some((start.parse::<u32>().ok()?, count.parse::<u32>().ok()?))
    } else {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((rest.parse::<u32>().ok()?, 1))
    }
}

/// Parses full start/count/context metadata from a standard `@@ -a[,b] +c[,d] @@[ ctx]` hunk line.
#[must_use]
pub fn parse_diff_hunk_header(line: &str) -> Option<DiffHunkHeader> {
    let rest = line.strip_prefix("@@ ")?;
    let (old_tok, after_old) = rest.split_once(' ')?;
    let (new_tok, trailing) = after_old.split_once(" @@")?;
    let (old_start, old_count) = parse_range_spec(old_tok, '-')?;
    let (new_start, new_count) = parse_range_spec(new_tok, '+')?;
    let context = trailing.trim().to_owned();
    let label = if context.is_empty() {
        format!("Lines {old_start} to {new_start}")
    } else {
        format!("Lines {old_start} to {new_start} · {context}")
    };
    Some(DiffHunkHeader {
        old_start,
        old_count,
        new_start,
        new_count,
        context,
        label,
    })
}

/// Parses `(old_count, new_count)` from a standard `@@ -a[,b] +c[,d] @@` hunk header.
#[must_use]
pub fn parse_diff_hunk_counts(line: &str) -> Option<DiffHunkCounts> {
    let hdr = parse_diff_hunk_header(line)?;
    Some(DiffHunkCounts {
        old_count: hdr.old_count,
        new_count: hdr.new_count,
    })
}

/// Returns `true` when `lines[idx..idx+3]` begins a `--- ` / `+++ ` / `@@ ` file header transition.
#[must_use]
pub fn is_diff_file_header_transition<S: AsRef<str>>(lines: &[S], idx: usize) -> bool {
    idx + 2 < lines.len()
        && lines[idx].as_ref().starts_with("--- ")
        && lines[idx + 1].as_ref().starts_with("+++ ")
        && is_diff_hunk_header_with_space(lines[idx + 2].as_ref())
}

fn decrement_remaining(rem: u32) -> u32 {
    if rem > 0 && rem != u32::MAX {
        rem - 1
    } else {
        rem
    }
}

/// Classifies every line in a unified diff into add/del/hunk/file-header/context roles,
/// accurately distinguishing in-hunk `--- ` / `+++ ` deletions/additions from file headers.
#[must_use]
pub fn classify_diff_lines<S: AsRef<str>>(lines: &[S]) -> Vec<DiffLineRole> {
    let mut out = Vec::with_capacity(lines.len());
    let mut old_rem: u32 = 0;
    let mut new_rem: u32 = 0;

    for (idx, raw) in lines.iter().enumerate() {
        let line = raw.as_ref();
        let in_hunk = old_rem > 0 || new_rem > 0;
        if is_diff_file_boundary(line) || (in_hunk && is_diff_file_header_transition(lines, idx)) {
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
            DiffLineRole::Hunk
        } else if !in_hunk && (line.starts_with("--- ") || line.starts_with("+++ ")) {
            DiffLineRole::FileHeader
        } else if line.starts_with('+') {
            new_rem = decrement_remaining(new_rem);
            DiffLineRole::Add
        } else if line.starts_with('-') {
            old_rem = decrement_remaining(old_rem);
            DiffLineRole::Del
        } else {
            if in_hunk && line.starts_with(' ') {
                old_rem = decrement_remaining(old_rem);
                new_rem = decrement_remaining(new_rem);
            }
            DiffLineRole::Context
        };
        out.push(role);
    }

    out
}

/// Heuristically detects whether a fenced code block contains a unified diff.
#[must_use]
pub fn is_unified_diff(language: &str, code: &str) -> bool {
    let lang = language.trim().to_ascii_lowercase();
    if lang == "diff" || lang == "patch" {
        return true;
    }
    if !lang.is_empty() {
        return false;
    }
    let mut has_minus = false;
    let mut has_plus = false;
    for raw_line in code.lines().take(20) {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if is_diff_hunk_header_with_space(line) {
            return true;
        }
        if line.starts_with("--- ") {
            has_minus = true;
        }
        if line.starts_with("+++ ") {
            has_plus = true;
        }
    }
    has_minus && has_plus
}

/// Counts added and removed lines in a unified diff block.
#[must_use]
pub fn summarize_diff(code: &str) -> DiffSummary {
    let lines: Vec<&str> = code
        .lines()
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let roles = classify_diff_lines(&lines);
    let mut added = 0u32;
    let mut removed = 0u32;
    for role in roles {
        match role {
            DiffLineRole::Add => added = added.saturating_add(1),
            DiffLineRole::Del => removed = removed.saturating_add(1),
            DiffLineRole::Hunk | DiffLineRole::FileHeader | DiffLineRole::Context => {}
        }
    }
    DiffSummary { added, removed }
}
