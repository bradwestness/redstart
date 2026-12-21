//! Golden contract and validation tests for `redstart_protocol::dynamic_panel`.

use redstart_protocol::dynamic_panel::{
    MAX_LIVE_REFRESH_SECS, MIN_LIVE_REFRESH_SECS, NormalizedSparklinePoint, PanelAction,
    PanelActionKind, PanelBlock, PanelChecklistItem, PanelIcon, PanelKeyValue, PanelLiveBinding,
    PanelLiveSourceKind, PanelMetric, PanelPlacement, PanelSelectOption, PanelSpec, PanelTone,
    PanelValidationError, find_action_in_spec, format_checklist_toggle_prompt,
    format_panel_action_prompt, is_valid_panel_id, normalize_panel_spec,
    normalize_sparkline_points, toggle_checklist_item_in_spec,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct PanelIdCase {
    id: String,
    valid: bool,
}

#[derive(Deserialize)]
struct SparklineCase {
    name: String,
    values: Vec<f64>,
    expected: Vec<NormalizedSparklinePoint>,
}

#[derive(Deserialize)]
struct ActionPromptCase {
    panel_title: String,
    panel_id: String,
    action_id: String,
    action_label: String,
    value: Option<String>,
    expected: String,
}

#[derive(Deserialize)]
struct ChecklistPromptCase {
    panel_title: String,
    panel_id: String,
    checklist_id: String,
    item_id: String,
    item_label: String,
    checked: bool,
    expected: String,
}

#[derive(Deserialize)]
#[allow(clippy::struct_field_names)]
struct DynamicPanelsFixture {
    panel_id_cases: Vec<PanelIdCase>,
    sparkline_cases: Vec<SparklineCase>,
    action_prompt_cases: Vec<ActionPromptCase>,
    checklist_prompt_cases: Vec<ChecklistPromptCase>,
}

fn load_fixture() -> DynamicPanelsFixture {
    let raw = include_str!("fixtures/dynamic_panels_golden.json");
    serde_json::from_str(raw).expect("valid dynamic_panels_golden.json")
}

#[test]
fn golden_panel_id_and_prompt_contracts() {
    let fixture = load_fixture();
    for case in &fixture.panel_id_cases {
        assert_eq!(
            is_valid_panel_id(&case.id),
            case.valid,
            "panel_id `{}`",
            case.id
        );
    }
    for case in &fixture.sparkline_cases {
        let actual = normalize_sparkline_points(&case.values);
        assert_eq!(actual.len(), case.expected.len(), "case {}", case.name);
        for (a, e) in actual.iter().zip(case.expected.iter()) {
            assert!((a.x - e.x).abs() < 1e-9, "x mismatch in {}", case.name);
            assert!((a.y - e.y).abs() < 1e-9, "y mismatch in {}", case.name);
        }
    }
    for case in &fixture.action_prompt_cases {
        let actual = format_panel_action_prompt(
            &case.panel_title,
            &case.panel_id,
            &case.action_id,
            &case.action_label,
            case.value.as_deref(),
        );
        assert_eq!(actual, case.expected);
    }
    for case in &fixture.checklist_prompt_cases {
        let actual = format_checklist_toggle_prompt(
            &case.panel_title,
            &case.panel_id,
            &case.checklist_id,
            &case.item_id,
            &case.item_label,
            case.checked,
        );
        assert_eq!(actual, case.expected);
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn normalize_panel_spec_bounds_and_sanitizes() {
    let spec = PanelSpec {
        panel_id: "  bench-1 ".to_owned(),
        title: "Bench\u{202E}\nmark\tBoard".to_owned(),
        subtitle: Some("   ".to_owned()),
        icon: PanelIcon::Gauge,
        placement: PanelPlacement::Side,
        sort_order: 9999,
        live_binding: Some(PanelLiveBinding {
            source: PanelLiveSourceKind::HostStats,
            refresh_secs: Some(1),
            cwd: Some("/tmp/repo".to_owned()),
        }),
        blocks: vec![
            PanelBlock::Metrics {
                title: Some("Perf".to_owned()),
                items: vec![PanelMetric {
                    label: "p99".to_owned(),
                    value: "12ms".to_owned(),
                    delta: Some("-3ms".to_owned()),
                    tone: PanelTone::Ok,
                    sparkline: vec![15.0, f64::NAN, 12.0, f64::INFINITY],
                }],
            },
            PanelBlock::KeyValues {
                title: None,
                items: vec![PanelKeyValue {
                    key: "Coverage".to_owned(),
                    value: "94%".to_owned(),
                    tone: PanelTone::Info,
                    copyable: true,
                    progress_pct: Some(140),
                }],
            },
            PanelBlock::Table {
                title: None,
                columns: vec!["Suite".to_owned(), "Status".to_owned()],
                rows: vec![vec!["unit".to_owned()]],
            },
            PanelBlock::Checklist {
                id: "review".to_owned(),
                title: Some("Checklist".to_owned()),
                notify_on_toggle: true,
                items: vec![PanelChecklistItem {
                    id: "item-1".to_owned(),
                    label: "Check auth".to_owned(),
                    detail: None,
                    checked: false,
                    tone: PanelTone::Neutral,
                }],
            },
            PanelBlock::Actions {
                title: Some("Controls".to_owned()),
                items: vec![PanelAction {
                    id: "pick-env".to_owned(),
                    label: "Target".to_owned(),
                    kind: PanelActionKind::Pick,
                    tone: PanelTone::Neutral,
                    placeholder: None,
                    default_value: None,
                    submit_label: None,
                    confirm_prompt: None,
                    suggest_command: Some("cargo test\nrm -rf /".to_owned()),
                    options: vec![PanelSelectOption {
                        value: "dev".to_owned(),
                        label: "Dev".to_owned(),
                    }],
                }],
            },
        ],
    };

    let mut normalized = normalize_panel_spec(spec).expect("valid spec");
    assert_eq!(normalized.panel_id, "bench-1");
    assert_eq!(normalized.title, "Bench mark Board");
    assert_eq!(normalized.subtitle, None);
    assert_eq!(normalized.sort_order, 1000);
    assert_eq!(
        normalized
            .live_binding
            .as_ref()
            .and_then(|b| b.refresh_secs),
        Some(MIN_LIVE_REFRESH_SECS)
    );

    if let PanelBlock::Metrics { items, .. } = &normalized.blocks[0] {
        assert_eq!(items[0].sparkline, vec![15.0, 12.0]);
    } else {
        panic!("expected metrics block");
    }
    if let PanelBlock::KeyValues { items, .. } = &normalized.blocks[1] {
        assert_eq!(items[0].progress_pct, Some(100));
    } else {
        panic!("expected key_values block");
    }
    if let PanelBlock::Table { rows, .. } = &normalized.blocks[2] {
        assert_eq!(rows[0], vec!["unit".to_owned(), String::new()]);
    } else {
        panic!("expected table block");
    }

    let toggled = toggle_checklist_item_in_spec(&mut normalized, "review", "item-1", true);
    assert_eq!(toggled, Some(("Check auth".to_owned(), true)));
    let action = find_action_in_spec(&normalized, "pick-env").expect("action found");
    assert_eq!(
        action.suggest_command.as_deref(),
        Some("cargo testrm -rf /")
    );
}

#[test]
fn normalize_panel_spec_rejects_invalid_inputs() {
    let empty = PanelSpec {
        panel_id: "ok".to_owned(),
        title: "Title".to_owned(),
        subtitle: None,
        icon: PanelIcon::LayoutGrid,
        placement: PanelPlacement::Side,
        sort_order: 0,
        live_binding: None,
        blocks: vec![],
    };
    assert_eq!(
        normalize_panel_spec(empty),
        Err(PanelValidationError::EmptyPanel)
    );

    let clamped = normalize_panel_spec(PanelSpec {
        panel_id: "live-only".to_owned(),
        title: "Host".to_owned(),
        subtitle: None,
        icon: PanelIcon::Cpu,
        placement: PanelPlacement::Side,
        sort_order: 0,
        live_binding: Some(PanelLiveBinding {
            source: PanelLiveSourceKind::HostStats,
            refresh_secs: Some(9999),
            cwd: None,
        }),
        blocks: vec![],
    })
    .expect("live-only panel allowed");
    assert_eq!(
        clamped.live_binding.as_ref().and_then(|b| b.refresh_secs),
        Some(MAX_LIVE_REFRESH_SECS)
    );

    for bad_cwd in [
        "../other-repo",
        "/workspace/repo/../../../etc",
        r"sub\..\outside",
        "/workspace\0/sub",
    ] {
        let err = normalize_panel_spec(PanelSpec {
            panel_id: "bad-cwd".to_owned(),
            title: "Git".to_owned(),
            subtitle: None,
            icon: PanelIcon::GitBranch,
            placement: PanelPlacement::Side,
            sort_order: 0,
            live_binding: Some(PanelLiveBinding {
                source: PanelLiveSourceKind::GitStatus,
                refresh_secs: Some(15),
                cwd: Some(bad_cwd.to_owned()),
            }),
            blocks: vec![],
        })
        .expect_err("traversal or NUL live_binding.cwd must be rejected");
        assert!(
            matches!(err, PanelValidationError::InvalidBlock { ref field, .. } if field == "live_binding.cwd"),
            "unexpected error for `{bad_cwd}`: {err:?}"
        );
    }

    let relative_ok = normalize_panel_spec(PanelSpec {
        panel_id: "rel-cwd".to_owned(),
        title: "Git".to_owned(),
        subtitle: None,
        icon: PanelIcon::GitBranch,
        placement: PanelPlacement::Side,
        sort_order: 0,
        live_binding: Some(PanelLiveBinding {
            source: PanelLiveSourceKind::GitStatus,
            refresh_secs: Some(15),
            cwd: Some("crates/redstart-server".to_owned()),
        }),
        blocks: vec![],
    })
    .expect("clean relative subdirectory cwd should be accepted");
    assert_eq!(
        relative_ok
            .live_binding
            .as_ref()
            .and_then(|b| b.cwd.as_deref()),
        Some("crates/redstart-server")
    );
}
