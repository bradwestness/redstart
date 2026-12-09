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
