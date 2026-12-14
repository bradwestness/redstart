//! Shared diff hunk-gap calculation and context expansion range math for mobile clients.

use super::diff_structured::{CoreStructuredDiffRow, CoreStructuredDiffRowKind};

const DIFF_EXPAND_STEP: i32 = 20;
const MAX_ALL_EXPAND_SPAN: i32 = 79;

/// Direction for expanding collapsed context lines between diff hunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreDiffExpandDirection {
    Up,
    Down,
    All,
}

/// Initial expandable context gap before a hunk row at `hunk_row_index`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreHunkGapInit {
    pub hunk_row_index: i32,
    pub gap_start: i32,
    pub gap_end: i32,
    pub delta: i32,
    pub is_first_hunk: bool,
}

/// Initial expandable footer state after the last complete hunk.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreBottomExpandInit {
    pub after_line: i32,
    pub delta: i32,
}

/// Inclusive 1-based line range `[start_line, end_line]` to fetch for a gap expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreDiffExpandRange {
    pub start_line: i32,
    pub end_line: i32,
}

fn effective_hunk_start(start: i32, count: Option<i32>) -> i32 {
    if count == Some(0) {
        start.saturating_add(1)
    } else {
        start
    }
}

/// Computes expandable context gaps before each hunk in `rows`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_build_initial_hunk_gaps(
    rows: Vec<CoreStructuredDiffRow>,
    use_old_side: bool,
) -> Vec<CoreHunkGapInit> {
    let mut gaps = Vec::new();
    let mut prev_old_end = 0_i32;
    let mut prev_new_end = 0_i32;
    let mut seen_hunk = false;
    for (idx, row) in rows.iter().enumerate() {
        if row.kind == CoreStructuredDiffRowKind::Hunk {
            if let (Some(h_old), Some(h_new)) = (row.hunk_old_start, row.hunk_new_start) {
                let eff_old = effective_hunk_start(h_old, row.hunk_old_count);
                let eff_new = effective_hunk_start(h_new, row.hunk_new_count);
                let target_start = if use_old_side { eff_old } else { eff_new };
                let prev_end = if use_old_side {
                    prev_old_end
                } else {
                    prev_new_end
                };
                let gap_start = if seen_hunk {
                    prev_end.saturating_add(1)
                } else {
                    1
                };
                let gap_end = target_start.saturating_sub(1);
                if gap_start >= 1
                    && gap_end >= gap_start
                    && let Ok(row_index) = i32::try_from(idx)
                {
                    gaps.push(CoreHunkGapInit {
                        hunk_row_index: row_index,
                        gap_start,
                        gap_end,
                        delta: eff_old.saturating_sub(eff_new),
                        is_first_hunk: !seen_hunk,
                    });
                }
            }
            if row.hunk_old_count == Some(0)
                && let Some(h_old) = row.hunk_old_start
            {
                prev_old_end = prev_old_end.max(h_old);
            }
            if row.hunk_new_count == Some(0)
                && let Some(h_new) = row.hunk_new_start
            {
                prev_new_end = prev_new_end.max(h_new);
            }
            seen_hunk = true;
        } else {
            if let Some(ol) = row.old_line {
                prev_old_end = ol;
            }
            if let Some(nl) = row.new_line {
                prev_new_end = nl;
            }
        }
    }
    gaps
}

/// Computes initial bottom-expansion state when the final standard hunk is complete.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_build_initial_bottom_expand(
    rows: Vec<CoreStructuredDiffRow>,
    use_old_side: bool,
) -> Option<CoreBottomExpandInit> {
    let mut has_standard_hunk = false;
    let mut last_old = 0_i32;
    let mut last_new = 0_i32;
    let mut old_rem = 0_i32;
    let mut new_rem = 0_i32;
    for row in &rows {
        match row.kind {
            CoreStructuredDiffRowKind::Hunk => {
                if let (Some(h_old), Some(h_new)) = (row.hunk_old_start, row.hunk_new_start) {
                    has_standard_hunk = true;
                    old_rem = row.hunk_old_count.unwrap_or(0);
                    new_rem = row.hunk_new_count.unwrap_or(0);
                    if row.hunk_old_count == Some(0) {
                        last_old = last_old.max(h_old);
                    }
                    if row.hunk_new_count == Some(0) {
                        last_new = last_new.max(h_new);
                    }
                } else {
                    old_rem = 0;
                    new_rem = 0;
                }
            }
            CoreStructuredDiffRowKind::Add => {
                old_rem = old_rem.max(0);
                if new_rem > 0 {
                    new_rem -= 1;
                }
                if let Some(nl) = row.new_line {
                    last_new = nl;
                }
            }
            CoreStructuredDiffRowKind::Del => {
                if old_rem > 0 {
                    old_rem -= 1;
                }
                if let Some(ol) = row.old_line {
                    last_old = ol;
                }
            }
            CoreStructuredDiffRowKind::Context => {
                if old_rem > 0 {
                    old_rem -= 1;
                }
                if new_rem > 0 {
                    new_rem -= 1;
                }
                if let Some(ol) = row.old_line {
                    last_old = ol;
                }
                if let Some(nl) = row.new_line {
                    last_new = nl;
                }
            }
            CoreStructuredDiffRowKind::Meta => {}
        }
    }
    if !has_standard_hunk || old_rem > 0 || new_rem > 0 {
        return None;
    }
    let after_line = if use_old_side { last_old } else { last_new };
    (after_line >= 0).then_some(CoreBottomExpandInit {
        after_line,
        delta: last_old.saturating_sub(last_new),
    })
}

/// Computes the 1-based inclusive line range to fetch for a hunk gap expansion.
#[uniffi::export]
#[must_use]
pub fn core_compute_gap_fetch_range(
    gap_start: i32,
    gap_end: i32,
    direction: CoreDiffExpandDirection,
) -> Option<CoreDiffExpandRange> {
    if gap_start < 1 || gap_end < gap_start {
        return None;
    }
    let (start_line, end_line) = match direction {
        CoreDiffExpandDirection::All => (
            gap_start,
            gap_end.min(gap_start.saturating_add(MAX_ALL_EXPAND_SPAN)),
        ),
        CoreDiffExpandDirection::Down => (
            gap_start,
            gap_end.min(gap_start.saturating_add(DIFF_EXPAND_STEP - 1)),
        ),
        CoreDiffExpandDirection::Up => (
            gap_start.max(gap_end.saturating_sub(DIFF_EXPAND_STEP - 1)),
            gap_end,
        ),
    };
    Some(CoreDiffExpandRange {
        start_line,
        end_line,
    })
}
