use super::*;

fn test_ev(key: &str, kind: &str, body: &str, updated_at: i64) -> PersistedSessionEvent {
    PersistedSessionEvent {
        item_key: key.to_owned(),
        kind: kind.to_owned(),
        tool_call_id: None,
        title: None,
        tool_kind: None,
        status: None,
        thought: String::new(),
        body: body.to_owned(),
        raw_json: None,
        updated_at,
    }
}

fn tool_snap(tcid: &str, title: &str, status: &str) -> SnapshotItem {
    SnapshotItem {
        id: format!("t-{tcid}"),
        kind: "tool".to_owned(),
        thought: String::new(),
        body: String::new(),
        tool_call_id: Some(tcid.to_owned()),
        title: Some(title.to_owned()),
        tool_kind: None,
        status: Some(status.to_owned()),
        detail: None,
        raw_json: None,
        ui_card: None,
        attachments: Vec::new(),
    }
}

#[test]
fn reconciles_replayed_and_persisted_items_and_cancels_stale_tools() {
    let replayed = vec![
        user_item("rep-u-1".to_owned(), "Hello".to_owned()),
        tool_snap("tc1", "run_command", "in_progress"),
        agent_item("rep-a-1".to_owned(), String::new(), "Partial".to_owned()),
    ];

    let mut tc = test_ev("tc1", "tool", "ok", 2);
    tc.tool_call_id = Some("tc1".to_owned());
    tc.title = Some("run_command".to_owned());
    tc.status = Some("completed".to_owned());
    let persisted = vec![
        test_ev("u1", "user", "Hello", 1),
        tc,
        test_ev("a1", "agent", "Partial and completed answer", 3),
    ];

    let reconciled = reconcile_timeline_items(&replayed, &persisted, false);
    assert_eq!(reconciled.len(), 3);
    assert_eq!(reconciled[1].status.as_deref(), Some("completed"));
    assert_eq!(reconciled[2].body, "Partial and completed answer");

    // Stale in-progress tool when no active turn is marked cancelled.
    let stale = reconcile_timeline_items(&replayed, &[], false);
    assert_eq!(stale[1].status.as_deref(), Some("cancelled"));
}

#[test]
fn coalesces_persisted_agent_rows_split_by_hidden_checklist_tool() {
    let mut todo = test_ev("tool:tc-todo", "tool", "", 3);
    todo.tool_call_id = Some("tc-todo".to_owned());
    todo.title = Some("TodoWrite".to_owned());
    todo.status = Some("completed".to_owned());
    todo.raw_json = Some(r#"{"todos":[{"content":"Step 1","status":"completed"}]}"#.to_owned());

    let persisted = vec![
        test_ev("u1", "user", "Implement X", 1),
        test_ev("a1", "agent", "Planning the work now. ", 2),
        todo,
        test_ev("a2", "agent", "All steps done.", 4),
    ];

    // SQLite-only snapshot coalesces across the hidden checklist tool.
    let sqlite_only = reconcile_timeline_items(&[], &persisted, false);
    assert_eq!(sqlite_only.len(), 2);
    assert_eq!(
        sqlite_only[1].body,
        "Planning the work now. All steps done."
    );

    // Reconciling with coalesced replay produces no duplicate assistant bubble.
    let replayed = vec![
        user_item("rep-u-1".to_owned(), "Implement X".to_owned()),
        agent_item(
            "rep-a-1".to_owned(),
            String::new(),
            "Planning the work now. All steps done.".to_owned(),
        ),
    ];
    let merged = reconcile_timeline_items(&replayed, &persisted, false);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[1].body, "Planning the work now. All steps done.");
}

#[test]
fn merge_tail_deduplicates_trailing_agent_when_tool_lists_diverge() {
    let replayed = vec![
        user_item("rep-u-1".to_owned(), "Fix auth".to_owned()),
        tool_snap("tc-1", "read_file", "completed"),
        agent_item(
            "rep-a-1".to_owned(),
            String::new(),
            "Fixed auth.rs and all tests pass.".to_owned(),
        ),
    ];

    let mut tc1 = test_ev("tool:tc-1", "tool", "", 2);
    tc1.tool_call_id = Some("tc-1".to_owned());
    tc1.title = Some("read_file".to_owned());
    tc1.status = Some("completed".to_owned());
    let mut tc2 = test_ev("tool:tc-2", "tool", "", 3);
    tc2.tool_call_id = Some("tc-2".to_owned());
    tc2.title = Some("cargo test".to_owned());
    tc2.status = Some("completed".to_owned());

    let persisted = vec![
        test_ev("u1", "user", "Fix auth", 1),
        tc1.clone(),
        tc2,
        test_ev("a1", "agent", "Fixed auth.rs and all tests pass.", 4),
    ];

    // Persisted has extra tool tc-2 omitted by replay: tc-2 is inserted before agent, no duplicate agent.
    let merged = reconcile_timeline_items(&replayed, &persisted, false);
    assert_eq!(merged.len(), 4);
    assert_eq!(merged[0].kind, "user");
    assert_eq!(merged[1].tool_call_id.as_deref(), Some("tc-1"));
    assert_eq!(merged[2].tool_call_id.as_deref(), Some("tc-2"));
    assert_eq!(merged[3].kind, "agent");
    assert_eq!(merged[3].body, "Fixed auth.rs and all tests pass.");

    // Symmetric: replay has extra tool tc-2 omitted by persisted: agent is not duplicated.
    let replayed_extra = vec![
        user_item("rep-u-1".to_owned(), "Fix auth".to_owned()),
        tool_snap("tc-1", "read_file", "completed"),
        tool_snap("tc-2", "cargo test", "completed"),
        agent_item(
            "rep-a-1".to_owned(),
            String::new(),
            "Fixed auth.rs and all tests pass.".to_owned(),
        ),
    ];
    let persisted_fewer = vec![
        test_ev("u1", "user", "Fix auth", 1),
        tc1,
        test_ev("a1", "agent", "Fixed auth.rs and all tests pass.", 4),
    ];
    let merged_sym = reconcile_timeline_items(&replayed_extra, &persisted_fewer, false);
    assert_eq!(merged_sym.len(), 4);
    assert_eq!(merged_sym[3].kind, "agent");
    assert_eq!(merged_sym[3].body, "Fixed auth.rs and all tests pass.");
}

#[test]
fn strip_user_attachments_slices_zero_alloc_for_trailing_attachments() {
    assert_eq!(
        strip_attachment_trailers(
            "Hello world\n[Attached file:///a.png]\n[Attached file:///b.png]\n"
        ),
        "Hello world"
    );
    assert_eq!(
        strip_attachment_trailers("Line 1\r\nLine 2\r\n[Attached file:///a.png]\r\n"),
        "Line 1\r\nLine 2"
    );
    assert_eq!(strip_attachment_trailers("[Attached file:///only.png]"), "");
    assert_eq!(
        strip_attachment_trailers("Keep [Attached mid] inline\n[Attached file:///end.png]"),
        "Keep [Attached mid] inline"
    );
}

#[test]
fn preserves_richer_persisted_history_when_replayed_tail_is_disjoint() {
    let persisted = vec![
        test_ev("u1", "user", "First turn", 1),
        test_ev("a1", "agent", "First reply", 2),
        test_ev("u2", "user", "Second turn", 3),
        test_ev("a2", "agent", "Second reply", 4),
    ];
    let replayed = vec![
        user_item("rep-u-1".to_owned(), "Post-compaction turn".to_owned()),
        agent_item(
            "rep-a-1".to_owned(),
            String::new(),
            "Post-compaction reply".to_owned(),
        ),
    ];
    let merged = reconcile_timeline_items(&replayed, &persisted, false);
    let users: Vec<&str> = merged
        .iter()
        .filter(|i| i.kind == "user")
        .map(|i| i.body.as_str())
        .collect();
    assert_eq!(
        users,
        vec!["First turn", "Second turn", "Post-compaction turn"]
    );
}
