//! Shared client/protocol semantic code-folding normalization, diff-row rebasing, hidden-row
//! calculation, and fold summary labels.
//!
//! Matches the exact semantics shared across Web UI (`code_fold.ts`), Android
//! (`CodeFoldHelpers.kt`), and future iOS clients via `redstart-core` `UniFFI`.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use serde::{Deserialize, Serialize};

pub const FOLD_KIND_REGION: u32 = 0;
pub const FOLD_KIND_COMMENT: u32 = 1;
pub const FOLD_KIND_IMPORTS: u32 = 2;
pub const FOLD_KIND_HUNK: u32 = 3;
pub const MAX_CLIENT_FOLDS: usize = 2_048;

/// Inclusive 0-based foldable range (`start` stays visible, `start+1..=end` hides when collapsed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldRange {
    pub start: usize,
    pub end: usize,
    pub kind: u32,
}

/// Client-side fold tie-breaking priority (`HUNK > REGION > IMPORTS > COMMENT`).
#[must_use]
pub const fn fold_kind_priority(kind: u32) -> u8 {
    match kind {
        FOLD_KIND_HUNK => 4,
        FOLD_KIND_REGION => 3,
        FOLD_KIND_IMPORTS => 2,
        FOLD_KIND_COMMENT => 1,
        _ => 0,
    }
}

/// Validates, deduplicates, sorts, and enforces strict well-nestedness on client fold ranges.
#[must_use]
pub fn normalize_fold_ranges(raw_folds: &[FoldRange], row_count: usize) -> Vec<FoldRange> {
    if raw_folds.is_empty() || row_count < 2 {
        return Vec::new();
    }
    let mut valid: Vec<FoldRange> = raw_folds
        .iter()
        .take(MAX_CLIENT_FOLDS)
        .copied()
        .filter(|f| f.end > f.start && f.end < row_count)
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }
    valid.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| fold_kind_priority(b.kind).cmp(&fold_kind_priority(a.kind)))
            .then_with(|| b.end.cmp(&a.end))
    });

    let mut out = Vec::with_capacity(valid.len().min(MAX_CLIENT_FOLDS));
    let mut active_ends: Vec<usize> = Vec::new();
    let mut last_start: Option<usize> = None;

    for cand in valid {
        if last_start == Some(cand.start) {
            continue;
        }
        while active_ends.last().is_some_and(|&end| cand.start > end) {
            active_ends.pop();
        }
        if active_ends.last().is_some_and(|&end| cand.end > end) {
            continue;
        }
        out.push(cand);
        active_ends.push(cand.end);
        last_start = Some(cand.start);
        if out.len() >= MAX_CLIENT_FOLDS {
            break;
        }
    }
    out
}

/// Projects host raw-diff fold ranges onto a single file section's local 0-based unified rows.
#[must_use]
pub fn slice_and_rebase_folds(
    raw_folds: &[FoldRange],
    orig_line_indices: &[Option<usize>],
) -> Vec<FoldRange> {
    if raw_folds.is_empty() || orig_line_indices.len() < 2 {
        return Vec::new();
    }
    let mut orig_to_row: HashMap<usize, usize> = HashMap::with_capacity(orig_line_indices.len());
    for (row_idx, orig) in orig_line_indices.iter().enumerate() {
        if let Some(orig_idx) = *orig {
            orig_to_row.entry(orig_idx).or_insert(row_idx);
        }
    }
    let mut mapped = Vec::new();
    for f in raw_folds.iter().take(MAX_CLIENT_FOLDS) {
        if let (Some(&start_row), Some(&end_row)) =
            (orig_to_row.get(&f.start), orig_to_row.get(&f.end))
            && end_row > start_row
        {
            mapped.push(FoldRange {
                start: start_row,
                end: end_row,
                kind: f.kind,
            });
        }
    }
    normalize_fold_ranges(&mapped, orig_line_indices.len())
}

/// Computes per-row hidden flags in a single O(N) pass over normalized folds.
#[must_use]
pub fn compute_hidden_rows<S: BuildHasher>(
    row_count: usize,
    folds: &[FoldRange],
    collapsed_starts: &HashSet<usize, S>,
) -> Vec<bool> {
    let mut hidden = vec![false; row_count];
    if collapsed_starts.is_empty() || folds.is_empty() {
        return hidden;
    }
    let fold_by_start: HashMap<usize, FoldRange> = folds.iter().map(|&f| (f.start, f)).collect();
    let mut hidden_until: Option<usize> = None;
    for (i, slot) in hidden.iter_mut().enumerate() {
        if hidden_until.is_some_and(|until| i <= until) {
            *slot = true;
            continue;
        }
        if collapsed_starts.contains(&i)
            && let Some(f) = fold_by_start.get(&i)
        {
            hidden_until = Some(hidden_until.map_or(f.end, |cur| cur.max(f.end)));
        }
    }
    hidden
}

/// Returns the ordered list of top-level fold start rows (outermost non-overlapping ranges).
#[must_use]
pub fn fold_top_level_starts(folds: &[FoldRange]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut covered_until: Option<usize> = None;
    for f in folds {
        if covered_until.is_none_or(|until| f.start > until) {
            out.push(f.start);
            covered_until = Some(f.end);
        }
    }
    out
}

/// Returns the ordered list of comment and import fold start rows.
#[must_use]
pub fn fold_comment_and_import_starts(folds: &[FoldRange]) -> Vec<usize> {
    folds
        .iter()
        .filter(|f| f.kind == FOLD_KIND_COMMENT || f.kind == FOLD_KIND_IMPORTS)
        .map(|f| f.start)
        .collect()
}

/// Formats the canonical inline pill label for a collapsed fold block.
#[must_use]
pub fn fold_summary_label(hidden_count: usize, kind: u32) -> String {
    let noun = if hidden_count == 1 { "line" } else { "lines" };
    match kind {
        FOLD_KIND_COMMENT => format!("… {hidden_count} comment {noun}"),
        FOLD_KIND_IMPORTS => format!("… {hidden_count} import {noun}"),
        FOLD_KIND_HUNK => format!("… {hidden_count} {noun} hidden"),
        _ => format!("… {hidden_count} {noun}"),
    }
}
