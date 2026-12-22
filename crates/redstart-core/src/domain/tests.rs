//! Unit tests for `redstart-core`'s shared mobile domain wrappers and reducers.

use serde_json::json;

use super::*;
use crate::api::CoreTurnTelemetry;
use crate::workspace_api_models::CoreFoldRange;

#[test]
fn code_fold_wrappers_normalize_rebase_and_compute_visible_indices() {
    let raw = vec![
        CoreFoldRange {
            start: 1,
            end: 5,
            kind: 0,
        },
        CoreFoldRange {
            start: 2,
            end: 4,
            kind: 1,
        },
        CoreFoldRange {
            start: 3,
            end: 6,
            kind: 0,
        }, // crosses outer end=5 -> dropped
    ];
    let norm = core_normalize_fold_ranges(raw, 8);
    assert_eq!(norm.len(), 2);
    assert_eq!(core_fold_top_level_starts(norm.clone()), vec![1]);
    assert_eq!(core_fold_comment_and_import_starts(norm.clone()), vec![2]);
    assert_eq!(
        core_compute_visible_fold_indices(8, norm, vec![1]),
        vec![0, 1, 6, 7]
    );
    assert_eq!(core_fold_summary_label(1, 1), "… 1 comment line");
    assert_eq!(core_fold_summary_label(3, 3), "… 3 lines hidden");
}

#[test]
fn unified_menu_filtering_sorting_and_smart_launch_helpers_work() {
    let sessions = vec![
        CoreUnifiedMenuSessionInput {
            host_id: "h1".into(),
            host_name: "bazzite".into(),
            is_self: true,
            agent_id: "claude".into(),
            agent_label: "Claude".into(),
            session_id: "s-old".into(),
            title: Some("Old".into()),
            cwd: Some("/repo/app".into()),
            updated_at: 100,
            pinned: false,
            archived: false,
            has_active_turn: false,
            live_state: None,
        },
        CoreUnifiedMenuSessionInput {
            host_id: "h1".into(),
            host_name: "bazzite".into(),
            is_self: true,
            agent_id: "claude".into(),
            agent_label: "Claude".into(),
            session_id: "s-live".into(),
            title: Some("Active".into()),
            cwd: Some("/repo/app".into()),
            updated_at: 50,
            pinned: false,
            archived: false,
            has_active_turn: true,
            live_state: Some("active_turn".into()),
        },
    ];
    let order = core_filter_and_sort_unified_sessions(
        sessions,
        CoreUnifiedFilterState {
            tab: CoreUnifiedFilterTab::All,
            host_id: None,
            agent_id: None,
            include_archived: false,
            active_session_id: None,
            active_agent_id: None,
            recent_limit: None,
        },
        "",
        vec![],
    );
    assert_eq!(order, vec![1, 0]);
    assert_eq!(
        core_unified_format_display_title(
            Some("550e8400-e29b-41d4-a716-446655440000".into()),
            Some("/home/brad/redstart/".into()),
            "s-1"
        ),
        "redstart"
    );
    let base = core_resolve_auto_base_ref_update(true, true, Some("main".into()), "", "");
    assert_eq!(base.base_ref, "main");
    assert_eq!(base.last_auto_base, "main");
    assert_eq!(
        core_reconcile_selected_agent_id(
            None,
            vec!["agy".into(), "claude".into()],
            Some("claude".into()),
            false,
            None,
            vec![]
        ),
        Some("claude".into())
    );
}

#[test]
fn structured_diff_split_parse_and_hunk_gaps_match_protocol() {
    let raw = "diff --git a/foo.rs b/foo.rs\nindex 111..222 100644\n--- a/foo.rs\n+++ b/foo.rs\n@@ -10,2 +10,3 @@ fn main()\n ctx\n+added\n end\n";
    let sections = core_split_unified_diff_by_file(raw);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].path, "foo.rs");
    let rows = core_parse_structured_diff_rows(&sections[0].patch);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].kind, CoreStructuredDiffRowKind::Hunk);
    assert_eq!(rows[2].kind, CoreStructuredDiffRowKind::Add);
    assert_eq!(rows[2].new_line, Some(11));

    let gaps = core_build_initial_hunk_gaps(rows.clone(), false);
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].gap_start, 1);
    assert_eq!(gaps[0].gap_end, 9);
    let bottom = core_build_initial_bottom_expand(rows, false).expect("bottom");
    assert_eq!(bottom.after_line, 12);
    let range = core_compute_gap_fetch_range(1, 50, CoreDiffExpandDirection::Up).expect("range");
    assert_eq!((range.start_line, range.end_line), (31, 50));
}

#[test]
fn streaming_text_merge_attachment_anchor_and_telemetry_alignment_work() {
    assert_eq!(
        core_strip_attachment_trailers("Check this\n[Image attached]\n[Attached file:///a.png]"),
        "Check this"
    );
    assert_eq!(
        core_merge_streaming_text("Hello world, this is", "this is a test"),
        "Hello world, this is a test"
    );
    assert!(core_streaming_text_overlaps("abcdef", "cdefgh"));

    let matches = core_find_user_attachment_matches(
        vec![
            CoreUserMatchInput {
                body: "First prompt".into(),
                first_attachment_kind: None,
            },
            CoreUserMatchInput {
                body: "Second prompt".into(),
                first_attachment_kind: None,
            },
        ],
        vec![
            CoreUserMatchInput {
                body: "First prompt\n[Image attached]".into(),
                first_attachment_kind: Some("image".into()),
            },
            CoreUserMatchInput {
                body: "Second prompt\n[2 images attached]".into(),
                first_attachment_kind: Some("image".into()),
            },
        ],
    );
    assert_eq!(matches.len(), 2);

    let history_raw = json!({
        "session_id": "s-1",
        "items": [{ "kind": "user", "body": "hi" }],
        "active_turn": { "label": "Thinking…" }
    })
    .to_string();
    let hist = core_parse_session_history(&history_raw, "fallback").expect("history");
    assert_eq!(hist.items.len(), 1);
    assert_eq!(hist.active_turn.expect("turn").label, "Thinking…");
}

#[test]
fn telemetry_alignment_and_fleet_url_helpers_work() {
    let rec1 = CoreTurnTelemetry {
        id: 1,
        session_id: "s-1".into(),
        turn_index: 1,
        agent_id: None,
        model_id: None,
        stop_reason: None,
        started_at_ms: 0,
        completed_at_ms: 100,
        ttft_ms: None,
        duration_ms: 100,
        thinking_ms: 0,
        streaming_ms: 100,
        tool_ms: 0,
        tool_count: 0,
        input_tokens: None,
        output_tokens: 10,
        thought_tokens: 0,
        cached_read_tokens: None,
        cached_write_tokens: None,
        cost_amount: None,
        cost_currency: None,
        is_estimated: false,
        active_tps_x10: None,
        e2e_tps_x10: None,
        sparkline_tps_x10: vec![],
    };
    let slots = vec![
        CoreTimelineSlotSummary {
            item_idx: 0,
            sender: "You".into(),
            body: "hi".into(),
            has_body: true,
            has_thought: false,
            has_stats: false,
            has_thought_duration: false,
            existing_telemetry: None,
        },
        CoreTimelineSlotSummary {
            item_idx: 1,
            sender: "Agent".into(),
            body: "hello".into(),
            has_body: true,
            has_thought: false,
            has_stats: false,
            has_thought_duration: false,
            existing_telemetry: None,
        },
    ];
    let aligned = core_compute_turn_telemetry_bindings(slots, vec![rec1], false);
    assert_eq!(aligned.bindings.len(), 1);
    assert_eq!(aligned.bindings[0].item_idx, 1);
    assert_eq!(aligned.bindings[0].turn_idx, 0);

    assert_eq!(
        core_to_web_url("wss://box.ts.net/acp"),
        "https://box.ts.net/acp"
    );
    assert_eq!(
        core_to_ws_url("https://box.ts.net/host/ui/"),
        "wss://box.ts.net/host"
    );
    assert_eq!(
        core_format_hands_free_alert("bazzite", "Claude", "permission"),
        "On bazzite, Claude needs approval."
    );
}

#[test]
fn audit_regressions_diff_split_hunk_counters_and_expand_guards() {
    // Completed hunk followed by new file headers without `diff --git` still skips headers.
    let raw = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,1 +1,1 @@\n-old\n+new\n--- a/b.rs\n+++ b/b.rs\n@@ -0,0 +0,0 @@\n--- a/c.rs\n+++ b/c.rs\n";
    let sections = core_split_unified_diff_by_file(raw);
    assert_eq!(sections.len(), 1);
    assert!(!sections[0].patch.contains("--- a/b.rs"));
    assert!(!sections[0].patch.contains("+++ b/b.rs"));
    assert!(!sections[0].patch.contains("--- a/c.rs"));

    assert_eq!(
        core_compute_gap_fetch_range(0, 5, CoreDiffExpandDirection::Up),
        None
    );
    assert_eq!(
        core_compute_gap_fetch_range(-3, 5, CoreDiffExpandDirection::Down),
        None
    );
}

#[test]
fn audit_regressions_trailer_markers_and_large_streaming_overlap() {
    // Valid trailers strip cleanly.
    assert_eq!(
        core_strip_attachment_trailers(
            "Hello\n[Voice clip · 5s]\n[1 attachment]\n[2 attachments]\n[3 images attached]\n[Voice clip]"
        ),
        "Hello"
    );
    // Prose/non-exact lines must NOT be stripped.
    assert_eq!(
        core_strip_attachment_trailers("[Voice clip · 5s] please summarize [notes]"),
        "[Voice clip · 5s] please summarize [notes]"
    );
    assert_eq!(
        core_strip_attachment_trailers("[voice clip transcription needed]"),
        "[voice clip transcription needed]"
    );
    assert_eq!(
        core_strip_attachment_trailers("[attachment]"),
        "[attachment]"
    );
    assert_eq!(
        core_strip_attachment_trailers("[2 image attached]"),
        "[2 image attached]"
    );
    assert_eq!(
        core_strip_attachment_trailers("[+2 attachments]"),
        "[+2 attachments]"
    );

    // Large >20 KB strings overlap cleanly within bounded window.
    let prefix = "x".repeat(24_000);
    let shared = "OVERLAP_MARKER_12345";
    let base = format!("{prefix}{shared}");
    let delta = format!("{shared}_TAIL");
    let merged = core_merge_streaming_text(&base, &delta);
    assert!(merged.ends_with("OVERLAP_MARKER_12345_TAIL"));
    assert_eq!(merged.len(), prefix.len() + shared.len() + "_TAIL".len());
}

#[test]
fn audit_regressions_telemetry_total_order_and_unified_menu_guards() {
    let make_rec = |id: i64, turn_index: i32| CoreTurnTelemetry {
        id,
        session_id: "s-1".into(),
        turn_index,
        agent_id: None,
        model_id: None,
        stop_reason: None,
        started_at_ms: 0,
        completed_at_ms: 0,
        ttft_ms: None,
        duration_ms: 0,
        thinking_ms: 0,
        streaming_ms: 0,
        tool_ms: 0,
        tool_count: 0,
        input_tokens: None,
        output_tokens: 0,
        thought_tokens: 0,
        cached_read_tokens: None,
        cached_write_tokens: None,
        cost_amount: None,
        cost_currency: None,
        is_estimated: false,
        active_tps_x10: None,
        e2e_tps_x10: None,
        sparkline_tps_x10: vec![],
    };
    // Previously formed a non-transitive cycle under compare_telemetry_order.
    let merged = core_merge_turn_telemetry_lists(
        vec![make_rec(0, 2), make_rec(5, 0), make_rec(10, 1)],
        vec![],
    );
    assert_eq!(merged.len(), 3);
    // Legacy turn_index=0 sorts first, then turn_index=1, then turn_index=2.
    assert_eq!(
        merged
            .iter()
            .map(|r| (r.turn_index, r.id))
            .collect::<Vec<_>>(),
        vec![(0, 5), (1, 10), (2, 0)]
    );

    // Non-member host_default_agent_id must fall back to first available host agent.
    assert_eq!(
        core_reconcile_selected_agent_id(
            None,
            vec!["agy".into(), "claude".into()],
            Some("ghost".into()),
            false,
            None,
            vec![]
        ),
        Some("agy".into())
    );
    // Whitespace-only trailing path segment is ignored.
    assert_eq!(core_unified_folder_name(Some("/repo/ /".into())), "repo");
    // Negative fold kind is preserved as priority 0 instead of dropped.
    let norm = core_normalize_fold_ranges(
        vec![CoreFoldRange {
            start: 0,
            end: 3,
            kind: -1,
        }],
        5,
    );
    assert_eq!(norm.len(), 1);
    assert_eq!(norm[0].kind, 0);
}
