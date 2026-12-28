//! Host-computed semantic code folding ranges shared across Web UI and Android.
//!
//! Emits sorted, strictly well-nested 0-based inclusive `[start_line, end_line, kind]` ranges
//! using the already-lexed `syntect` semantic token spans plus lightweight structural and
//! indentation rules. Clients keep `start_line` visible and hide `(start_line + 1)..=end_line`.

use crate::highlight::{MAX_LINE_TOKENIZE_BYTES, SYNTAX_SET, fold_kind};
use crate::highlight_dialects::resolve_syntax;
use crate::highlight_diff::{
    extract_diff_header_path, is_diff_file_boundary, is_file_header_transition, is_hunk_header,
    parse_hunk_counts,
};
use crate::highlight_folds_lang::{
    collect_comment_runs, collect_import_runs, collect_markdown_folds, collect_region_markers,
    collect_toml_folds, collect_xml_tag_folds, is_comment_only_line, is_in_ignored_span,
};

/// Maximum number of fold ranges emitted for a single document.
const MAX_FOLDS_PER_DOC: usize = 2_048;
/// Maximum delimiter/tag/heading nesting depth tracked during scanning.
pub(crate) const MAX_FOLD_STACK_DEPTH: usize = 128;
/// Minimum hidden lines (`end - start`) for code/comment/import folds.
pub(crate) const MIN_FOLD_SPAN: usize = 2;

/// Computes normalized semantic fold ranges for a plain source document.
#[must_use]
pub(crate) fn compute_source_folds(
    language: &str,
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
) -> Vec<[u32; 3]> {
    if raw_lines.len() < 3 {
        return Vec::new();
    }
    let mut raw: Vec<[usize; 3]> = Vec::new();
    match language {
        "Markdown" | "Terrane Spec" => collect_markdown_folds(raw_lines, &mut raw),
        "TOML" => {
            collect_toml_folds(raw_lines, &mut raw);
            collect_comment_runs(raw_lines, spans, &mut raw);
        }
        "HTML" | "XML" => {
            collect_xml_tag_folds(raw_lines, spans, &mut raw);
            collect_comment_runs(raw_lines, spans, &mut raw);
        }
        "Python" | "YAML" | "Makefile" => {
            collect_indentation_folds(raw_lines, spans, &mut raw);
            collect_delimiter_folds(raw_lines, spans, &mut raw);
            collect_comment_runs(raw_lines, spans, &mut raw);
            if language == "Python" {
                collect_import_runs(raw_lines, spans, &mut raw);
            }
            collect_region_markers(raw_lines, spans, &mut raw);
        }
        _ => {
            let before = raw.len();
            collect_delimiter_folds(raw_lines, spans, &mut raw);
            let delimiter_added = raw.len() > before;
            if !delimiter_added || matches!(language, "Ruby" | "Lua" | "Shell" | "SQL") {
                collect_indentation_folds(raw_lines, spans, &mut raw);
            }
            collect_comment_runs(raw_lines, spans, &mut raw);
            if !matches!(language, "SQL" | "JSON" | "CSS" | "Plain Text") {
                collect_import_runs(raw_lines, spans, &mut raw);
            }
            collect_region_markers(raw_lines, spans, &mut raw);
        }
    }
    normalize_folds(raw, raw_lines.len())
}

/// Computes normalized semantic fold ranges for a unified diff (hunks + projected code blocks).
#[must_use]
pub(crate) fn compute_unified_diff_folds(
    path_hint: Option<&str>,
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
) -> Vec<[u32; 3]> {
    if raw_lines.len() < 2 {
        return Vec::new();
    }
    let hunks = collect_diff_hunks(path_hint, raw_lines);
    let mut raw_folds: Vec<[usize; 3]> = Vec::new();
    for (h_start, h_end, lang) in hunks {
        if h_end > h_start {
            raw_folds.push([h_start, h_end, fold_kind::HUNK as usize]);
        }
        collect_hunk_projected_folds(h_start, h_end, lang, raw_lines, spans, &mut raw_folds);
    }
    normalize_folds(raw_folds, raw_lines.len())
}

fn collect_diff_hunks(
    path_hint: Option<&str>,
    raw_lines: &[&str],
) -> Vec<(usize, usize, &'static str)> {
    let mut active_lang = resolve_syntax(&SYNTAX_SET, None, path_hint, "").display_name;
    let mut old_rem: usize = 0;
    let mut new_rem: usize = 0;
    let mut active_hunk_start: Option<usize> = None;
    let mut active_hunk_lang: &'static str = active_lang;
    let mut hunks: Vec<(usize, usize, &'static str)> = Vec::new();

    for (idx, &line) in raw_lines.iter().enumerate() {
        if is_diff_file_boundary(line)
            || ((old_rem > 0 || new_rem > 0) && is_file_header_transition(raw_lines, idx))
        {
            if let Some(h_start) = active_hunk_start.take()
                && idx > h_start + 1
            {
                hunks.push((h_start, idx - 1, active_hunk_lang));
            }
            old_rem = 0;
            new_rem = 0;
        }
        if is_hunk_header(line) {
            if let Some(h_start) = active_hunk_start.take()
                && idx > h_start + 1
            {
                hunks.push((h_start, idx - 1, active_hunk_lang));
            }
            let (old_c, new_c) = parse_hunk_counts(line).unwrap_or((usize::MAX, usize::MAX));
            old_rem = old_c;
            new_rem = new_c;
            active_hunk_start = Some(idx);
            active_hunk_lang = active_lang;
            continue;
        }
        if old_rem == 0 && new_rem == 0 {
            if let Some(next_path) = extract_diff_header_path(line) {
                active_lang = resolve_syntax(&SYNTAX_SET, None, Some(next_path), "").display_name;
            }
            continue;
        }
        if line.starts_with('+') {
            new_rem = new_rem.saturating_sub(1);
        } else if line.starts_with('-') {
            old_rem = old_rem.saturating_sub(1);
        } else if line.starts_with(' ') {
            old_rem = old_rem.saturating_sub(1);
            new_rem = new_rem.saturating_sub(1);
        }
        if old_rem == 0
            && new_rem == 0
            && let Some(h_start) = active_hunk_start.take()
            && idx > h_start
        {
            hunks.push((h_start, idx, active_hunk_lang));
        }
    }
    if let Some(h_start) = active_hunk_start
        && raw_lines.len() > h_start + 1
    {
        let mut h_end = raw_lines.len() - 1;
        while h_end > h_start && raw_lines[h_end].is_empty() {
            h_end -= 1;
        }
        if h_end > h_start {
            hunks.push((h_start, h_end, active_hunk_lang));
        }
    }
    hunks
}

fn collect_hunk_projected_folds(
    h_start: usize,
    h_end: usize,
    lang: &str,
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
    out: &mut Vec<[usize; 3]>,
) {
    if h_end <= h_start + MIN_FOLD_SPAN {
        return;
    }
    let mut new_indices = Vec::new();
    let mut new_lines = Vec::new();
    let mut new_spans = Vec::new();
    let mut old_indices = Vec::new();
    let mut old_lines = Vec::new();
    let mut old_spans = Vec::new();

    for (idx, &line) in raw_lines
        .iter()
        .enumerate()
        .take(h_end + 1)
        .skip(h_start + 1)
    {
        let line_spans = spans.get(idx).map_or(&[][..], Vec::as_slice);
        if let Some(rest) = line.strip_prefix('+') {
            new_indices.push(idx);
            new_lines.push(rest);
            new_spans.push(shift_spans_left(line_spans, 1));
        } else if let Some(rest) = line.strip_prefix('-') {
            old_indices.push(idx);
            old_lines.push(rest);
            old_spans.push(shift_spans_left(line_spans, 1));
        } else if let Some(rest) = line.strip_prefix(' ') {
            let shifted = shift_spans_left(line_spans, 1);
            new_indices.push(idx);
            new_lines.push(rest);
            new_spans.push(shifted.clone());
            old_indices.push(idx);
            old_lines.push(rest);
            old_spans.push(shifted);
        }
    }

    for [ps, pe, kind] in compute_source_folds(lang, &new_lines, &new_spans) {
        let (Some(&rs), Some(&re)) = (new_indices.get(ps as usize), new_indices.get(pe as usize))
        else {
            continue;
        };
        if rs > h_start && re <= h_end && re >= rs + MIN_FOLD_SPAN {
            out.push([rs, re, kind as usize]);
        }
    }

    for [ps, pe, kind] in compute_source_folds(lang, &old_lines, &old_spans) {
        let (Some(&rs), Some(&re)) = (old_indices.get(ps as usize), old_indices.get(pe as usize))
        else {
            continue;
        };
        if rs > h_start
            && re <= h_end
            && re >= rs + MIN_FOLD_SPAN
            && raw_lines[rs..=re].iter().all(|l| l.starts_with('-'))
        {
            out.push([rs, re, kind as usize]);
        }
    }
}

fn shift_spans_left(spans: &[[u32; 3]], shift: u32) -> Vec<[u32; 3]> {
    let mut out = Vec::with_capacity(spans.len());
    for &[start, len, kind] in spans {
        if start < shift {
            let overlap = shift - start;
            if len > overlap {
                out.push([0, len - overlap, kind]);
            }
        } else {
            out.push([start - shift, len, kind]);
        }
    }
    out
}

fn collect_delimiter_folds(raw_lines: &[&str], spans: &[Vec<[u32; 3]>], out: &mut Vec<[usize; 3]>) {
    let mut stack: Vec<(u8, usize)> = Vec::new();
    for (line_idx, &line) in raw_lines.iter().enumerate() {
        if line.is_empty() || line.len() > MAX_LINE_TOKENIZE_BYTES {
            continue;
        }
        let line_spans = spans.get(line_idx).map_or(&[][..], Vec::as_slice);
        let mut events: Vec<(bool, u8)> = Vec::new();
        let mut span_cursor = 0usize;
        let mut utf16_pos = 0u32;

        for ch in line.chars() {
            let ch_u16 = u32::try_from(ch.len_utf16()).unwrap_or(1);
            let ignored = is_in_ignored_span(line_spans, &mut span_cursor, utf16_pos);
            utf16_pos = utf16_pos.saturating_add(ch_u16);
            if ignored {
                continue;
            }
            match ch {
                '{' | '[' | '(' => events.push((true, ch as u8)),
                '}' => events.push((false, b'{')),
                ']' => events.push((false, b'[')),
                ')' => events.push((false, b'(')),
                _ => {}
            }
        }

        let line_reopens = events.iter().any(|&(is_open, _)| is_open);
        for &(is_open, delim) in &events {
            if is_open {
                if stack.len() < MAX_FOLD_STACK_DEPTH {
                    stack.push((delim, line_idx));
                }
            } else if let Some(pos) = stack.iter().rposition(|&(d, _)| d == delim) {
                let (_, open_line) = stack[pos];
                stack.truncate(pos);
                let end_line = if line_reopens && line_idx > open_line + 1 {
                    line_idx - 1
                } else {
                    line_idx
                };
                if end_line >= open_line + MIN_FOLD_SPAN {
                    out.push([open_line, end_line, fold_kind::REGION as usize]);
                }
            }
        }
    }
}

fn collect_indentation_folds(
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
    out: &mut Vec<[usize; 3]>,
) {
    // Each stack entry tracks `(indent, start_line, end_line)`.
    let mut stack: Vec<(usize, usize, usize)> = Vec::new();

    for (idx, &line) in raw_lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_spans = spans.get(idx).map_or(&[][..], Vec::as_slice);
        let indent = leading_indent_width(line);
        if is_comment_only_line(line, line_spans) {
            // Only extend ancestor blocks strictly enclosing this comment's indentation.
            for entry in &mut stack {
                if indent > entry.0 {
                    entry.2 = idx;
                } else {
                    break;
                }
            }
            continue;
        }
        while let Some(&(top_indent, start_line, end_line)) = stack.last() {
            if indent <= top_indent {
                stack.pop();
                if end_line >= start_line + MIN_FOLD_SPAN {
                    out.push([start_line, end_line, fold_kind::REGION as usize]);
                }
            } else {
                break;
            }
        }
        for entry in &mut stack {
            entry.2 = idx;
        }
        if stack.len() < MAX_FOLD_STACK_DEPTH {
            stack.push((indent, idx, idx));
        }
    }

    while let Some((_, start_line, end_line)) = stack.pop() {
        if end_line >= start_line + MIN_FOLD_SPAN {
            out.push([start_line, end_line, fold_kind::REGION as usize]);
        }
    }
}

fn leading_indent_width(line: &str) -> usize {
    let mut width = 0usize;
    for b in line.bytes() {
        match b {
            b' ' => width += 1,
            b'\t' => width += 4,
            _ => break,
        }
    }
    width
}

fn fold_kind_priority(kind: usize) -> u8 {
    match u32::try_from(kind).unwrap_or(fold_kind::REGION) {
        fold_kind::HUNK => 4,
        fold_kind::IMPORTS => 3,
        fold_kind::REGION => 2,
        fold_kind::COMMENT => 1,
        _ => 0,
    }
}

/// Deduplicates, sorts, enforces strict well-nestedness, and caps fold ranges.
fn normalize_folds(mut raw: Vec<[usize; 3]>, line_count: usize) -> Vec<[u32; 3]> {
    raw.retain(|&[s, e, kind]| {
        let min_span = if u32::try_from(kind).ok() == Some(fold_kind::HUNK) {
            1
        } else {
            MIN_FOLD_SPAN
        };
        e < line_count && e >= s.saturating_add(min_span)
    });
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by(|a, b| {
        a[0].cmp(&b[0])
            .then_with(|| fold_kind_priority(b[2]).cmp(&fold_kind_priority(a[2])))
            .then_with(|| b[1].cmp(&a[1]))
    });

    let mut result: Vec<[u32; 3]> = Vec::with_capacity(raw.len().min(MAX_FOLDS_PER_DOC));
    let mut active_ends: Vec<usize> = Vec::new();
    let mut last_start: Option<usize> = None;

    for [s, e, kind] in raw {
        if last_start == Some(s) {
            continue;
        }
        while active_ends.last().is_some_and(|&top_end| s > top_end) {
            active_ends.pop();
        }
        if active_ends.last().is_some_and(|&parent_end| e > parent_end) {
            continue;
        }
        let (Ok(s32), Ok(e32), Ok(k32)) = (u32::try_from(s), u32::try_from(e), u32::try_from(kind))
        else {
            continue;
        };
        result.push([s32, e32, k32]);
        active_ends.push(e);
        last_start = Some(s);
        if result.len() >= MAX_FOLDS_PER_DOC {
            break;
        }
    }
    result
}

#[cfg(test)]
#[path = "highlight_folds_tests.rs"]
mod tests;
