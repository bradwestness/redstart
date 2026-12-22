//! Golden JSON contract tests validating `redstart-protocol` unified-menu, smart-launch,
//! unified-diff, and semantic code-fold rules against shared cross-platform fixtures.

use std::collections::{HashMap, HashSet};

use redstart_protocol::code_fold::{
    FoldRange, compute_hidden_rows, fold_comment_and_import_starts, fold_summary_label,
    fold_top_level_starts, normalize_fold_ranges, slice_and_rebase_folds,
};
use redstart_protocol::diff_domain::{
    DiffLineRole, classify_diff_lines, is_diff_file_boundary, is_diff_hunk_header,
    parse_diff_file_boundary, parse_diff_hunk_header, summarize_diff,
};
use redstart_protocol::diff_structured::{StructuredDiffRowKind, parse_structured_diff_model};
use redstart_protocol::unified_menu::{
    DEFAULT_RECENT_NON_LIVE_LIMIT, LaunchRepoLocationSummary, UnifiedMenuFilters,
    UnifiedRecentContext, UnifiedSessionSummary, filter_and_sort_unified_sessions_with_context,
    folder_name_from_cwd, format_short_age, format_unified_session_title, is_session_live,
    live_state_rank, normalize_repo_grouping_key, partition_unified_live_recent,
    pick_recommended_host_index, score_launch_location,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct UnifiedMenuFixture {
    live_rank_cases: Vec<LiveRankCase>,
    folder_name_cases: Vec<FolderNameCase>,
    title_cases: Vec<TitleCase>,
    short_age_cases: Vec<ShortAgeCase>,
    repo_grouping_cases: Vec<RepoGroupingCase>,
    launch_score_cases: Vec<LaunchScoreCase>,
    recommended_host_cases: Vec<RecommendedHostCase>,
    sessions: Vec<UnifiedSessionSummary>,
    filter_sort_cases: Vec<FilterSortCase>,
}

#[derive(Deserialize)]
struct LiveRankCase {
    has_active_turn: bool,
    live_state: Option<String>,
    expected_rank: u8,
    expected_live: bool,
}

#[derive(Deserialize)]
struct FolderNameCase {
    cwd: Option<String>,
    expected: String,
}

#[derive(Deserialize)]
struct TitleCase {
    title: Option<String>,
    cwd: Option<String>,
    session_id: String,
    expected: String,
}

#[derive(Deserialize)]
struct ShortAgeCase {
    epoch_secs: i64,
    now_ms: i64,
    expected: String,
}

#[derive(Deserialize)]
struct RepoGroupingCase {
    git_remote: Option<String>,
    fallback_name: String,
    expected: String,
}

#[derive(Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct LaunchScoreCase {
    online: bool,
    can_wake: bool,
    role: String,
    has_agents: bool,
    is_self: bool,
    expected: i32,
}

#[derive(Deserialize)]
struct RecommendedHostCase {
    locations: Vec<LaunchRepoLocationSummary>,
    preferred_agent_id: Option<String>,
    expected_host_id: Option<String>,
}

#[derive(Deserialize)]
struct FilterSortCase {
    name: String,
    filters: UnifiedMenuFilters,
    #[serde(default)]
    recent_limit: Option<usize>,
    #[serde(default)]
    active_session_id: Option<String>,
    #[serde(default)]
    active_agent_id: Option<String>,
    query: String,
    snippets: HashMap<String, String>,
    expected_ids: Vec<String>,
    expected_show_dividers: bool,
    expected_live_ids: Vec<String>,
    expected_recent_ids: Vec<String>,
}

#[derive(Deserialize)]
#[allow(clippy::struct_field_names)]
struct DiffAndFoldFixture {
    boundary_cases: Vec<BoundaryCase>,
    hunk_header_cases: Vec<HunkHeaderCase>,
    classify_cases: Vec<ClassifyCase>,
    structured_rows_cases: Vec<StructuredRowsCase>,
    fold_normalize_cases: Vec<FoldNormalizeCase>,
    fold_rebase_cases: Vec<FoldRebaseCase>,
    fold_visibility_cases: Vec<FoldVisibilityCase>,
    fold_label_cases: Vec<FoldLabelCase>,
}

#[derive(Deserialize)]
struct BoundaryCase {
    line: String,
    is_boundary: bool,
    path: Option<String>,
    old_path: Option<String>,
}

#[derive(Deserialize)]
struct HunkHeaderCase {
    line: String,
    is_hunk: bool,
    old_start: Option<u32>,
    old_count: Option<u32>,
    new_start: Option<u32>,
    new_count: Option<u32>,
    label: Option<String>,
}

#[derive(Deserialize)]
struct ClassifyCase {
    name: String,
    lines: Vec<String>,
    expected_roles: Vec<DiffLineRole>,
    expected_added: u32,
    expected_removed: u32,
}

#[derive(Deserialize)]
struct ExpectedRow {
    kind: StructuredDiffRowKind,
    old_line: Option<u32>,
    new_line: Option<u32>,
    sign: String,
    code: String,
    shift_utf16: u32,
    #[serde(default)]
    hunk_old_start: Option<u32>,
    #[serde(default)]
    hunk_old_count: Option<u32>,
    #[serde(default)]
    hunk_new_start: Option<u32>,
    #[serde(default)]
    hunk_new_count: Option<u32>,
}

#[derive(Deserialize)]
struct StructuredRowsCase {
    name: String,
    lines: Vec<String>,
    orig_indices: Vec<usize>,
    expected_has_standard_hunks: bool,
    expected_final_hunk_incomplete: bool,
    expected_last_old_line: u32,
    expected_last_new_line: u32,
    expected_rows: Vec<ExpectedRow>,
}

#[derive(Deserialize)]
struct FoldNormalizeCase {
    name: String,
    row_count: usize,
    raw_folds: Vec<[usize; 3]>,
    expected: Vec<[usize; 3]>,
}

#[derive(Deserialize)]
struct FoldRebaseCase {
    name: String,
    raw_folds: Vec<[usize; 3]>,
    orig_indices: Vec<Option<usize>>,
    expected: Vec<[usize; 3]>,
}

#[derive(Deserialize)]
struct FoldVisibilityCase {
    name: String,
    row_count: usize,
    folds: Vec<[usize; 3]>,
    collapsed_starts: Vec<usize>,
    expected_hidden: Vec<bool>,
    expected_top_level_starts: Vec<usize>,
    expected_comment_and_import_starts: Vec<usize>,
}

#[derive(Deserialize)]
struct FoldLabelCase {
    hidden_count: usize,
    kind: u32,
    expected: String,
}

fn to_fold_ranges(raw: &[[usize; 3]]) -> Vec<FoldRange> {
    raw.iter()
        .map(|&[start, end, kind]| FoldRange {
            start,
            end,
            kind: u32::try_from(kind).expect("u32 fold kind"),
        })
        .collect()
}

fn from_fold_ranges(folds: &[FoldRange]) -> Vec<[usize; 3]> {
    folds
        .iter()
        .map(|f| [f.start, f.end, f.kind as usize])
        .collect()
}

fn assert_unified_menu_formatting(fixture: &UnifiedMenuFixture) {
    for c in &fixture.live_rank_cases {
        assert_eq!(
            live_state_rank(c.has_active_turn, c.live_state.as_deref()),
            c.expected_rank
        );
        assert_eq!(
            is_session_live(c.has_active_turn, c.live_state.as_deref()),
            c.expected_live
        );
    }
    for c in &fixture.folder_name_cases {
        assert_eq!(folder_name_from_cwd(c.cwd.as_deref()), c.expected);
    }
    for c in &fixture.title_cases {
        assert_eq!(
            format_unified_session_title(c.title.as_deref(), c.cwd.as_deref(), &c.session_id),
            c.expected
        );
    }
    for c in &fixture.short_age_cases {
        assert_eq!(format_short_age(c.epoch_secs, c.now_ms), c.expected);
    }
}

fn assert_unified_menu_launch_and_filter(fixture: &UnifiedMenuFixture) {
    for c in &fixture.repo_grouping_cases {
        assert_eq!(
            normalize_repo_grouping_key(c.git_remote.as_deref(), &c.fallback_name),
            c.expected
        );
    }
    for c in &fixture.launch_score_cases {
        assert_eq!(
            score_launch_location(c.online, c.can_wake, &c.role, c.has_agents, c.is_self),
            c.expected
        );
    }
    for c in &fixture.recommended_host_cases {
        let picked = pick_recommended_host_index(&c.locations, c.preferred_agent_id.as_deref())
            .map(|idx| c.locations[idx].host_id.clone());
        assert_eq!(picked, c.expected_host_id);
    }
    for c in &fixture.filter_sort_cases {
        let filtered = filter_and_sort_unified_sessions_with_context(
            &fixture.sessions,
            &c.filters,
            &c.query,
            Some(&c.snippets),
            UnifiedRecentContext {
                active_session_id: c.active_session_id.as_deref(),
                active_agent_id: c.active_agent_id.as_deref(),
                recent_limit: c.recent_limit.unwrap_or(DEFAULT_RECENT_NON_LIVE_LIMIT),
            },
        );
        let ids: Vec<String> = filtered.iter().map(|s| s.session_id.clone()).collect();
        assert_eq!(ids, c.expected_ids, "case {}", c.name);

        let part = partition_unified_live_recent(&filtered, c.filters.tab);
        assert_eq!(
            part.show_dividers, c.expected_show_dividers,
            "dividers {}",
            c.name
        );
        let live_ids: Vec<String> = part.live.iter().map(|s| s.session_id.clone()).collect();
        let recent_ids: Vec<String> = part.recent.iter().map(|s| s.session_id.clone()).collect();
        assert_eq!(live_ids, c.expected_live_ids, "live {}", c.name);
        assert_eq!(recent_ids, c.expected_recent_ids, "recent {}", c.name);
    }
}

#[test]
fn unified_menu_golden_contract() {
    let fixture: UnifiedMenuFixture =
        serde_json::from_str(include_str!("fixtures/unified_menu_golden.json"))
            .expect("valid unified_menu_golden.json");
    assert_unified_menu_formatting(&fixture);
    assert_unified_menu_launch_and_filter(&fixture);
}

fn assert_diff_boundaries_and_classify(fixture: &DiffAndFoldFixture) {
    for c in &fixture.boundary_cases {
        assert_eq!(is_diff_file_boundary(&c.line), c.is_boundary);
        let parsed = parse_diff_file_boundary(&c.line);
        assert_eq!(parsed.as_ref().map(|b| b.path.clone()), c.path);
        assert_eq!(parsed.and_then(|b| b.old_path), c.old_path);
    }
    for c in &fixture.hunk_header_cases {
        assert_eq!(is_diff_hunk_header(&c.line), c.is_hunk);
        let parsed = parse_diff_hunk_header(&c.line);
        assert_eq!(parsed.as_ref().map(|h| h.old_start), c.old_start);
        assert_eq!(parsed.as_ref().map(|h| h.old_count), c.old_count);
        assert_eq!(parsed.as_ref().map(|h| h.new_start), c.new_start);
        assert_eq!(parsed.as_ref().map(|h| h.new_count), c.new_count);
        assert_eq!(parsed.map(|h| h.label), c.label);
    }
    for c in &fixture.classify_cases {
        assert_eq!(
            classify_diff_lines(&c.lines),
            c.expected_roles,
            "{}",
            c.name
        );
        let joined = c.lines.join("\n");
        let summary = summarize_diff(&joined);
        assert_eq!(summary.added, c.expected_added, "{}", c.name);
        assert_eq!(summary.removed, c.expected_removed, "{}", c.name);
    }
}

fn assert_structured_diff_rows(cases: &[StructuredRowsCase]) {
    for c in cases {
        let model = parse_structured_diff_model(&c.lines, Some(&c.orig_indices));
        assert_eq!(
            model.has_standard_hunks, c.expected_has_standard_hunks,
            "{}",
            c.name
        );
        assert_eq!(
            model.final_hunk_incomplete, c.expected_final_hunk_incomplete,
            "{}",
            c.name
        );
        assert_eq!(model.last_old_line, c.expected_last_old_line, "{}", c.name);
        assert_eq!(model.last_new_line, c.expected_last_new_line, "{}", c.name);
        assert_eq!(model.rows.len(), c.expected_rows.len(), "{}", c.name);
        for (actual, exp) in model.rows.iter().zip(c.expected_rows.iter()) {
            assert_eq!(actual.kind, exp.kind, "{}", c.name);
            assert_eq!(actual.old_line, exp.old_line, "{}", c.name);
            assert_eq!(actual.new_line, exp.new_line, "{}", c.name);
            assert_eq!(actual.sign, exp.sign, "{}", c.name);
            assert_eq!(actual.code, exp.code, "{}", c.name);
            assert_eq!(actual.shift_utf16, exp.shift_utf16, "{}", c.name);
            assert_eq!(actual.hunk_old_start, exp.hunk_old_start, "{}", c.name);
            assert_eq!(actual.hunk_old_count, exp.hunk_old_count, "{}", c.name);
            assert_eq!(actual.hunk_new_start, exp.hunk_new_start, "{}", c.name);
            assert_eq!(actual.hunk_new_count, exp.hunk_new_count, "{}", c.name);
        }
    }
}

fn assert_code_folds(fixture: &DiffAndFoldFixture) {
    for c in &fixture.fold_normalize_cases {
        let norm = normalize_fold_ranges(&to_fold_ranges(&c.raw_folds), c.row_count);
        assert_eq!(from_fold_ranges(&norm), c.expected, "{}", c.name);
    }
    for c in &fixture.fold_rebase_cases {
        let rebased = slice_and_rebase_folds(&to_fold_ranges(&c.raw_folds), &c.orig_indices);
        assert_eq!(from_fold_ranges(&rebased), c.expected, "{}", c.name);
    }
    for c in &fixture.fold_visibility_cases {
        let folds = to_fold_ranges(&c.folds);
        let collapsed: HashSet<usize> = c.collapsed_starts.iter().copied().collect();
        assert_eq!(
            compute_hidden_rows(c.row_count, &folds, &collapsed),
            c.expected_hidden,
            "{}",
            c.name
        );
        assert_eq!(
            fold_top_level_starts(&folds),
            c.expected_top_level_starts,
            "{}",
            c.name
        );
        assert_eq!(
            fold_comment_and_import_starts(&folds),
            c.expected_comment_and_import_starts,
            "{}",
            c.name
        );
    }
    for c in &fixture.fold_label_cases {
        assert_eq!(fold_summary_label(c.hidden_count, c.kind), c.expected);
    }
}

#[test]
fn diff_and_fold_golden_contract() {
    let fixture: DiffAndFoldFixture =
        serde_json::from_str(include_str!("fixtures/diff_and_fold_golden.json"))
            .expect("valid diff_and_fold_golden.json");
    assert_diff_boundaries_and_classify(&fixture);
    assert_structured_diff_rows(&fixture.structured_rows_cases);
    assert_code_folds(&fixture);
}
