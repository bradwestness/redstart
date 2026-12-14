//! `UniFFI` wrappers over `redstart_protocol::code_fold` for mobile code-folding parity.

use std::collections::HashSet;

use redstart_protocol::code_fold::{
    FoldRange, compute_hidden_rows, fold_comment_and_import_starts, fold_summary_label,
    fold_top_level_starts, normalize_fold_ranges, slice_and_rebase_folds,
};

use crate::workspace_api_models::CoreFoldRange;

fn to_proto_folds(folds: &[CoreFoldRange]) -> Vec<FoldRange> {
    folds
        .iter()
        .filter_map(|f| {
            Some(FoldRange {
                start: usize::try_from(f.start).ok()?,
                end: usize::try_from(f.end).ok()?,
                kind: u32::try_from(f.kind).unwrap_or(0),
            })
        })
        .collect()
}

fn from_proto_folds(folds: Vec<FoldRange>) -> Vec<CoreFoldRange> {
    folds
        .into_iter()
        .filter_map(|f| {
            Some(CoreFoldRange {
                start: i32::try_from(f.start).ok()?,
                end: i32::try_from(f.end).ok()?,
                kind: i32::try_from(f.kind).ok()?,
            })
        })
        .collect()
}

/// Validates, deduplicates, sorts, and enforces strict well-nestedness on fold ranges.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_normalize_fold_ranges(folds: Vec<CoreFoldRange>, row_count: i32) -> Vec<CoreFoldRange> {
    let Ok(rows) = usize::try_from(row_count) else {
        return Vec::new();
    };
    from_proto_folds(normalize_fold_ranges(&to_proto_folds(&folds), rows))
}

/// Remaps raw multi-file diff fold coordinates into a single file section's local 0-based rows.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_slice_and_rebase_folds(
    raw_folds: Vec<CoreFoldRange>,
    orig_line_indices: Vec<i32>,
) -> Vec<CoreFoldRange> {
    let orig: Vec<Option<usize>> = orig_line_indices
        .into_iter()
        .map(|i| usize::try_from(i).ok())
        .collect();
    from_proto_folds(slice_and_rebase_folds(&to_proto_folds(&raw_folds), &orig))
}

/// Returns the ordered list of visible 0-based row indices in a single O(N) pass.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_compute_visible_fold_indices(
    row_count: i32,
    folds: Vec<CoreFoldRange>,
    collapsed_starts: Vec<i32>,
) -> Vec<i32> {
    let Ok(rows) = usize::try_from(row_count) else {
        return Vec::new();
    };
    let collapsed: HashSet<usize> = collapsed_starts
        .into_iter()
        .filter_map(|i| usize::try_from(i).ok())
        .collect();
    let hidden = compute_hidden_rows(rows, &to_proto_folds(&folds), &collapsed);
    hidden
        .into_iter()
        .enumerate()
        .filter_map(|(idx, is_hidden)| (!is_hidden).then(|| i32::try_from(idx).ok()).flatten())
        .collect()
}

/// Returns the ordered list of outermost non-overlapping fold start rows.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fold_top_level_starts(folds: Vec<CoreFoldRange>) -> Vec<i32> {
    fold_top_level_starts(&to_proto_folds(&folds))
        .into_iter()
        .filter_map(|i| i32::try_from(i).ok())
        .collect()
}

/// Returns the ordered list of comment and import fold start rows.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fold_comment_and_import_starts(folds: Vec<CoreFoldRange>) -> Vec<i32> {
    fold_comment_and_import_starts(&to_proto_folds(&folds))
        .into_iter()
        .filter_map(|i| i32::try_from(i).ok())
        .collect()
}

/// Formats the canonical inline pill label for a collapsed fold block.
#[uniffi::export]
#[must_use]
pub fn core_fold_summary_label(hidden_count: i32, kind: i32) -> String {
    let count = usize::try_from(hidden_count.max(0)).unwrap_or(0);
    let kind_u32 = u32::try_from(kind.max(0)).unwrap_or(0);
    fold_summary_label(count, kind_u32)
}
