//! Pure, deterministic interleaving unit tests for [`AgentSessionWorld`].

use std::time::Instant;

use serde_json::json;

use super::*;
use crate::agent_auto_close_state::CREATED_GRACE;

#[test]
fn session_new_atomically_updates_live_empty_loaded_auto_close_and_rev() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    assert_eq!(world.snapshot().rev, 0);

    // 1. Inbound client session/new does not expose anything until stdout returns sessionId.
    let (changed, effects) = world.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "session/new",
            "params": { "cwd": "/repo/redstart" }
        })
        .to_string(),
    );
    assert!(!changed);
    assert!(effects.is_empty());

    // 2. Outbound session/new result atomically updates live_empty, loaded_sessions, auto_close,
    //    and emits EmitUserSessionCreated outside any lock.
    let (ev, changed, effects) = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "result": { "sessionId": "s-fresh-1", "configOptions": [] }
        })
        .to_string(),
        false,
        t0,
    );
    assert!(changed);
    assert_eq!(ev, Some(CreatedSessionEvent::User("s-fresh-1".to_owned())));
    assert!(matches!(
        effects.as_slice(),
        [SessionWorldEffect::EmitUserSessionCreated { session_id, cwd }]
            if session_id == "s-fresh-1" && cwd.as_deref() == Some("/repo/redstart")
    ));

    let snap = world.snapshot();
    assert_eq!(snap.rev, 1);
    assert!(snap.loaded_sessions.contains("s-fresh-1"));
    assert_eq!(snap.live_empty_user.len(), 1);
    assert_eq!(snap.live_empty_user[0].session_id, "s-fresh-1");
    assert_eq!(
        snap.live_empty_cwds.get("s-fresh-1").map(String::as_str),
        Some("/repo/redstart")
    );
    assert!(world.is_protected("s-fresh-1"));
    assert!(world.is_user_live_empty("s-fresh-1"));

    // 3. Switching away via /open + delayed sweep must NOT close the user live-empty session.
    let open_seq = world.begin_session_open_at("s-old-1", t0);
    let started = world.finish_session_open(Some("s-old-1".to_owned()), open_seq, true, true, None);
    assert!(started);
    let close_req = json!({
        "jsonrpc": "2.0",
        "id": "rs-autoclose-1",
        "method": "session/close",
        "params": { "sessionId": "s-fresh-1" }
    })
    .to_string();
    let (allowed, _, _) =
        world.try_authorize_and_record_idle_close("s-fresh-1", &close_req, None, t0);
    assert!(
        !allowed,
        "regular auto-close sweep must never close a user live-empty session"
    );
    assert!(world.snapshot().loaded_sessions.contains("s-fresh-1"));

    // 4. First prompt evicts s-fresh-1 from live_empty while keeping it loaded, bumping rev.
    let (changed, _) = world.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "session/prompt",
            "params": { "sessionId": "s-fresh-1", "prompt": [] }
        })
        .to_string(),
    );
    assert!(changed);
    let snap2 = world.snapshot();
    assert_eq!(snap2.rev, 2);
    assert!(snap2.live_empty_user.is_empty());
    assert!(snap2.loaded_sessions.contains("s-fresh-1"));
}

#[test]
fn bg_session_create_stays_hidden_pinned_and_excluded_from_user_catalog() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();

    let waiter_id = world.begin_bg_session_create("sched-99-new");
    let _ = world.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "sched-99-new",
            "method": "session/new",
            "params": { "cwd": "/repo/bg" }
        })
        .to_string(),
    );
    let (ev, changed, effects) = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "sched-99-new",
            "result": { "sessionId": "s-bg-1" }
        })
        .to_string(),
        false,
        t0,
    );
    assert!(changed);
    assert_eq!(
        ev,
        Some(CreatedSessionEvent::InternalBg {
            req_id: "sched-99-new".to_owned(),
            session_id: "s-bg-1".to_owned()
        })
    );
    assert!(matches!(
        effects.as_slice(),
        [SessionWorldEffect::EmitSessionAgent { session_id }] if session_id == "s-bg-1"
    ));

    let snap = world.snapshot();
    assert!(snap.live_empty_user.is_empty());
    assert!(snap.live_empty_hidden_ids.contains("s-bg-1"));
    assert!(world.is_protected("s-bg-1"));

    // Dropping unreserved bg guard unpins s-bg-1 cleanly.
    let _ = world.unpin_bg_create_on_drop("sched-99-new", waiter_id, false);
    assert!(!world.is_protected("s-bg-1"));
}

#[test]
fn child_reset_clears_per_child_state_atomically_and_keeps_rev_monotonic() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    assert!(world.set_running(true));
    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "session/new", "params": { "cwd": "/a" } })
            .to_string(),
    );
    let _ = world.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": 1, "result": { "sessionId": "s-1" } }).to_string(),
        false,
        t0,
    );
    let _ = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-bg-reset",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "wf-reset-1",
                    "name": "run_workflow",
                    "status": "in_progress"
                }
            }
        })
        .to_string(),
        false,
        t0,
    );
    let _ = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "perm-reset-1",
            "method": "session/request_permission",
            "params": { "sessionId": "s-1", "toolCall": { "title": "Run tests" } }
        })
        .to_string(),
        false,
        t0,
    );
    assert!(world.pending().has_for_session("s-1"));
    let rev_before = world.snapshot().rev;
    assert_eq!(world.snapshot().child_gen, 0);
    assert!(!world.snapshot().loaded_sessions.is_empty());

    let (next_gen, bg_sids, effects) = world.reset_for_new_child(t0);
    assert_eq!(next_gen, 1);
    assert_eq!(bg_sids, vec!["s-bg-reset".to_owned()]);
    assert!(matches!(
        effects.as_slice(),
        [SessionWorldEffect::NotifyAttentionChanged { session_id: None }]
    ));
    let snap = world.snapshot();
    assert_eq!(snap.child_gen, 1);
    assert!(snap.rev > rev_before, "rev must stay strictly monotonic");
    assert!(snap.loaded_sessions.is_empty());
    assert!(snap.live_empty_user.is_empty());
    assert!(snap.live_empty_hidden_ids.is_empty());
    assert!(!world.pending().has_for_session("s-1"));
}

#[test]
fn delayed_state_update_after_session_new_respects_grace_window() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": 11, "method": "session/new", "params": {} }).to_string(),
    );
    let _ = world.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": 11, "result": { "sessionId": "s-new" } }).to_string(),
        false,
        t0,
    );

    // Delayed /api/state for previous session within CREATED_GRACE is ignored.
    assert!(!world.request_sweep_at("s-prior", None, t0 + std::time::Duration::from_secs(1)));
    assert!(world.is_protected("s-new"));

    // After CREATED_GRACE expires, an explicit switch to s-prior succeeds.
    assert!(world.request_sweep_at(
        "s-prior",
        None,
        t0 + CREATED_GRACE + std::time::Duration::from_millis(10)
    ));
    assert!(world.is_protected("s-prior"));
}

#[test]
fn pending_interactive_blocks_idle_close_and_hibernation_until_cleared_atomically() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();

    // Load s-1 so it is eligible for idle close.
    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": "l-1", "method": "session/load", "params": { "sessionId": "s-1" } })
            .to_string(),
    );
    let _ = world.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": "l-1", "result": {} }).to_string(),
        false,
        t0,
    );
    assert!(world.is_idle_closeable_at("s-1", t0));

    // Receiving session/request_permission atomically stores the pending prompt inside world and
    // emits attention + push side effects for execution outside the lock.
    let (_, _, effects) = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "perm-1",
            "method": "session/request_permission",
            "params": { "sessionId": "s-1", "toolCall": { "title": "Write file" } }
        })
        .to_string(),
        false,
        t0,
    );
    assert!(world.pending().has_for_session("s-1"));
    assert!(!world.is_idle_closeable_at("s-1", t0));
    assert!(matches!(
        effects.as_slice(),
        [
            SessionWorldEffect::NotifyAttentionChanged { session_id: Some(s1) },
            SessionWorldEffect::DispatchInteractivePush {
                kind: InteractiveKind::Permission,
                session_id: s2,
                ..
            }
        ] if s1 == "s-1" && s2 == "s-1"
    ));

    // Both regular auto-close and hibernation must reject closing s-1 while pending is present.
    let close_req = json!({
        "jsonrpc": "2.0",
        "id": "rs-autoclose-1",
        "method": "session/close",
        "params": { "sessionId": "s-1" }
    })
    .to_string();
    let (allowed_sweep, _, _) =
        world.try_authorize_and_record_idle_close("s-1", &close_req, None, t0);
    assert!(!allowed_sweep);
    let (allowed_hibernate, _, _) =
        world.try_authorize_and_record_idle_close("s-1", &close_req, Some(false), t0);
    assert!(!allowed_hibernate);
    assert!(world.snapshot().loaded_sessions.contains("s-1"));
    assert!(world.pending().has_for_session("s-1"));

    // session/cancel atomically clears pending prompts and restores idle-closeability.
    let (_, cancel_effects) = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "s-1" } })
            .to_string(),
    );
    assert!(!world.pending().has_for_session("s-1"));
    assert!(matches!(
        cancel_effects.as_slice(),
        [SessionWorldEffect::NotifyAttentionChanged { session_id: Some(sid) }] if sid == "s-1"
    ));
    assert!(world.is_idle_closeable_at("s-1", t0));

    // Once idle, try_authorize_and_record_idle_close succeeds and evicts s-1 atomically.
    let (allowed, changed, _) =
        world.try_authorize_and_record_idle_close("s-1", &close_req, None, t0);
    assert!(allowed);
    assert!(changed);
    assert!(!world.snapshot().loaded_sessions.contains("s-1"));
}

#[test]
fn actor_serializes_pending_interactive_across_close_cancel_and_reset() {
    use crate::agent_session_actor::AgentSessionActor;

    let actor = AgentSessionActor::default();
    let (phone_tx, mut phone_rx) = tokio::sync::broadcast::channel(32);
    actor.set_agent_id("codex".to_owned());
    actor.set_phone_action_tx(phone_tx);

    let load_req =
        r#"{"jsonrpc":"2.0","id":"l-a","method":"session/load","params":{"sessionId":"s-act"}}"#;
    let load_reply = r#"{"jsonrpc":"2.0","id":"l-a","result":{}}"#;
    let perm_req = r#"{"jsonrpc":"2.0","id":"p-a","method":"session/request_permission","params":{"sessionId":"s-act","toolCall":{"title":"Run"}}}"#;
    let close_req =
        r#"{"jsonrpc":"2.0","id":"c-a","method":"session/close","params":{"sessionId":"s-act"}}"#;
    let cancel_req =
        r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-act"}}"#;

    actor.observe_stdin_line(load_req);
    actor.observe_stdout_line(load_reply, false);
    assert!(actor.is_idle_closeable("s-act"));

    // Permission recorded atomically under world lock blocks idle close immediately and notifies.
    actor.observe_stdout_line(perm_req, false);
    assert!(actor.has_pending_interactive("s-act"));
    assert!(!actor.is_idle_closeable("s-act"));
    assert!(!actor.try_authorize_and_record_idle_close("s-act", close_req, None));
    assert!(actor.is_session_loaded("s-act"));
    assert!(phone_rx.try_recv().is_ok());

    // Cancel clears pending atomically under the same world lock and notifies.
    actor.observe_stdin_line(cancel_req);
    assert!(!actor.has_pending_interactive("s-act"));
    assert!(actor.is_idle_closeable("s-act"));
    assert!(phone_rx.try_recv().is_ok());

    // Re-record permission and verify reset_for_new_child clears it atomically and notifies.
    actor.observe_stdout_line(perm_req, false);
    assert!(phone_rx.try_recv().is_ok());
    let (next_gen, _) = actor.reset_for_new_child();
    assert_eq!(next_gen, 1);
    assert!(!actor.has_pending_interactive("s-act"));
    assert!(actor.all_pending().is_empty());
    assert!(phone_rx.try_recv().is_ok());
}

#[test]
fn integral_float_and_null_rpc_ids_preserve_world_invariants() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();

    // Float 42.0 session/new matches canonical integer 42 stdout response atomically.
    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":42.0,"method":"session/new","params":{"cwd":"/repo/float"}}"#,
    );
    let (ev, changed, effects) = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":42,"result":{"sessionId":"s-flt"}}"#,
        false,
        t0,
    );
    assert!(changed);
    assert_eq!(ev, Some(CreatedSessionEvent::User("s-flt".to_owned())));
    assert!(matches!(
        effects.as_slice(),
        [SessionWorldEffect::EmitUserSessionCreated { session_id, cwd }]
            if session_id == "s-flt" && cwd.as_deref() == Some("/repo/float")
    ));
    assert!(world.snapshot().loaded_sessions.contains("s-flt"));
    assert!(world.is_protected("s-flt"));

    // "id": null requests do not enter pending queues, and null errors cannot evict s-flt.
    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":null,"method":"session/load","params":{"sessionId":"s-flt"}}"#,
    );
    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":null,"method":"session/prompt","params":{"sessionId":"s-flt","prompt":[]}}"#,
    );
    assert!(world.is_idle_closeable_at("s-flt", t0));
    let (_, err_changed, _) = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"session not found"}}"#,
        false,
        t0,
    );
    assert!(!err_changed);
    assert!(world.snapshot().loaded_sessions.contains("s-flt"));
}

#[test]
fn json_escapes_do_not_bypass_stdin_live_empty_or_interactive_guards() {
    use crate::agent_session_actor::AgentSessionActor;

    let actor = AgentSessionActor::default();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":9,"me\u0074hod":"session\/new","params":{"cwd":"/repo/esc"}}"#,
    );
    actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":9,"result":{"sessionId":"s-esc","configOptions":[]}}"#,
        false,
    );
    assert!(actor.is_user_live_empty("s-esc"));
    assert!(actor.is_session_loaded("s-esc"));

    assert!(
        actor
            .try_handle_live_empty_load(
                r#"{"jsonrpc":"2.0","id":10,"method":"session\/load","params":{"sessionId":"s-esc"}}"#,
            )
            .is_some()
    );
    assert!(
        actor
            .try_handle_live_empty_load(
                r#"{"jsonrpc":"2.0","id":11,"method":"session\u002fresume","params":{"sessionId":"s-esc"}}"#,
            )
            .is_some()
    );

    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":12,"\u006dethod":"session/prompt","params":{"sessionId":"s-esc","prompt":[]}}"#,
    );
    assert!(!actor.is_user_live_empty("s-esc"));

    actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"perm-esc","method":"session/request_permission","params":{"sessionId":"s-esc","toolCall":{"title":"Run"}}}"#,
        false,
    );
    assert!(actor.has_pending_interactive("s-esc"));
    assert!(
        actor
            .resolve_by_client_response(
                r#"{"jsonrpc":"2.0","\u0069d":"perm-esc","result":{"outcome":{"outcome":"selected"}}}"#,
            )
            .is_some()
    );
    assert!(!actor.has_pending_interactive("s-esc"));

    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":13,"\u006dethod":"session\/close","params":{"sessionId":"s-esc"}}"#,
    );
    assert!(!actor.is_session_loaded("s-esc"));
}

#[test]
fn malformed_id_only_response_and_empty_method_do_not_corrupt_state() {
    let actor = crate::agent_session_actor::AgentSessionActor::default();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"l-1","method":"session/load","params":{"sessionId":"s-mal"}}"#,
    );
    // Missing both result and error must not mark s-mal loaded or drop pending load.
    let _ = actor.observe_stdout_line(r#"{"jsonrpc":"2.0","id":"l-1"}"#, false);
    assert!(!actor.is_session_loaded("s-mal"));
    assert!(!actor.is_idle_closeable("s-mal"));

    // Empty "method" string must not swallow a valid response.
    let _ = actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"","id":"l-1","result":{"sessionId":"s-mal"}}"#,
        false,
    );
    assert!(actor.is_session_loaded("s-mal"));
    assert!(actor.is_idle_closeable("s-mal"));

    // Generation-checked retry stdin must reject stale child generations without blocking idle close.
    let (next_gen, _) = actor.reset_for_new_child();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"l-2","method":"session/load","params":{"sessionId":"s-mal"}}"#,
    );
    let _ = actor.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"l-2","result":{"sessionId":"s-mal"}}"#,
        false,
    );
    assert!(actor.is_idle_closeable("s-mal"));
    assert!(!actor.observe_stdin_line_if_gen(
        next_gen - 1,
        r#"{"jsonrpc":"2.0","id":"p-stale","method":"session/prompt","params":{"sessionId":"s-mal","prompt":[]}}"#,
    ));
    assert!(actor.is_idle_closeable("s-mal"));
}
