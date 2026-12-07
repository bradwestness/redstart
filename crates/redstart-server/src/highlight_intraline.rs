//! Host-computed word-level intraline diff highlights shared by Web UI and Android.
//!
//! Scans contiguous `-` / `+` replacement blocks within unified diff hunks and emits
//! UTF-16 `[start, len]` ranges relative to each raw diff line (including the leading
//! `-` / `+` sign so clients apply the exact same `shift = 1` used for semantic syntax spans).

use std::collections::HashMap;

use crate::highlight::utf16_units;
use crate::highlight_diff::{
    is_diff_file_boundary, is_file_header_transition, is_hunk_header, parse_hunk_counts,
};

/// Cap on deleted/added lines per replacement block to bound worst-case CPU time.
const MAX_INTRALINE_BLOCK_LINES: usize = 64;
/// Cap on UTF-8 bytes per individual line considered for intraline diffing.
const MAX_INTRALINE_LINE_BYTES: usize = 1_024;
/// Cap on tokens in the trimmed middle slice for full LCS DP.
const MAX_INTRALINE_TOKENS: usize = 160;
/// Cap on DP matrix cells (`m * n`) to guarantee tiny stack/heap footprint.
const MAX_DP_CELLS: usize = 8_192;
/// Maximum intraline highlight ranges emitted for a single line.
const MAX_RANGES_PER_LINE: usize = 64;
/// Minimum token similarity ratio (`2 * common / (a + b)`) required to pair unequal-length blocks.
const MIN_PAIR_SIMILARITY_NUM: usize = 35;
const MIN_PAIR_SIMILARITY_DEN: usize = 100;
/// Suppress intraline highlights when BOTH sides change more than 85% of non-whitespace units.
const MAX_NOISE_RATIO_NUM: u32 = 85;
const MAX_NOISE_RATIO_DEN: u32 = 100;

#[derive(Debug, Clone, Copy)]
struct WordTok<'a> {
    start_utf16: u32,
    len_utf16: u32,
    text: &'a str,
    is_ws: bool,
}

/// Computes per-line UTF-16 `[start, len]` intraline diff ranges across a unified diff.
///
/// Returns an empty `Vec` when no line has intraline ranges so `SemanticHighlight.intraline`
/// omits the field cleanly over JSON.
#[must_use]
pub(crate) fn compute_unified_diff_intraline(raw_lines: &[&str]) -> Vec<Vec<[u32; 2]>> {
    let mut out: Vec<Vec<[u32; 2]>> = vec![Vec::new(); raw_lines.len()];
    let mut old_rem: usize = 0;
    let mut new_rem: usize = 0;
    let mut del_run: Vec<usize> = Vec::new();
    let mut add_run: Vec<usize> = Vec::new();
    let mut any_ranges = false;

    for (idx, &line) in raw_lines.iter().enumerate() {
        if is_diff_file_boundary(line)
            || ((old_rem > 0 || new_rem > 0) && is_file_header_transition(raw_lines, idx))
        {
            any_ranges |= flush_block(&mut out, raw_lines, &mut del_run, &mut add_run);
            old_rem = 0;
            new_rem = 0;
        }
        if is_hunk_header(line) {
            any_ranges |= flush_block(&mut out, raw_lines, &mut del_run, &mut add_run);
            let (old_c, new_c) = parse_hunk_counts(line).unwrap_or((usize::MAX, usize::MAX));
            old_rem = old_c;
            new_rem = new_c;
            continue;
        }
        if old_rem == 0 && new_rem == 0 {
            continue;
        }
        if line.starts_with('-') {
            old_rem = old_rem.saturating_sub(1);
            if !add_run.is_empty() {
                any_ranges |= flush_block(&mut out, raw_lines, &mut del_run, &mut add_run);
            }
            del_run.push(idx);
        } else if line.starts_with('+') {
            new_rem = new_rem.saturating_sub(1);
            if del_run.is_empty() {
                continue;
            }
            add_run.push(idx);
        } else {
            if line.starts_with(' ') {
                old_rem = old_rem.saturating_sub(1);
                new_rem = new_rem.saturating_sub(1);
            }
            any_ranges |= flush_block(&mut out, raw_lines, &mut del_run, &mut add_run);
        }
    }
    any_ranges |= flush_block(&mut out, raw_lines, &mut del_run, &mut add_run);

    if any_ranges { out } else { Vec::new() }
}

fn flush_block(
    out: &mut [Vec<[u32; 2]>],
    raw_lines: &[&str],
    del_run: &mut Vec<usize>,
    add_run: &mut Vec<usize>,
) -> bool {
    if del_run.is_empty() || add_run.is_empty() {
        del_run.clear();
        add_run.clear();
        return false;
    }
    let mut emitted = false;
    if del_run.len() <= MAX_INTRALINE_BLOCK_LINES && add_run.len() <= MAX_INTRALINE_BLOCK_LINES {
        let pairs = pair_block_lines(raw_lines, del_run, add_run);
        for (del_idx, add_idx) in pairs {
            let old_body = raw_lines[del_idx].strip_prefix('-').unwrap_or("");
            let new_body = raw_lines[add_idx].strip_prefix('+').unwrap_or("");
            let (old_ranges, new_ranges) = diff_line_pair(old_body, new_body);
            if !old_ranges.is_empty() {
                out[del_idx] = old_ranges;
                emitted = true;
            }
            if !new_ranges.is_empty() {
                out[add_idx] = new_ranges;
                emitted = true;
            }
        }
    }
    del_run.clear();
    add_run.clear();
    emitted
}

fn pair_block_lines(
    raw_lines: &[&str],
    del_run: &[usize],
    add_run: &[usize],
) -> Vec<(usize, usize)> {
    if del_run.len() == add_run.len() {
        return del_run
            .iter()
            .copied()
            .zip(add_run.iter().copied())
            .collect();
    }
    let del_toks: Vec<Vec<&str>> = del_run
        .iter()
        .map(|&i| non_ws_tokens(raw_lines[i].strip_prefix('-').unwrap_or("")))
        .collect();
    let add_toks: Vec<Vec<&str>> = add_run
        .iter()
        .map(|&i| non_ws_tokens(raw_lines[i].strip_prefix('+').unwrap_or("")))
        .collect();

    let mut pairs = Vec::new();
    let mut next_add = 0usize;
    for (di, &del_idx) in del_run.iter().enumerate() {
        if next_add >= add_run.len() {
            break;
        }
        let mut best_ai: Option<usize> = None;
        let mut best_score = 0usize;
        let mut best_denom = 1usize;
        for (ai, add_t) in add_toks.iter().enumerate().skip(next_add) {
            let (num, den) = token_similarity(&del_toks[di], add_t);
            if num.saturating_mul(MIN_PAIR_SIMILARITY_DEN)
                >= den.saturating_mul(MIN_PAIR_SIMILARITY_NUM)
                && (best_ai.is_none()
                    || num.saturating_mul(best_denom) > best_score.saturating_mul(den))
            {
                best_ai = Some(ai);
                best_score = num;
                best_denom = den;
            }
        }
        if let Some(ai) = best_ai {
            pairs.push((del_idx, add_run[ai]));
            next_add = ai + 1;
        }
    }
    pairs
}

fn non_ws_tokens(body: &str) -> Vec<&str> {
    if body.len() > MAX_INTRALINE_LINE_BYTES {
        return Vec::new();
    }
    tokenize_words(body)
        .into_iter()
        .filter(|t| !t.is_ws)
        .take(MAX_INTRALINE_TOKENS)
        .map(|t| t.text)
        .collect()
}

fn token_similarity(a: &[&str], b: &[&str]) -> (usize, usize) {
    let denom = a.len().saturating_add(b.len());
    if denom == 0 {
        return (0, 1);
    }
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < a.len().saturating_sub(prefix)
        && suffix < b.len().saturating_sub(prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mut common = prefix.saturating_add(suffix);
    // Count shared middle tokens in O(|a_mid| + |b_mid|) via multiset frequencies.
    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];
    if !a_mid.is_empty() && !b_mid.is_empty() {
        let (small, large) = if a_mid.len() <= b_mid.len() {
            (a_mid, b_mid)
        } else {
            (b_mid, a_mid)
        };
        let mut counts: HashMap<&str, usize> = HashMap::with_capacity(small.len());
        for &tok in small {
            *counts.entry(tok).or_insert(0) += 1;
        }
        for &tok in large {
            if let Some(remaining) = counts.get_mut(tok)
                && *remaining > 0
            {
                *remaining -= 1;
                common += 1;
            }
        }
    }
    (common.saturating_mul(2), denom)
}

fn diff_line_pair(old_body: &str, new_body: &str) -> (Vec<[u32; 2]>, Vec<[u32; 2]>) {
    if old_body == new_body
        || old_body.len() > MAX_INTRALINE_LINE_BYTES
        || new_body.len() > MAX_INTRALINE_LINE_BYTES
    {
        return (Vec::new(), Vec::new());
    }
    let old_toks = tokenize_words(old_body);
    let new_toks = tokenize_words(new_body);
    if old_toks.is_empty() || new_toks.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut prefix = 0usize;
    while prefix < old_toks.len()
        && prefix < new_toks.len()
        && old_toks[prefix].text == new_toks[prefix].text
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_toks.len().saturating_sub(prefix)
        && suffix < new_toks.len().saturating_sub(prefix)
        && old_toks[old_toks.len() - 1 - suffix].text == new_toks[new_toks.len() - 1 - suffix].text
    {
        suffix += 1;
    }

    let old_mid_end = old_toks.len() - suffix;
    let new_mid_end = new_toks.len() - suffix;
    let mut old_changed = vec![false; old_toks.len()];
    let mut new_changed = vec![false; new_toks.len()];

    mark_middle_changes(
        &old_toks[prefix..old_mid_end],
        &new_toks[prefix..new_mid_end],
        &mut old_changed[prefix..old_mid_end],
        &mut new_changed[prefix..new_mid_end],
    );

    if is_noisy_rewrite(&old_toks, &old_changed) && is_noisy_rewrite(&new_toks, &new_changed) {
        return (Vec::new(), Vec::new());
    }

    let old_ranges = collect_shifted_ranges(&old_toks, &old_changed);
    let new_ranges = collect_shifted_ranges(&new_toks, &new_changed);
    (old_ranges, new_ranges)
}

fn mark_middle_changes(
    old_mid: &[WordTok<'_>],
    new_mid: &[WordTok<'_>],
    old_changed: &mut [bool],
    new_changed: &mut [bool],
) {
    if old_mid.is_empty() {
        new_changed.fill(true);
        return;
    }
    if new_mid.is_empty() {
        old_changed.fill(true);
        return;
    }
    if old_mid.len() > MAX_INTRALINE_TOKENS
        || new_mid.len() > MAX_INTRALINE_TOKENS
        || old_mid.len().saturating_mul(new_mid.len()) > MAX_DP_CELLS
    {
        old_changed.fill(true);
        new_changed.fill(true);
        return;
    }

    let rows = old_mid.len();
    let cols_len = new_mid.len();
    let stride = cols_len + 1;
    let mut dp = vec![0u16; (rows + 1) * stride];
    for row in (0..rows).rev() {
        for col in (0..cols_len).rev() {
            dp[row * stride + col] = if old_mid[row].text == new_mid[col].text {
                dp[(row + 1) * stride + (col + 1)].saturating_add(1)
            } else {
                dp[(row + 1) * stride + col].max(dp[row * stride + (col + 1)])
            };
        }
    }

    let mut row = 0usize;
    let mut col = 0usize;
    while row < rows && col < cols_len {
        if old_mid[row].text == new_mid[col].text {
            row += 1;
            col += 1;
        } else if dp[(row + 1) * stride + col] >= dp[row * stride + (col + 1)] {
            old_changed[row] = true;
            row += 1;
        } else {
            new_changed[col] = true;
            col += 1;
        }
    }
    while row < rows {
        old_changed[row] = true;
        row += 1;
    }
    while col < cols_len {
        new_changed[col] = true;
        col += 1;
    }
}

fn is_noisy_rewrite(toks: &[WordTok<'_>], changed: &[bool]) -> bool {
    let mut total_units = 0u32;
    let mut changed_units = 0u32;
    for (tok, &is_chg) in toks.iter().zip(changed.iter()) {
        if tok.is_ws {
            continue;
        }
        total_units = total_units.saturating_add(tok.len_utf16);
        if is_chg {
            changed_units = changed_units.saturating_add(tok.len_utf16);
        }
    }
    if total_units == 0 {
        return false;
    }
    u64::from(changed_units) * u64::from(MAX_NOISE_RATIO_DEN)
        > u64::from(total_units) * u64::from(MAX_NOISE_RATIO_NUM)
}

fn collect_shifted_ranges(toks: &[WordTok<'_>], changed: &[bool]) -> Vec<[u32; 2]> {
    let mut ranges: Vec<[u32; 2]> = Vec::new();
    for (tok, &is_chg) in toks.iter().zip(changed.iter()) {
        if !is_chg || tok.len_utf16 == 0 {
            continue;
        }
        // Shift +1 UTF-16 unit for the leading `-` / `+` diff prefix.
        let start = tok.start_utf16.saturating_add(1);
        if let Some(last) = ranges.last_mut()
            && last[0].saturating_add(last[1]) == start
        {
            last[1] = last[1].saturating_add(tok.len_utf16);
            continue;
        }
        if ranges.len() >= MAX_RANGES_PER_LINE {
            break;
        }
        ranges.push([start, tok.len_utf16]);
    }
    ranges
}

fn tokenize_words(input: &str) -> Vec<WordTok<'_>> {
    let mut toks = Vec::new();
    let mut iter = input.char_indices().peekable();
    let mut utf16_pos: u32 = 0;

    while let Some(&(start_byte, ch)) = iter.peek() {
        let is_word = ch.is_alphanumeric() || ch == '_';
        let is_ws = ch.is_whitespace();
        let mut end_byte = start_byte + ch.len_utf8();
        iter.next();

        if is_word {
            while let Some(&(idx, next_ch)) = iter.peek() {
                if next_ch.is_alphanumeric() || next_ch == '_' {
                    end_byte = idx + next_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
        } else if is_ws {
            while let Some(&(idx, next_ch)) = iter.peek() {
                if next_ch.is_whitespace() {
                    end_byte = idx + next_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
        }

        let slice = &input[start_byte..end_byte];
        let len_utf16 = utf16_units(slice);
        toks.push(WordTok {
            start_utf16: utf16_pos,
            len_utf16,
            text: slice,
            is_ws,
        });
        utf16_pos = utf16_pos.saturating_add(len_utf16);
    }
    toks
}

#[cfg(test)]
#[path = "highlight_intraline_tests.rs"]
mod tests;
