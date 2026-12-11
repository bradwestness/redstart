//! Tests for `redstart-core`'s shared timeline, plan, turn-stats, and raw-notification reducers.

use redstart_core::{
    CoreRawNotification, CoreTurnStats, PlanStep, core_build_turn_stats,
    core_classify_raw_notification, core_extract_live_thought_ticker, core_finalize_plan_steps,
    core_is_checklist_tool_title, core_is_terminal_plan_status, core_is_terminal_tool_status,
    core_is_transient_busy_error, core_parse_plan_json, core_reconcile_plan_steps,
};

#[test]
fn parses_and_reconciles_plan_steps_across_agent_formats() {
    let json = r#"{
        "todos": [
            {"content": "Step 1", "status": "done"},
            {"title": "Step 2", "status": "active"},
            {"step": "  ", "status": "pending"}
        ]
    }"#;
    let parsed = core_parse_plan_json(json);
    assert_eq!(
        parsed,
        vec![
            PlanStep {
                content: "Step 1".into(),
                status: "completed".into(),
            },
            PlanStep {
                content: "Step 2".into(),
                status: "in_progress".into(),
            },
        ]
    );

    // Non-active turn promotes remaining in_progress steps to completed when no pending remain.
    let reconciled = core_reconcile_plan_steps(Vec::new(), Some(json.to_owned()), false);
    assert_eq!(reconciled[1].status, "completed");

    // Cancelled stop reason marks non-terminal steps cancelled.
    let cancelled = core_finalize_plan_steps(parsed, Some("cancelled".into()));
    assert_eq!(cancelled[0].status, "completed");
    assert_eq!(cancelled[1].status, "cancelled");
}

#[test]
fn computes_turn_stats_and_status_predicates() {
    let stats = core_build_turn_stats(0, Some(100), Some(275), 9, 40, 3);
    assert_eq!(
        stats,
        CoreTurnStats {
            duration_ms: 1,
            thought_tokens: 2,
            output_tokens: 10,
            tool_calls: 3,
            exact_delta_tokens: Some(175),
        }
    );
    assert!(core_is_terminal_tool_status("Completed"));
    assert!(!core_is_terminal_tool_status("in_progress"));
    assert!(core_is_terminal_plan_status("skipped"));
    assert!(core_is_checklist_tool_title("TodoWrite"));
    assert!(core_is_transient_busy_error(Some(
        "Session is busy, wait for it to finish".into()
    )));
    assert!(!core_is_transient_busy_error(None));
    assert_eq!(
        core_extract_live_thought_ticker("## First\n- Checking Rust core\n"),
        Some("Checking Rust core".into())
    );
}

#[test]
fn classifies_interactive_resolved_and_phone_actions() {
    let resolved = core_classify_raw_notification(
        r#"{"method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"_redstart_interactive_resolved","kind":"permission","requestId":42}}}"#,
    );
    assert_eq!(
        resolved,
        CoreRawNotification::InteractiveResolved {
            session_id: "s1".into(),
            kind: "permission".into(),
            request_id_json: "42".into(),
        }
    );

    let notify = core_classify_raw_notification(
        r#"{"method":"redstart/phone_action","params":{"action":"notify","title":"Done","body":"Tests pass","sessionId":"s2","agentId":" codex "}}"#,
    );
    assert_eq!(
        notify,
        CoreRawNotification::Notify {
            title: "Done".into(),
            body: "Tests pass".into(),
            session_id: Some("s2".into()),
            raw_agent_id: "codex".into(),
        }
    );

    let queued = core_classify_raw_notification(
        r#"{"method":"redstart/phone_action","params":{"action":"queued_dispatched","sessionId":"s3","displayLabel":"hello","attachments":[{"kind":"image"}]}}"#,
    );
    assert_eq!(
        queued,
        CoreRawNotification::QueuedDispatched {
            session_id: "s3".into(),
            body: "hello".into(),
            attachments_json: Some(r#"[{"kind":"image"}]"#.into()),
        }
    );

    assert_eq!(
        core_classify_raw_notification(r#"{"method":"other/event"}"#),
        CoreRawNotification::Ignored
    );
}
