use std::time::Instant;

use serde_json::{Value, json};

use crate::agent_interactive::AgentInteractiveTracker;
use crate::agent_session_snapshot::SessionWorldEffect;
use crate::agent_session_world::AgentSessionWorld;
use crate::catalog_rev::CatalogChangeReason;

fn prompt_frame(id: &str, sid: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": { "sessionId": sid, "prompt": [] }
    })
    .to_string()
}

fn tool_frame(sid: &str, update: &Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": { "sessionId": sid, "update": update }
    })
    .to_string()
}

#[test]
fn completed_async_spawns_retained_during_prompt_and_cleared_on_finish_or_cancel() {
    let tracker = AgentInteractiveTracker::default();
    let prompt = prompt_frame("p-1", "s-sp");
    let end_turn = r#"{"jsonrpc":"2.0","id":"p-1","result":{"stopReason":"end_turn"}}"#;

    // 1. invoke_subagent returning immediate completed (partial update) stays open until end_turn.
    tracker.observe_stdin_line(&prompt);
    tracker.observe_stdout_line(
        &tool_frame(
            "s-sp",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "sa-1", "name": "invoke_subagent", "status": "in_progress" }),
        ),
        false,
    );
    tracker.observe_stdout_line(
        &tool_frame(
            "s-sp",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "sa-1", "status": "completed", "rawOutput": "Created the following subagent" }),
        ),
        false,
    );
    assert!(tracker.has_open_background_tool("s-sp"));
    tracker.observe_stdout_line(end_turn, false);
    assert!(!tracker.has_open_background_tool("s-sp"));

    // 2. Single-frame completed send_message, run_workflow, schedule retained until cancel.
    for (tid, name, expected_label) in [
        ("sm-1", "send_message", "Running subagent…"),
        ("wf-1", "run_workflow", "Running workflow…"),
        ("sc-1", "schedule", "Waiting on schedule…"),
    ] {
        tracker.observe_stdin_line(&prompt);
        tracker.observe_stdout_line(
            &tool_frame(
                "s-sp",
                &json!({ "sessionUpdate": "tool_call", "toolCallId": tid, "name": name, "status": "completed" }),
            ),
            false,
        );
        assert!(tracker.has_open_background_tool("s-sp"), "{name} retained");
        let turns = tracker.open_background_turns_at(Instant::now());
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].label, expected_label);
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-sp"}}"#,
        );
        assert!(!tracker.has_open_background_tool("s-sp"), "{name} cleared");
        tracker.observe_stdout_line(end_turn, false);
    }

    // 3. Failed invoke_subagent is evicted immediately.
    tracker.observe_stdin_line(&prompt);
    tracker.observe_stdout_line(
        &tool_frame(
            "s-sp",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "sa-fail", "name": "invoke_subagent", "status": "in_progress" }),
        ),
        false,
    );
    tracker.observe_stdout_line(
        &tool_frame(
            "s-sp",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "sa-fail", "status": "failed" }),
        ),
        false,
    );
    assert!(!tracker.has_open_background_tool("s-sp"));
    tracker.observe_stdout_line(end_turn, false);
}

#[test]
fn completed_spawn_clears_on_end_turn_while_in_progress_workflow_survives() {
    let tracker = AgentInteractiveTracker::default();
    let end_turn = r#"{"jsonrpc":"2.0","id":"p-1","result":{"stopReason":"end_turn"}}"#;
    tracker.observe_stdin_line(&prompt_frame("p-1", "s-mix"));
    tracker.observe_stdout_line(
        &tool_frame(
            "s-mix",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "sa-mix", "name": "invoke_subagent", "status": "completed" }),
        ),
        false,
    );
    tracker.observe_stdout_line(
        &tool_frame(
            "s-mix",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "wf-mix", "name": "run_workflow", "status": "in_progress" }),
        ),
        false,
    );
    tracker.observe_stdout_line(end_turn, false);
    assert!(tracker.has_open_background_tool("s-mix"));
    tracker.observe_stdout_line(
        &tool_frame(
            "s-mix",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "wf-mix", "status": "completed" }),
        ),
        false,
    );
    assert!(!tracker.has_open_background_tool("s-mix"));
}

#[test]
fn backgrounded_run_command_tracked_without_false_positives() {
    let tracker = AgentInteractiveTracker::default();
    let end_turn = r#"{"jsonrpc":"2.0","id":"p-cmd","result":{"stopReason":"end_turn"}}"#;
    tracker.observe_stdin_line(&prompt_frame("p-cmd", "s-cmd"));

    // Synchronous run_command whose output mentions "running in the background" must NOT match.
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "c-sync", "name": "run_command", "status": "in_progress" }),
        ),
        false,
    );
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c-sync", "status": "completed", "rawOutput": "Command exited with code 0.\n\nCommand output:\nrunning in the background" }),
        ),
        false,
    );
    assert!(!tracker.has_open_background_tool("s-cmd"));

    // Non-command tool returning "running in the background" must NOT match.
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "rf-1", "name": "read_file", "status": "in_progress" }),
        ),
        false,
    );
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "rf-1", "status": "completed", "rawOutput": "running in the background" }),
        ),
        false,
    );
    assert!(!tracker.has_open_background_tool("s-cmd"));

    // Daemon run_command that exits immediately with exitCode must NOT stay tracked.
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "c-de", "name": "run_command", "rawInput": { "IsDaemon": true }, "status": "in_progress" }),
        ),
        false,
    );
    assert!(tracker.has_open_background_tool("s-cmd"));
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c-de", "status": "completed", "rawOutput": { "exitCode": 1 } }),
        ),
        false,
    );
    assert!(!tracker.has_open_background_tool("s-cmd"));

    // Sync-started run_command that backgrounds on partial tool_call_update IS tracked.
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "c-bg", "name": "run_command", "status": "in_progress" }),
        ),
        false,
    );
    tracker.observe_stdout_line(
        &tool_frame(
            "s-cmd",
            &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c-bg", "status": "completed", "rawOutput": "Command is still running in the background. TaskId: t-42" }),
        ),
        false,
    );
    assert!(tracker.has_open_background_tool("s-cmd"));
    tracker.observe_stdout_line(end_turn, false);
    assert!(!tracker.has_open_background_tool("s-cmd"));
}

#[test]
fn unreplied_prompt_blocks_load_after_timeout_and_rearms_on_live_stdout() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    let prompt = prompt_frame("p-idle-1", "s-1");
    let load = json!({
        "jsonrpc": "2.0", "id": "l-1", "method": "session/load", "params": { "sessionId": "s-1" }
    })
    .to_string();

    let _ = world.observe_stdin_line(&prompt, t0);
    let _ = world.unregister_pending_prompt("s-1", &json!("p-idle-1"));
    assert!(!world.turns.has_active_turn("s-1"));
    assert!(world.is_load_blocked_at("s-1", t0));
    assert!(
        !world
            .try_record_load_if_idle("s-1", json!("l-1"), &load, t0)
            .0
    );

    // Metadata-only and replay updates must NOT re-arm active turn tracking.
    let meta = tool_frame(
        "s-1",
        &json!({ "sessionUpdate": "available_commands_update", "availableCommands": [] }),
    );
    let _ = world.observe_stdout_line(&meta, false, t0);
    assert!(!world.turns.has_active_turn("s-1"));

    let thought = tool_frame(
        "s-1",
        &json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "Subagent done" } }),
    );
    let _ = world.observe_stdout_line(&thought, true, t0);
    assert!(!world.turns.has_active_turn("s-1"));

    // Live unsolicited stdout frame re-arms active turn tracking and emits TurnStarted.
    let out = world.observe_stdout_line(&thought, false, t0);
    assert!(world.turns.has_active_turn("s-1"));
    assert!(out.snapshot_changed);
    assert!(out.effects.iter().any(|e| matches!(
        e,
        SessionWorldEffect::BroadcastCatalogChanged {
            reason: CatalogChangeReason::TurnStarted,
            session_id: Some(sid),
            ..
        } if sid == "s-1"
    )));

    // Later prompt reply clears both active turn and unreplied prompt guard.
    let fin = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-idle-1","result":{"stopReason":"end_turn"}}"#,
        false,
        t0,
    );
    assert_eq!(fin.finished_session_id.as_deref(), Some("s-1"));
    assert!(!world.turns.has_active_turn("s-1"));
    assert!(!world.is_load_blocked_at("s-1", t0));
}

#[test]
fn unreplied_prompt_clears_on_cancel_restart_and_clean_followup_not_busy_error() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    let prompt = prompt_frame("p-1", "s-1");

    // Explicit session/cancel clears unreplied prompt guard immediately.
    let _ = world.observe_stdin_line(&prompt, t0);
    let _ = world.unregister_pending_prompt("s-1", &json!("p-1"));
    assert!(world.is_load_blocked_at("s-1", t0));
    let _ = world.observe_stdin_line(
        r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-1"}}"#,
        t0,
    );
    assert!(!world.is_load_blocked_at("s-1", t0));

    // Child restart clears unreplied prompt guard.
    let _ = world.observe_stdin_line(&prompt, t0);
    let _ = world.unregister_pending_prompt("s-1", &json!("p-1"));
    assert!(world.is_load_blocked_at("s-1", t0));
    let _ = world.reset_for_new_child(t0);
    assert!(!world.is_load_blocked_at("s-1", t0));

    // Busy error on a follow-up prompt preserves timed-out p-1 and its retained bg spawn;
    // clean end_turn clears both.
    let _ = world.observe_stdin_line(&prompt, t0);
    let _ = world.observe_stdout_line(
        &tool_frame(
            "s-1",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "sa-busy", "name": "invoke_subagent", "status": "completed" }),
        ),
        false,
        t0,
    );
    let _ = world.unregister_pending_prompt("s-1", &json!("p-1"));
    let _ = world.observe_stdin_line(&prompt_frame("p-2", "s-1"), t0);
    let _ = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-2","error":{"code":-32000,"message":"session is busy"}}"#,
        false,
        t0,
    );
    assert!(world.is_load_blocked_at("s-1", t0));
    assert!(world.interactive.has_open_background_tool_at("s-1", t0));
    let _ = world.observe_stdin_line(&prompt_frame("p-3", "s-1"), t0);
    let _ = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-3","result":{"stopReason":"end_turn"}}"#,
        false,
        t0,
    );
    assert!(!world.is_load_blocked_at("s-1", t0));
    assert!(!world.interactive.has_open_background_tool_at("s-1", t0));
}

#[test]
fn late_prompt_reply_clears_retained_bg_spawn_without_rearm() {
    let mut world = AgentSessionWorld::default();
    let t0 = Instant::now();
    let _ = world.observe_stdin_line(&prompt_frame("p-late", "s-late"), t0);
    let _ = world.observe_stdout_line(
        &tool_frame(
            "s-late",
            &json!({ "sessionUpdate": "tool_call", "toolCallId": "sa-late", "name": "invoke_subagent", "status": "completed" }),
        ),
        false,
        t0,
    );
    assert!(world.interactive.has_open_background_tool_at("s-late", t0));

    let _ = world.unregister_pending_prompt("s-late", &json!("p-late"));
    assert!(world.is_load_blocked_at("s-late", t0));
    assert!(world.interactive.has_open_background_tool_at("s-late", t0));

    // Late end_turn arrives directly while turn is dormant -> clears retained spawn and unreplied guard.
    let out = world.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"p-late","result":{"stopReason":"end_turn"}}"#,
        false,
        t0,
    );
    assert!(out.snapshot_changed);
    assert!(!world.interactive.has_open_background_tool_at("s-late", t0));
    assert!(!world.is_load_blocked_at("s-late", t0));
}
