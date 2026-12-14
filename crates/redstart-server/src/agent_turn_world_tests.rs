//! Pure deterministic tests for unified turn/load coordination inside [`crate::agent_session_actor::AgentSessionActor`].

use serde_json::json;

use crate::agent_session_actor::AgentSessionActor;

#[test]
fn float_prompt_and_load_ids_complete_atomically_and_update_snapshot_active_turns() {
    let actor = AgentSessionActor::default();
    let rev0 = actor.snapshot().rev;

    // 1. Float session/load ID 10.0 blocks idle close until canonical integer 10 completes.
    actor.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 10.0,
            "method": "session/load",
            "params": { "sessionId": "s-turn-1" }
        })
        .to_string(),
    );
    assert!(actor.turns().is_loading_session("s-turn-1"));
    assert!(!actor.is_idle_closeable("s-turn-1"));

    // Replay update keeps loading active and returns loading_session_id.
    let out = actor.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": "s-turn-1", "update": { "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "hi" } } }
        })
        .to_string(),
        false,
    );
    assert_eq!(out.loading_session_id.as_deref(), Some("s-turn-1"));

    let _ = actor.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": 10, "result": {} }).to_string(),
        false,
    );
    assert!(!actor.turns().is_loading_session("s-turn-1"));
    assert!(actor.is_idle_closeable("s-turn-1"));

    // 2. Float session/prompt ID 20.0 atomically appears in snapshot.active_turns and blocks idle close.
    actor.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 20.0,
            "method": "session/prompt",
            "params": { "sessionId": "s-turn-1", "prompt": [] }
        })
        .to_string(),
    );
    let snap1 = actor.snapshot();
    assert!(snap1.rev > rev0);
    assert_eq!(snap1.active_turns.len(), 1);
    assert_eq!(snap1.active_turns[0].session_id, "s-turn-1");
    assert_eq!(snap1.active_turns[0].label, "Thinking…");
    assert!(!actor.is_idle_closeable("s-turn-1"));

    // Non-label-changing streaming chunk must NOT bump rev.
    let rev_before_chunk = snap1.rev;
    let _ = actor.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": "s-turn-1", "update": { "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "..." } } }
        })
        .to_string(),
        false,
    );
    assert_eq!(actor.snapshot().rev, rev_before_chunk);

    // Permission request updates active_turns label to "Waiting for input…" and bumps rev.
    let _ = actor.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "perm-turn-1",
            "method": "session/request_permission",
            "params": { "sessionId": "s-turn-1", "toolCall": { "title": "Edit" } }
        })
        .to_string(),
        false,
    );
    let snap2 = actor.snapshot();
    assert!(snap2.rev > rev_before_chunk);
    assert_eq!(snap2.active_turns[0].label, "Waiting for input…");
    assert!(actor.has_pending_interactive("s-turn-1"));

    // Canonical integer 20 prompt completion atomically clears active_turns + pending + bumps rev.
    let out_fin = actor.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "result": { "stopReason": "end_turn" }
        })
        .to_string(),
        false,
    );
    assert_eq!(out_fin.finished_session_id.as_deref(), Some("s-turn-1"));
    let snap3 = actor.snapshot();
    assert!(snap3.rev > snap2.rev);
    assert!(snap3.active_turns.is_empty());
    assert!(!actor.has_pending_interactive("s-turn-1"));
    assert!(actor.is_idle_closeable("s-turn-1"));
}

#[test]
fn malformed_id_only_response_and_empty_method_do_not_corrupt_state() {
    let actor = AgentSessionActor::default();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"l-1","method":"session/load","params":{"sessionId":"s-mal"}}"#,
    );
    let _ = actor.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"l-1"}"#, false);
    assert!(!actor.is_session_loaded("s-mal"));
    assert!(actor.turns().is_loading_session("s-mal"));
    assert!(!actor.is_idle_closeable("s-mal"));

    let _ = actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"","id":"l-1","result":{"sessionId":"s-mal"}}"#,
        false,
    );
    assert!(actor.is_session_loaded("s-mal"));
    assert!(!actor.turns().is_loading_session("s-mal"));
    assert!(actor.is_idle_closeable("s-mal"));

    let next_gen = actor.reset_for_new_child();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"l-2","method":"session/load","params":{"sessionId":"s-mal"}}"#,
    );
    let _ = actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"l-2","result":{"sessionId":"s-mal"}}"#,
        false,
    );
    assert!(actor.is_idle_closeable("s-mal"));
    let mut committed = false;
    assert!(
        actor
            .observe_stdin_if_gen_and_commit(
                next_gen - 1,
                r#"{"jsonrpc":"2.0","id":"p-stale","method":"session/prompt","params":{"sessionId":"s-mal","prompt":[]}}"#.to_owned(),
                |_| committed = true,
            )
            .is_none()
    );
    assert!(!committed);
    assert!(actor.is_idle_closeable("s-mal"));
}

#[test]
fn idle_close_commit_serializes_with_concurrent_open_under_world_lock() {
    let actor = AgentSessionActor::default();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"init-1","method":"session/load","params":{"sessionId":"s-close-race"}}"#,
    );
    let _ = actor.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"init-1","result":{}}"#, false);
    assert!(actor.is_session_loaded("s-close-race"));

    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::channel::<String>(4);
    let permit_close = stdin_tx.clone().try_reserve_owned().expect("permit_close");
    let permit_load = stdin_tx.try_reserve_owned().expect("permit_load");

    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

    let close_req = r#"{"jsonrpc":"2.0","id":"rs-autoclose-1","method":"session/close","params":{"sessionId":"s-close-race"}}"#.to_owned();
    let load_req = r#"{"jsonrpc":"2.0","id":"reopen-1","method":"session/load","params":{"sessionId":"s-close-race"}}"#.to_owned();

    let actor_t1 = actor.clone();
    let close_req_t1 = close_req.clone();
    let t1 = std::thread::spawn(move || {
        actor_t1.try_authorize_and_record_idle_close(
            None,
            "s-close-race",
            close_req_t1,
            None,
            |req| {
                assert!(
                    actor_t1.is_world_locked(),
                    "idle close commit must run while holding world lock"
                );
                entered_tx.send(()).expect("signal entered");
                release_rx.recv().expect("wait release");
                permit_close.send(req);
            },
        )
    });

    entered_rx.recv().expect("t1 entered commit");

    let actor_t2 = actor.clone();
    let load_req_t2 = load_req.clone();
    let t2 = std::thread::spawn(move || {
        actor_t2.observe_stdin_and_commit(load_req_t2, |req| {
            permit_load.send(req);
        })
    });

    // While t1 holds world inside commit, t2 cannot have sent load_req ahead of close_req.
    assert!(stdin_rx.try_recv().is_err());
    release_tx.send(()).expect("release t1");

    let close_order = t1.join().expect("t1 join").expect("close committed");
    let load_order = t2.join().expect("t2 join");
    assert!(
        close_order < load_order,
        "world commit_seq must match stdin_tx FIFO order"
    );

    assert_eq!(stdin_rx.try_recv().expect("first frame"), close_req);
    assert_eq!(stdin_rx.try_recv().expect("second frame"), load_req);
    assert!(actor.turns().is_loading_session("s-close-race"));
}

#[test]
fn try_record_load_if_idle_commit_serializes_with_concurrent_close_under_world_lock() {
    let actor = AgentSessionActor::default();
    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::channel::<String>(4);
    let permit_load = stdin_tx.clone().try_reserve_owned().expect("permit_load");
    let permit_close = stdin_tx.try_reserve_owned().expect("permit_close");

    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

    let load_req = r#"{"jsonrpc":"2.0","id":"load-race-1","method":"session/load","params":{"sessionId":"s-load-race"}}"#.to_owned();
    let close_req = r#"{"jsonrpc":"2.0","id":"close-race-1","method":"session/close","params":{"sessionId":"s-load-race"}}"#.to_owned();

    let actor_t1 = actor.clone();
    let load_req_t1 = load_req.clone();
    let t1 = std::thread::spawn(move || {
        actor_t1.try_record_load_if_idle("s-load-race", json!("load-race-1"), load_req_t1, |req| {
            assert!(
                actor_t1.is_world_locked(),
                "session/load commit must run while holding world lock"
            );
            entered_tx.send(()).expect("signal entered");
            release_rx.recv().expect("wait release");
            permit_load.send(req);
        })
    });

    entered_rx.recv().expect("t1 entered commit");

    let actor_t2 = actor.clone();
    let close_req_t2 = close_req.clone();
    let t2 = std::thread::spawn(move || {
        actor_t2.observe_stdin_and_commit(close_req_t2, |req| {
            permit_close.send(req);
        })
    });

    assert!(stdin_rx.try_recv().is_err());
    release_tx.send(()).expect("release t1");

    let load_order = t1.join().expect("t1 join").expect("load committed");
    let close_order = t2.join().expect("t2 join");
    assert!(
        load_order < close_order,
        "world commit_seq must match stdin_tx FIFO order"
    );

    assert_eq!(stdin_rx.try_recv().expect("first frame"), load_req);
    assert_eq!(stdin_rx.try_recv().expect("second frame"), close_req);
    assert!(!actor.turns().is_loading_session("s-load-race"));
}

#[test]
fn canonical_idle_close_and_aborted_load_preserve_newer_session_state() {
    use crate::agent_canonical::CanonicalSessionTracker;
    use crate::mcp_context_tokens::{McpContextTokenStore, McpCorrelationContext};

    let canonical = CanonicalSessionTracker::new("codex", None);
    let store = McpContextTokenStore::default();
    canonical.attach_ctx_tokens("codex".to_owned(), store.clone());

    let tok_old = store.issue(McpCorrelationContext {
        run_id: String::new(),
        session_id: "s-tok".to_owned(),
        agent_id: "codex".to_owned(),
        cwd: "/repo/a".to_owned(),
    });
    let seq_before_close = canonical.current_ctx_token_seq();

    // Simulate a concurrent reopen issuing a fresh token after close_session_if_idle snapshotted seq.
    let tok_new = store.issue(McpCorrelationContext {
        run_id: "run-reopen".to_owned(),
        session_id: "s-tok".to_owned(),
        agent_id: "codex".to_owned(),
        cwd: "/repo/a".to_owned(),
    });

    // Simulate a newly started guarded async steer on s-tok after idle close released world lock.
    let actor = AgentSessionActor::default();
    let guard = actor.turns().begin_transition("s-tok", true);
    let steer_line = r#"{"jsonrpc":"2.0","id":77,"method":"_session/steering","params":{"sessionId":"s-tok","prompt":[]}}"#;
    assert!(
        canonical
            .observe_stdin_line_with_steer(steer_line, Some((1, guard)))
            .is_none()
    );
    let _ = canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":77,"result":{"outcome":"startedNewTurn"}}"#.to_owned(),
        false,
    );

    // Delayed idle-close canonical cleanup must revoke tok_old, preserve tok_new, and NOT cancel guarded steer.
    assert!(
        canonical
            .observe_idle_close("s-tok", 0, seq_before_close)
            .is_none()
    );
    assert!(store.resolve(&tok_old).is_none());
    assert!(store.resolve(&tok_new).is_some());
    assert!(actor.turns().has_active_turn("s-tok"));

    // Aborted session/load cleanup removes pre-registered pending_load_ids entry cleanly.
    let load_line = r#"{"jsonrpc":"2.0","id":"aborted-load-1","method":"session/load","params":{"sessionId":"s-aborted","cwd":"/repo/stale"}}"#;
    assert!(canonical.observe_stdin_line_returning(load_line).is_none());
    canonical.abort_staged_load(&json!("aborted-load-1"), None);
    let _ = canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":"aborted-load-1","result":{}}"#.to_owned(),
        false,
    );
    assert!(canonical.session_cwd("s-aborted").is_none());
}
