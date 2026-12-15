//! Golden JSON contract tests validating `redstart-protocol` streaming Markdown healing,
//! frozen-prefix boundary splitting, pacer word-boundary reveal, and smooth scroll math.

use redstart_protocol::stream_smooth::{
    advance_stream_reveal_length, compute_smooth_scroll_step_px,
};
use redstart_protocol::streaming_markdown::{
    heal_streaming_markdown, split_frozen_markdown_prefix, split_frozen_structured_prefix,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[allow(clippy::struct_field_names)]
struct StreamingTextFixture {
    heal_cases: Vec<HealCase>,
    frozen_prefix_cases: Vec<SplitCase>,
    frozen_structured_cases: Vec<SplitCase>,
    smooth_scroll_cases: Vec<SmoothScrollCase>,
    advance_reveal_cases: Vec<AdvanceRevealCase>,
}

#[derive(Deserialize)]
struct HealCase {
    input: String,
    expected: String,
}

#[derive(Deserialize)]
struct SplitCase {
    input: String,
    expected_prefix: String,
    expected_tail: String,
}

#[derive(Deserialize)]
struct SmoothScrollCase {
    remaining_px: f64,
    dt_secs: f64,
    expected_step: f64,
}

#[derive(Deserialize)]
struct AdvanceRevealCase {
    displayed: usize,
    target: String,
    dt_secs: f64,
    expected: usize,
}

#[test]
fn streaming_text_golden_contract_matches_rust() {
    let raw = include_str!("fixtures/streaming_text_golden.json");
    let fixture: StreamingTextFixture =
        serde_json::from_str(raw).expect("parse streaming_text_golden.json");

    for case in &fixture.heal_cases {
        assert_eq!(
            heal_streaming_markdown(&case.input),
            case.expected,
            "heal_streaming_markdown({:?})",
            case.input
        );
    }

    for case in &fixture.frozen_prefix_cases {
        let split = split_frozen_markdown_prefix(&case.input);
        assert_eq!(
            split.prefix, case.expected_prefix,
            "prefix for {:?}",
            case.input
        );
        assert_eq!(split.tail, case.expected_tail, "tail for {:?}", case.input);
    }

    for case in &fixture.frozen_structured_cases {
        let split = split_frozen_structured_prefix(&case.input);
        assert_eq!(
            split.prefix, case.expected_prefix,
            "structured prefix for {:?}",
            case.input
        );
        assert_eq!(
            split.tail, case.expected_tail,
            "structured tail for {:?}",
            case.input
        );
    }

    for case in &fixture.smooth_scroll_cases {
        let actual = compute_smooth_scroll_step_px(case.remaining_px, case.dt_secs);
        assert!(
            (actual - case.expected_step).abs() < 1e-4,
            "smooth_scroll({}, {}) expected {}, got {}",
            case.remaining_px,
            case.dt_secs,
            case.expected_step,
            actual
        );
    }

    for case in &fixture.advance_reveal_cases {
        assert_eq!(
            advance_stream_reveal_length(case.displayed, &case.target, case.dt_secs),
            case.expected,
            "advance_stream_reveal_length({}, {:?}, {})",
            case.displayed,
            case.target,
            case.dt_secs
        );
    }
}
