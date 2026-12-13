use super::*;

#[test]
fn internal_background_session_new_tracks_loaded_and_emits_internal_bg_event() {
    let tracker = AgentInteractiveTracker::default();
    for (req_id, sid) in [
        ("sched-1-new", "s-sched"),
        ("delegate-2-new", "s-del"),
        ("rs-run-42-1-new", "s-run"),
    ] {
        tracker.observe_stdin_line(&format!(
            r#"{{"jsonrpc":"2.0","id":"{req_id}","method":"session/new","params":{{}}}}"#
        ));
        let mut hook_saw_unloaded = false;
        let created = tracker.observe_stdout_line_with(
            &format!(r#"{{"jsonrpc":"2.0","id":"{req_id}","result":{{"sessionId":"{sid}"}}}}"#),
            false,
            |_| {
                hook_saw_unloaded = !tracker.is_session_loaded(sid);
            },
        );
        assert!(
            hook_saw_unloaded,
            "on_created hook must run BEFORE mark_loaded exposes {sid}"
        );
        assert_eq!(
            created,
            Some(CreatedSessionEvent::InternalBg {
                req_id: req_id.to_owned(),
                session_id: sid.to_owned(),
            }),
            "internal background RPC {req_id} must emit InternalBg rather than User"
        );
        assert!(tracker.is_session_loaded(sid));
        assert!(tracker.is_native_session(sid));
    }

    // User-initiated session/new and session/fork emit CreatedSessionEvent::User.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"user-new-1","method":"session/new","params":{}}"#,
    );
    let mut user_hook_saw_unloaded = false;
    assert_eq!(
        tracker.observe_stdout_line_with(
            r#"{"jsonrpc":"2.0","id":"user-new-1","result":{"sessionId":"s-user"}}"#,
            false,
            |_| {
                user_hook_saw_unloaded = !tracker.is_session_loaded("s-user");
            },
        ),
        Some(CreatedSessionEvent::User("s-user".to_owned()))
    );
    assert!(
        user_hook_saw_unloaded,
        "user session/new hook must also run before mark_loaded"
    );
    tracker.observe_stdin_line(r#"{"jsonrpc":"2.0","id":42,"method":"session/fork","params":{}}"#);
    assert_eq!(
        tracker.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":42,"result":{"sessionId":"s-fork"}}"#,
            false,
        ),
        Some(CreatedSessionEvent::User("s-fork".to_owned()))
    );
}

#[test]
fn unregister_pending_prompt_load_and_evict_session_restore_idle_closeable() {
    use crate::agent_session_actor::AgentSessionActor;
    use crate::agent_turn_coord::ActiveTurnTracker;

    let interactive = AgentSessionActor::default();
    let turns = ActiveTurnTracker::with_deps(Arc::new(Mutex::new(None)), interactive.clone());

    // Mark s-1 as loaded via session/new.
    interactive
        .observe_stdin_line(r#"{"jsonrpc":"2.0","id":"new-1","method":"session/new","params":{}}"#);
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"new-1","result":{"sessionId":"s-1"}}"#,
        false,
    );
    assert!(interactive.is_idle_closeable("s-1"));

    // In-flight prompt and load block is_idle_closeable until unregistered.
    let prompt_req = r#"{"jsonrpc":"2.0","id":"p-to","method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#;
    let load_req =
        r#"{"jsonrpc":"2.0","id":"l-to","method":"session/load","params":{"sessionId":"s-1"}}"#;
    turns.observe_stdin_line(prompt_req);
    interactive.observe_stdin_line(prompt_req);
    turns.observe_stdin_line(load_req);
    interactive.observe_stdin_line(load_req);
    assert!(!interactive.is_idle_closeable("s-1"));

    turns.unregister_pending_prompt("s-1", &Value::String("p-to".to_owned()));
    assert!(!interactive.is_idle_closeable("s-1"));
    turns.unregister_loading_session("s-1", &Value::String("l-to".to_owned()));
    assert!(
        interactive.is_idle_closeable("s-1"),
        "unregistering timed-out prompt and load must restore is_idle_closeable"
    );

    // session/close evicts pending_prompt_ids and pending_load_ids so a later reload is closeable.
    interactive.observe_stdin_line(prompt_req);
    interactive.observe_stdin_line(load_req);
    interactive.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"c-1","method":"session/close","params":{"sessionId":"s-1"}}"#,
    );
    interactive.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"l-2","method":"session/load","params":{"sessionId":"s-1"}}"#,
    );
    interactive.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"l-2","result":{}}"#, false);
    assert!(
        interactive.is_idle_closeable("s-1"),
        "evict_session on session/close must purge stale pending prompt/load IDs"
    );
}

#[test]
fn bg_tools_clear_on_cancel_and_cancelled_or_error_turn_but_survive_end_turn() {
    let tracker = AgentInteractiveTracker::default();
    let start_bg = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-bg","update":{"sessionUpdate":"tool_call","toolCallId":"wf-1","name":"run_workflow","status":"in_progress"}}}"#;

    // 1. Normal end_turn preserves detached background workflow.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-ok","method":"session/prompt","params":{"sessionId":"s-bg","prompt":[]}}"#,
    );
    tracker.observe_stdout_line(start_bg, false);
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-ok","result":{"stopReason":"end_turn"}}"#,
        false,
    );
    assert!(
        tracker.has_open_background_tool("s-bg"),
        "normal end_turn must preserve detached background tool"
    );

    // 2. Inbound session/cancel clears open background tools immediately.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-bg"}}"#,
    );
    assert!(!tracker.has_open_background_tool("s-bg"));

    // 3. Cancelled prompt response clears open background tools.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-can","method":"session/prompt","params":{"sessionId":"s-bg","prompt":[]}}"#,
    );
    tracker.observe_stdout_line(start_bg, false);
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-can","result":{"stopReason":"cancelled"}}"#,
        false,
    );
    assert!(!tracker.has_open_background_tool("s-bg"));

    // 4. Errored prompt response clears open background tools.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-err","method":"session/prompt","params":{"sessionId":"s-bg","prompt":[]}}"#,
    );
    tracker.observe_stdout_line(start_bg, false);
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-err","error":{"code":-32000,"message":"boom"}}"#,
        false,
    );
    assert!(!tracker.has_open_background_tool("s-bg"));
}
