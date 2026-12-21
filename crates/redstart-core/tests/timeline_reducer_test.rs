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

    // Newer persisted plan with different steps wins over older replayed plan with more completed steps.
    let older_replayed = vec![
        PlanStep {
            content: "Old step 1".into(),
            status: "completed".into(),
        },
        PlanStep {
            content: "Old step 2".into(),
            status: "completed".into(),
        },
        PlanStep {
            content: "Old step 3".into(),
            status: "completed".into(),
        },
    ];
    let newer_persisted = r#"{"steps":[{"content":"New step 1","status":"in_progress"},{"content":"New step 2","status":"pending"}]}"#;
    let chosen = core_reconcile_plan_steps(older_replayed, Some(newer_persisted.to_owned()), true);
    assert_eq!(chosen.len(), 2);
    assert_eq!(chosen[0].content, "New step 1");
    assert_eq!(chosen[1].status, "pending");

    // When step contents match, higher-progress replayed plan beats stale persisted snapshot.
    let same_replayed = vec![
        PlanStep {
            content: "New step 1".into(),
            status: "completed".into(),
        },
        PlanStep {
            content: "New step 2".into(),
            status: "in_progress".into(),
        },
    ];
    let chosen_same =
        core_reconcile_plan_steps(same_replayed, Some(newer_persisted.to_owned()), true);
    assert_eq!(chosen_same[0].status, "completed");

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
            elicitation_id: None,
        }
    );

    let elic_resolved = core_classify_raw_notification(
        r#"{"method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"_redstart_interactive_resolved","kind":"elicitation","requestId":"el-7","elicitationId":"eid-7"}}}"#,
    );
    assert_eq!(
        elic_resolved,
        CoreRawNotification::InteractiveResolved {
            session_id: "s1".into(),
            kind: "elicitation".into(),
            request_id_json: "\"el-7\"".into(),
            elicitation_id: Some("eid-7".into()),
        }
    );

    // Non-integer float requestId must be rejected by shared serialize_valid_jsonrpc_id.
    assert_eq!(
        core_classify_raw_notification(
            r#"{"method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"_redstart_interactive_resolved","kind":"permission","requestId":1.5}}}"#,
        ),
        CoreRawNotification::Ignored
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

    let catalog_changed = core_classify_raw_notification(
        r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"session_catalog_changed","rev":42,"reason":"session_created","agentId":" claude ","hostId":" gpu-box ","sessionId":" s-fresh-1 ","session":{"session_id":"s-fresh-1","live_state":"live_local"}}}"#,
    );
    assert_eq!(
        catalog_changed,
        CoreRawNotification::SessionCatalogChanged {
            rev: 42,
            reason: "session_created".into(),
            agent_id: Some("claude".into()),
            host_id: Some("gpu-box".into()),
            session_id: Some("s-fresh-1".into()),
            session_json: Some(r#"{"live_state":"live_local","session_id":"s-fresh-1"}"#.into()),
        }
    );

    let catalog_changed_minimal = core_classify_raw_notification(
        r#"{"method":"redstart/phone_action","params":{"action":"session_catalog_changed","rev":"bad"}}"#,
    );
    assert_eq!(
        catalog_changed_minimal,
        CoreRawNotification::SessionCatalogChanged {
            rev: 0,
            reason: "unknown".into(),
            agent_id: None,
            host_id: None,
            session_id: None,
            session_json: None,
        }
    );

    assert_eq!(
        core_classify_raw_notification(r#"{"method":"other/event"}"#),
        CoreRawNotification::Ignored
    );
}

#[test]
fn classifies_pty_tabs_changed_phone_actions() {
    let pty_attn = core_classify_raw_notification(
        r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"pty_tabs_changed","session_id":"pty-tab-1","reason":"status","status":"needs-input","detail":"Approve \u001b[31msudo\u202e","label":"Build\u200b","needs_attention":true}}"#,
    );
    assert_eq!(
        pty_attn,
        CoreRawNotification::PtyTabsChanged {
            session_id: "pty-tab-1".into(),
            reason: "status".into(),
            status: Some("needs_input".into()),
            detail: Some("Approve [31msudo".into()),
            label: Some("Build".into()),
            needs_attention: true,
        }
    );

    let pty_closed = core_classify_raw_notification(
        r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"pty_tabs_changed","session_id":"pty-tab-2","reason":"closed","status":"bogus"}}"#,
    );
    assert_eq!(
        pty_closed,
        CoreRawNotification::PtyTabsChanged {
            session_id: "pty-tab-2".into(),
            reason: "closed".into(),
            status: None,
            detail: None,
            label: None,
            needs_attention: false,
        }
    );
}
