//! Pure, deterministic interleaving unit tests for [`AgentSessionWorld`].

use std::time::Instant;

use serde_json::json;

use super::*;
use crate::agent_auto_close_state::CREATED_GRACE;
use crate::agent_session_actor::AgentSessionActor;

#[test]
fn session_new_atomically_updates_live_empty_loaded_auto_close_and_rev() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    assert_eq!(world.snapshot().rev, 0);

    let (changed, effects) = world.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "session/new",
            "params": { "cwd": "/repo/redstart" }
        })
        .to_string(),
        t0,
    );
    assert!(!changed);
    assert!(effects.is_empty());

    let out = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "result": { "sessionId": "s-fresh-1", "configOptions": [] }
        })
        .to_string(),
        false,
        t0,
    );
    assert!(out.snapshot_changed);
    assert_eq!(
        out.created,
        Some(CreatedSessionEvent::User("s-fresh-1".to_owned()))
    );
    assert!(matches!(
        out.effects.as_slice(),
        [
            SessionWorldEffect::EmitUserSessionCreated { session_id, cwd },
            SessionWorldEffect::BroadcastCatalogChanged { reason: crate::catalog_rev::CatalogChangeReason::SessionCreated, .. },
        ] if session_id == "s-fresh-1" && cwd.as_deref() == Some("/repo/redstart")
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
    assert!(world.auto_close.is_protected("s-fresh-1"));
    assert!(world.live_empty.is_user_live_empty("s-fresh-1"));

    let open_seq = world.auto_close.begin_session_open_at("s-old-1", t0);
    let started = world.auto_close.finish_session_open(
        Some("s-old-1".to_owned()),
        open_seq,
        true,
        true,
        None,
    );
    assert!(started);
    let close_req = json!({
        "jsonrpc": "2.0",
        "id": "rs-autoclose-1",
        "method": "session/close",
        "params": { "sessionId": "s-fresh-1" }
    })
    .to_string();
    let (allowed, _, _) =
        world.try_authorize_and_record_idle_close(None, "s-fresh-1", &close_req, None, t0);
    assert!(
        !allowed,
        "regular auto-close sweep must never close a user live-empty session"
    );
    assert!(world.snapshot().loaded_sessions.contains("s-fresh-1"));

    // First prompt atomically evicts s-fresh-1 from live_empty, marks active turn, and bumps rev.
    let (changed, _) = world.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "session/prompt",
            "params": { "sessionId": "s-fresh-1", "prompt": [] }
        })
        .to_string(),
        t0,
    );
    assert!(changed);
    let snap2 = world.snapshot();
    assert_eq!(snap2.rev, 2);
    assert!(snap2.live_empty_user.is_empty());
    assert!(snap2.loaded_sessions.contains("s-fresh-1"));
    assert_eq!(snap2.active_turns.len(), 1);
    assert_eq!(snap2.active_turns[0].session_id, "s-fresh-1");
}

#[test]
fn bg_session_create_stays_hidden_pinned_and_excluded_from_user_catalog() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();

    let waiter_id = world.auto_close.begin_bg_session_create("sched-99-new");
    let _ = world.observe_stdin_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "sched-99-new",
            "method": "session/new",
            "params": { "cwd": "/repo/bg" }
        })
        .to_string(),
        t0,
    );
    let out = world.observe_stdout_line(
        &json!({
            "jsonrpc": "2.0",
            "id": "sched-99-new",
            "result": { "sessionId": "s-bg-1" }
        })
        .to_string(),
        false,
        t0,
    );
    assert!(out.snapshot_changed);
    assert_eq!(
        out.created,
        Some(CreatedSessionEvent::InternalBg {
            req_id: "sched-99-new".to_owned(),
            session_id: "s-bg-1".to_owned()
        })
    );
    assert!(matches!(
        out.effects.as_slice(),
        [SessionWorldEffect::EmitSessionAgent { session_id }] if session_id == "s-bg-1"
    ));

    let snap = world.snapshot();
    assert!(snap.live_empty_user.is_empty());
    assert!(snap.live_empty_hidden_ids.contains("s-bg-1"));
    assert!(world.auto_close.is_protected("s-bg-1"));

    let _ = world
        .auto_close
        .unpin_bg_create_on_drop("sched-99-new", waiter_id, false);
    assert!(!world.auto_close.is_protected("s-bg-1"));
}

#[test]
fn child_reset_clears_per_child_state_atomically_and_keeps_rev_monotonic() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    assert!(world.set_running(true));
    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "session/new", "params": { "cwd": "/a" } })
            .to_string(),
        t0,
    );
    let _ = world.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": 1, "result": { "sessionId": "s-1" } }).to_string(),
        false,
        t0,
    );
    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": { "sessionId": "s-fg-reset", "prompt": [] } })
            .to_string(),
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
    assert!(world.pending.has_for_session("s-1"));
    let rev_before = world.snapshot().rev;
    assert_eq!(world.snapshot().child_gen, 0);
    assert_eq!(world.snapshot().active_turns.len(), 2);

    let (next_gen, effects, _proto) = world.reset_for_new_child(t0);
    assert_eq!(next_gen, 1);
    let exited = effects.iter().find_map(|e| match e {
        SessionWorldEffect::EmitChildExited { session_ids } => Some(session_ids.clone()),
        _ => None,
    });
    let mut exited = exited.expect("EmitChildExited for foreground + detached bg sessions");
    exited.sort();
    assert_eq!(
        exited,
        vec!["s-bg-reset".to_owned(), "s-fg-reset".to_owned()]
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        SessionWorldEffect::NotifyAttentionChanged { session_id: None }
    )));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, SessionWorldEffect::NotifyIdle))
    );

    let snap = world.snapshot();
    assert_eq!(snap.child_gen, 1);
    assert!(snap.rev > rev_before, "rev must stay strictly monotonic");
    assert!(snap.loaded_sessions.is_empty());
    assert!(snap.live_empty_user.is_empty());
    assert!(snap.live_empty_hidden_ids.is_empty());
    assert!(snap.active_turns.is_empty());
    assert!(!world.pending.has_for_session("s-1"));
}

#[test]
fn delayed_state_update_after_session_new_respects_grace_window() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": 11, "method": "session/new", "params": {} }).to_string(),
        t0,
    );
    let _ = world.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": 11, "result": { "sessionId": "s-new" } }).to_string(),
        false,
        t0,
    );

    assert!(!world.auto_close.request_sweep_at(
        "s-prior",
        None,
        t0 + std::time::Duration::from_secs(1)
    ));
    assert!(world.auto_close.is_protected("s-new"));

    assert!(world.auto_close.request_sweep_at(
        "s-prior",
        None,
        t0 + CREATED_GRACE + std::time::Duration::from_millis(10)
    ));
    assert!(world.auto_close.is_protected("s-prior"));
}

#[test]
fn pending_interactive_blocks_idle_close_and_hibernation_until_cleared_atomically() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();

    let _ = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "id": "l-1", "method": "session/load", "params": { "sessionId": "s-1" } })
            .to_string(),
        t0,
    );
    let _ = world.observe_stdout_line(
        &json!({ "jsonrpc": "2.0", "id": "l-1", "result": {} }).to_string(),
        false,
        t0,
    );
    assert!(world.is_idle_closeable_at("s-1", t0));

    let out = world.observe_stdout_line(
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
    assert!(world.pending.has_for_session("s-1"));
    assert!(!world.is_idle_closeable_at("s-1", t0));
    assert!(matches!(
        out.effects.as_slice(),
        [
            SessionWorldEffect::NotifyAttentionChanged { session_id: Some(s1) },
            SessionWorldEffect::DispatchInteractivePush {
                kind: InteractiveKind::Permission,
                session_id: s2,
                ..
            }
        ] if s1 == "s-1" && s2 == "s-1"
    ));

    let close_req = json!({
        "jsonrpc": "2.0",
        "id": "rs-autoclose-1",
        "method": "session/close",
        "params": { "sessionId": "s-1" }
    })
    .to_string();
    let (allowed_sweep, _, _) =
        world.try_authorize_and_record_idle_close(None, "s-1", &close_req, None, t0);
    assert!(!allowed_sweep);
    let (allowed_hibernate, _, _) =
        world.try_authorize_and_record_idle_close(None, "s-1", &close_req, Some(false), t0);
    assert!(!allowed_hibernate);
    assert!(world.snapshot().loaded_sessions.contains("s-1"));
    assert!(world.pending.has_for_session("s-1"));

    let (_, cancel_effects) = world.observe_stdin_line(
        &json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "s-1" } })
            .to_string(),
        t0,
    );
    assert!(!world.pending.has_for_session("s-1"));
    assert!(matches!(
        cancel_effects.as_slice(),
        [SessionWorldEffect::NotifyAttentionChanged { session_id: Some(sid) }] if sid == "s-1"
    ));
    assert!(world.is_idle_closeable_at("s-1", t0));

    let (allowed, changed, _) =
        world.try_authorize_and_record_idle_close(None, "s-1", &close_req, None, t0);
    assert!(allowed);
    assert!(changed);
    assert!(!world.snapshot().loaded_sessions.contains("s-1"));
}

#[test]
fn actor_serializes_pending_interactive_across_close_cancel_and_reset() {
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
    let _ = actor.observe_stdout_line(load_reply, false);
    assert!(actor.is_idle_closeable("s-act"));

    let _ = actor.observe_stdout_line(perm_req, false);
    assert!(actor.has_pending_interactive("s-act"));
    assert!(!actor.is_idle_closeable("s-act"));
    assert!(
        actor
            .try_authorize_and_record_idle_close(
                None,
                "s-act",
                close_req.to_owned(),
                None,
                |_| panic!("rejected idle close must not invoke commit"),
            )
            .is_none()
    );
    assert!(actor.is_session_loaded("s-act"));
    assert!(phone_rx.try_recv().is_ok());

    actor.observe_stdin_line(cancel_req);
    assert!(!actor.has_pending_interactive("s-act"));
    assert!(actor.is_idle_closeable("s-act"));
    assert!(phone_rx.try_recv().is_ok());

    let _ = actor.observe_stdout_line(perm_req, false);
    assert!(phone_rx.try_recv().is_ok());
    let next_gen = actor.reset_for_new_child();
    assert_eq!(next_gen, 1);
    assert!(!actor.has_pending_interactive("s-act"));
    assert!(actor.all_pending().is_empty());
    assert!(phone_rx.try_recv().is_ok());
}

#[test]
fn integral_float_and_null_rpc_ids_preserve_world_invariants() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();

    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":42.0,"method":"session/new","params":{"cwd":"/repo/float"}}"#,
        t0,
    );
    let out = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":42,"result":{"sessionId":"s-flt"}}"#,
        false,
        t0,
    );
    assert!(out.snapshot_changed);
    assert_eq!(
        out.created,
        Some(CreatedSessionEvent::User("s-flt".to_owned()))
    );
    assert!(matches!(
        out.effects.as_slice(),
        [
            SessionWorldEffect::EmitUserSessionCreated { session_id, cwd },
            SessionWorldEffect::BroadcastCatalogChanged { reason: crate::catalog_rev::CatalogChangeReason::SessionCreated, .. },
        ] if session_id == "s-flt" && cwd.as_deref() == Some("/repo/float")
    ));
    assert!(world.snapshot().loaded_sessions.contains("s-flt"));
    assert!(world.auto_close.is_protected("s-flt"));

    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":null,"method":"session/load","params":{"sessionId":"s-flt"}}"#,
        t0,
    );
    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":null,"method":"session/prompt","params":{"sessionId":"s-flt","prompt":[]}}"#,
        t0,
    );
    assert!(world.is_idle_closeable_at("s-flt", t0));
    let err_out = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"session not found"}}"#,
        false,
        t0,
    );
    assert!(!err_out.snapshot_changed);
    assert!(world.snapshot().loaded_sessions.contains("s-flt"));
}

#[test]
fn json_escapes_do_not_bypass_stdin_live_empty_or_interactive_guards() {
    let actor = AgentSessionActor::default();
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":9,"me\u0074hod":"session\/new","params":{"cwd":"/repo/esc"}}"#,
    );
    let _ = actor.observe_stdout_line(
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

    let _ = actor.observe_stdout_line(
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
