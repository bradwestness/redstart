//! `UniFFI` wrappers over `redstart_protocol::diff_domain` and structured diff/gap helpers.

use redstart_protocol::diff_domain::{
    DiffLineRole, classify_diff_lines, is_diff_file_boundary, is_diff_file_header_transition,
    is_diff_hunk_header, parse_diff_file_boundary_path, parse_diff_hunk_counts,
    parse_diff_hunk_header,
};

/// Row classification inside a structured unified diff table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreStructuredDiffRowKind {
    Hunk,
    Add,
    Del,
    Context,
    Meta,
}

/// One parsed row in a structured unified diff patch.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreStructuredDiffRow {
    pub kind: CoreStructuredDiffRowKind,
    pub old_line: Option<i32>,
    pub new_line: Option<i32>,
    pub sign: String,
    pub code: String,
    pub span_shift: i32,
    pub hunk_old_start: Option<i32>,
    pub hunk_old_count: Option<i32>,
    pub hunk_new_start: Option<i32>,
    pub hunk_new_count: Option<i32>,
}

/// One file section extracted from a multi-file unified diff, including original line indices
/// for slicing semantic highlights and rebasing fold ranges.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreDiffFileSection {
    pub path: String,
    pub patch: String,
    pub inferred_status: Option<String>,
    pub old_path: Option<String>,
    pub orig_line_indices: Vec<i32>,
}

fn is_skipped_diff_header_line(line: &str) -> bool {
    line.starts_with("index ")
        || line.starts_with("mode ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("old mode ")
        || line.starts_with("new mode ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
        || line.starts_with("similarity index ")
        || line.starts_with("dissimilarity index ")
        || line.starts_with("rename from ")
        || line.starts_with("copy from ")
}

fn extract_dest_path_header(line: &str) -> Option<&str> {
    line.strip_prefix("rename to ")
        .or_else(|| line.strip_prefix("copy to "))
        .filter(|s| !s.is_empty())
}

fn extract_source_path_header(line: &str) -> Option<&str> {
    line.strip_prefix("rename from ")
        .or_else(|| line.strip_prefix("copy from "))
        .filter(|s| !s.is_empty())
}

fn infer_status_from_header(line: &str) -> Option<&'static str> {
    if line.starts_with("new file mode ") {
        Some("A")
    } else if line.starts_with("deleted file mode ") {
        Some("D")
    } else if line.starts_with("rename from ") || line.starts_with("rename to ") {
        Some("R")
    } else if line.starts_with("copy from ") || line.starts_with("copy to ") {
        Some("C")
    } else {
        None
    }
}

fn decrement_hunk_rem(rem: u32) -> u32 {
    if rem > 0 && rem != u32::MAX {
        rem - 1
    } else {
        rem
    }
}

fn flush_diff_section(
    sections: &mut Vec<CoreDiffFileSection>,
    current_path: &mut Option<String>,
    current_status: &mut Option<String>,
    current_old_path: &mut Option<String>,
    current_lines: &mut Vec<&str>,
    current_indices: &mut Vec<i32>,
) {
    if let Some(path) = current_path.take() {
        sections.push(CoreDiffFileSection {
            path,
            patch: current_lines.join("\n"),
            inferred_status: current_status.take(),
            old_path: current_old_path.take(),
            orig_line_indices: std::mem::take(current_indices),
        });
        current_lines.clear();
    }
}

fn advance_hunk_rem(line: &str, in_hunk: bool, old_rem: &mut u32, new_rem: &mut u32) {
    if is_diff_hunk_header(line) {
        if let Some(counts) = parse_diff_hunk_counts(line) {
            *old_rem = counts.old_count;
            *new_rem = counts.new_count;
        } else {
            *old_rem = u32::MAX;
            *new_rem = u32::MAX;
        }
    } else if line.starts_with('+') {
        *new_rem = decrement_hunk_rem(*new_rem);
    } else if line.starts_with('-') {
        *old_rem = decrement_hunk_rem(*old_rem);
    } else if in_hunk && line.starts_with(' ') {
        *old_rem = decrement_hunk_rem(*old_rem);
        *new_rem = decrement_hunk_rem(*new_rem);
    }
}

/// Splits a multi-file unified diff into per-file sections with original line index mappings.
#[uniffi::export]
#[must_use]
pub fn core_split_unified_diff_by_file(raw_diff: &str) -> Vec<CoreDiffFileSection> {
    if raw_diff.trim().is_empty() {
        return Vec::new();
    }
    let raw_lines: Vec<&str> = raw_diff
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut old_rem: u32 = 0;
    let mut new_rem: u32 = 0;
    let mut sections: Vec<CoreDiffFileSection> = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_old_path: Option<String> = None;
    let mut current_status: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();
    let mut current_indices: Vec<i32> = Vec::new();

    let last_idx = raw_lines.len().saturating_sub(1);
    for (idx, &line) in raw_lines.iter().enumerate() {
        let in_hunk_before = old_rem > 0 || new_rem > 0;
        if is_diff_file_boundary(line)
            || (in_hunk_before && is_diff_file_header_transition(&raw_lines, idx))
        {
            old_rem = 0;
            new_rem = 0;
        }
        if is_diff_file_boundary(line) {
            flush_diff_section(
                &mut sections,
                &mut current_path,
                &mut current_status,
                &mut current_old_path,
                &mut current_lines,
                &mut current_indices,
            );
            current_path = Some(parse_diff_file_boundary_path(line));
            continue;
        }
        let in_hunk = old_rem > 0 || new_rem > 0;
        if !in_hunk {
            if let Some(st) = infer_status_from_header(line) {
                current_status = Some(st.to_owned());
            }
            if let Some(src) = extract_source_path_header(line) {
                current_old_path = Some(src.to_owned());
            }
            if let Some(dest) = extract_dest_path_header(line) {
                current_path = Some(dest.to_owned());
                continue;
            }
            if is_skipped_diff_header_line(line) {
                continue;
            }
        }
        if line.is_empty() && idx == last_idx {
            continue;
        }
        if current_path.is_none() {
            current_path = Some("diff".to_owned());
        }
        advance_hunk_rem(line, in_hunk, &mut old_rem, &mut new_rem);
        current_lines.push(line);
        if let Ok(i) = i32::try_from(idx) {
            current_indices.push(i);
        }
    }
    flush_diff_section(
        &mut sections,
        &mut current_path,
        &mut current_status,
        &mut current_old_path,
        &mut current_lines,
        &mut current_indices,
    );
    sections
}

fn plain_row(
    kind: CoreStructuredDiffRowKind,
    old_line: Option<i32>,
    new_line: Option<i32>,
    sign: &str,
    code: String,
    span_shift: i32,
) -> CoreStructuredDiffRow {
    CoreStructuredDiffRow {
        kind,
        old_line,
        new_line,
        sign: sign.to_owned(),
        code,
        span_shift,
        hunk_old_start: None,
        hunk_old_count: None,
        hunk_new_start: None,
        hunk_new_count: None,
    }
}

fn parse_hunk_row_core(
    line: &str,
    old_line: &mut i32,
    new_line: &mut i32,
    has_hunk: &mut bool,
) -> CoreStructuredDiffRow {
    if let Some(hdr) = parse_diff_hunk_header(line) {
        *old_line = i32::try_from(hdr.old_start).unwrap_or(i32::MAX);
        *new_line = i32::try_from(hdr.new_start).unwrap_or(i32::MAX);
        *has_hunk = true;
        let mut row = plain_row(
            CoreStructuredDiffRowKind::Hunk,
            None,
            None,
            "",
            hdr.label,
            0,
        );
        row.hunk_old_start = Some(*old_line);
        row.hunk_old_count = Some(i32::try_from(hdr.old_count).unwrap_or(i32::MAX));
        row.hunk_new_start = Some(*new_line);
        row.hunk_new_count = Some(i32::try_from(hdr.new_count).unwrap_or(i32::MAX));
        row
    } else {
        plain_row(
            CoreStructuredDiffRowKind::Hunk,
            None,
            None,
            "",
            line.to_owned(),
            0,
        )
    }
}

/// Parses a single-file unified diff patch into structured display rows.
#[uniffi::export]
#[must_use]
pub fn core_parse_structured_diff_rows(patch: &str) -> Vec<CoreStructuredDiffRow> {
    if patch.trim().is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = patch
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let roles = classify_diff_lines(&lines);
    let mut old_line: i32 = 0;
    let mut new_line: i32 = 0;
    let mut has_hunk = false;
    let mut out = Vec::with_capacity(lines.len());

    for (&line, &raw_role) in lines.iter().zip(roles.iter()) {
        let role = if line.starts_with("\\ No newline") {
            DiffLineRole::Context
        } else {
            raw_role
        };
        if role == DiffLineRole::Hunk {
            out.push(parse_hunk_row_core(
                line,
                &mut old_line,
                &mut new_line,
                &mut has_hunk,
            ));
        } else if line.starts_with("\\ No newline") || role == DiffLineRole::FileHeader {
            out.push(plain_row(
                CoreStructuredDiffRowKind::Meta,
                None,
                None,
                "",
                line.to_owned(),
                0,
            ));
        } else if role == DiffLineRole::Add {
            let nl = has_hunk.then(|| {
                let cur = new_line;
                new_line = new_line.saturating_add(1);
                cur
            });
            out.push(plain_row(
                CoreStructuredDiffRowKind::Add,
                None,
                nl,
                "+",
                line.strip_prefix('+').unwrap_or(line).to_owned(),
                1,
            ));
        } else if role == DiffLineRole::Del {
            let ol = has_hunk.then(|| {
                let cur = old_line;
                old_line = old_line.saturating_add(1);
                cur
            });
            out.push(plain_row(
                CoreStructuredDiffRowKind::Del,
                ol,
                None,
                "-",
                line.strip_prefix('-').unwrap_or(line).to_owned(),
                1,
            ));
        } else {
            let (code, shift) = match line.strip_prefix(' ') {
                Some(rest) => (rest.to_owned(), 1),
                None => (line.to_owned(), 0),
            };
            let ol = (old_line > 0).then(|| {
                let cur = old_line;
                old_line = old_line.saturating_add(1);
                cur
            });
            let nl = (new_line > 0).then(|| {
                let cur = new_line;
                new_line = new_line.saturating_add(1);
                cur
            });
            out.push(plain_row(
                CoreStructuredDiffRowKind::Context,
                ol,
                nl,
                " ",
                code,
                shift,
            ));
        }
    }
    out
}
