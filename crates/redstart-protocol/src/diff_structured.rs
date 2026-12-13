//! Structured unified-diff table model projection shared between `redstart-protocol`,
//! `redstart-core` (`UniFFI`), Web UI, and Android.

use serde::{Deserialize, Serialize};

use crate::diff_domain::{is_diff_hunk_header, parse_diff_hunk_header};

/// Kind of a parsed row in a structured unified diff table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuredDiffRowKind {
    Hunk,
    Add,
    Del,
    Context,
    Meta,
}

/// One parsed row in a structured unified diff table (shared between Web and mobile renderers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredDiffRow {
    pub kind: StructuredDiffRowKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub sign: String,
    pub code: String,
    pub orig_line_idx: Option<usize>,
    pub shift_utf16: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_old_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_old_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_new_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_new_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_label: Option<String>,
}

/// Structured diff table model produced from unified diff patch lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredDiffModel {
    pub rows: Vec<StructuredDiffRow>,
    pub last_old_line: u32,
    pub last_new_line: u32,
    pub has_standard_hunks: bool,
    pub final_hunk_incomplete: bool,
}

#[derive(Default)]
struct StructuredCursor {
    old_ln: u32,
    new_ln: u32,
    hunk_old_rem: u32,
    hunk_new_rem: u32,
    last_old_line: u32,
    last_new_line: u32,
    has_standard_hunks: bool,
}

fn plain_row(
    kind: StructuredDiffRowKind,
    old_line: Option<u32>,
    new_line: Option<u32>,
    sign: &str,
    code: String,
    orig_line_idx: Option<usize>,
    shift_utf16: u32,
) -> StructuredDiffRow {
    StructuredDiffRow {
        kind,
        old_line,
        new_line,
        sign: sign.to_owned(),
        code,
        orig_line_idx,
        shift_utf16,
        hunk_old_start: None,
        hunk_old_count: None,
        hunk_new_start: None,
        hunk_new_count: None,
        hunk_label: None,
    }
}

fn parse_hunk_row(
    line: &str,
    orig_line_idx: Option<usize>,
    cur: &mut StructuredCursor,
) -> StructuredDiffRow {
    if let Some(hdr) = parse_diff_hunk_header(line) {
        cur.has_standard_hunks = true;
        cur.old_ln = hdr.old_start;
        cur.new_ln = hdr.new_start;
        cur.hunk_old_rem = hdr.old_count;
        cur.hunk_new_rem = hdr.new_count;
        if hdr.old_count == 0 {
            cur.last_old_line = cur.last_old_line.max(cur.old_ln);
        }
        if hdr.new_count == 0 {
            cur.last_new_line = cur.last_new_line.max(cur.new_ln);
        }
        StructuredDiffRow {
            kind: StructuredDiffRowKind::Hunk,
            old_line: None,
            new_line: None,
            sign: String::new(),
            code: hdr.label.clone(),
            orig_line_idx,
            shift_utf16: 0,
            hunk_old_start: Some(hdr.old_start),
            hunk_old_count: Some(hdr.old_count),
            hunk_new_start: Some(hdr.new_start),
            hunk_new_count: Some(hdr.new_count),
            hunk_label: Some(hdr.label),
        }
    } else {
        cur.hunk_old_rem = 0;
        cur.hunk_new_rem = 0;
        let mut row = plain_row(
            StructuredDiffRowKind::Hunk,
            None,
            None,
            "",
            line.to_owned(),
            orig_line_idx,
            0,
        );
        row.hunk_label = Some(line.to_owned());
        row
    }
}

/// Parses a single-file unified diff patch (already stripped of outer file headers) into a
/// structured row model with old/new line numbers and incomplete-hunk detection.
#[must_use]
pub fn parse_structured_diff_model<S: AsRef<str>>(
    lines: &[S],
    orig_indices: Option<&[usize]>,
) -> StructuredDiffModel {
    let mut cur = StructuredCursor::default();
    let mut rows = Vec::with_capacity(lines.len());

    for (idx, raw) in lines.iter().enumerate() {
        let line = raw.as_ref();
        let orig_line_idx = orig_indices.and_then(|arr| arr.get(idx).copied());
        if is_diff_hunk_header(line) {
            rows.push(parse_hunk_row(line, orig_line_idx, &mut cur));
        } else if line.starts_with("\\ No newline") {
            rows.push(plain_row(
                StructuredDiffRowKind::Meta,
                None,
                None,
                "",
                line.to_owned(),
                orig_line_idx,
                0,
            ));
        } else if let Some(rest) = line.strip_prefix('+') {
            cur.hunk_new_rem = cur.hunk_new_rem.saturating_sub(1);
            let cur_new = cur.new_ln;
            cur.new_ln = cur.new_ln.saturating_add(1);
            cur.last_new_line = cur_new;
            rows.push(plain_row(
                StructuredDiffRowKind::Add,
                None,
                Some(cur_new),
                "+",
                rest.to_owned(),
                orig_line_idx,
                1,
            ));
        } else if let Some(rest) = line.strip_prefix('-') {
            cur.hunk_old_rem = cur.hunk_old_rem.saturating_sub(1);
            let cur_old = cur.old_ln;
            cur.old_ln = cur.old_ln.saturating_add(1);
            cur.last_old_line = cur_old;
            rows.push(plain_row(
                StructuredDiffRowKind::Del,
                Some(cur_old),
                None,
                "-",
                rest.to_owned(),
                orig_line_idx,
                1,
            ));
        } else {
            cur.hunk_old_rem = cur.hunk_old_rem.saturating_sub(1);
            cur.hunk_new_rem = cur.hunk_new_rem.saturating_sub(1);
            let (code, shift_utf16) = match line.strip_prefix(' ') {
                Some(rest) => (rest.to_owned(), 1),
                None => (line.to_owned(), 0),
            };
            let cur_old = cur.old_ln;
            let cur_new = cur.new_ln;
            cur.old_ln = cur.old_ln.saturating_add(1);
            cur.new_ln = cur.new_ln.saturating_add(1);
            cur.last_old_line = cur_old;
            cur.last_new_line = cur_new;
            rows.push(plain_row(
                StructuredDiffRowKind::Context,
                Some(cur_old),
                Some(cur_new),
                " ",
                code,
                orig_line_idx,
                shift_utf16,
            ));
        }
    }

    let final_hunk_incomplete =
        cur.has_standard_hunks && (cur.hunk_old_rem > 0 || cur.hunk_new_rem > 0);
    StructuredDiffModel {
        rows,
        last_old_line: cur.last_old_line,
        last_new_line: cur.last_new_line,
        has_standard_hunks: cur.has_standard_hunks,
        final_hunk_incomplete,
    }
}
