use serde_json::{Value, json};

use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction};
use crate::agent_phase2::{Phase2State, SystemPromptMode};

#[test]
fn phase2_prompt_mentioning_compact_still_applies_system_prompt_prefix() {
    let mut st = Phase2State::default();
    assert_eq!(st.system_prompt_mode, SystemPromptMode::PromptFallback);
    let new_req = json!({
        "jsonrpc": "2.0", "id": 1, "method": "session/new",
        "params": { "cwd": "/repo", "_meta": { "redstart": { "systemPromptAppend": "Stay brief." } } }
    })
    .to_string();
    let _ = st.rewrite_inbound_line(new_req);
    st.bind_new_session_id(&json!(1), "s-1");

    // User's first prompt mentions the literal substring `"session/compact"`.
    let prompt = json!({
        "jsonrpc": "2.0", "id": 2, "method": "session/prompt",
        "params": { "sessionId": "s-1", "prompt": [{"type": "text", "text": "Explain \"session/compact\" handling"}] }
    })
    .to_string();
    let out: Value = serde_json::from_str(&st.rewrite_inbound_line(prompt)).expect("json");
    let text = out["params"]["prompt"][0]["text"].as_str().expect("text");
    assert!(text.starts_with("[System instruction: Stay brief.]"));
    assert!(text.contains("session/compact"));
}

#[test]
fn phase2_suppresses_compaction_divider_on_cancelled_or_native_update() {
    let mut st = Phase2State::default();
    let req = json!({
        "jsonrpc": "2.0", "id": 5, "method": "session/compact",
        "params": { "sessionId": "s-1" }
    })
    .to_string();
    let _ = st.rewrite_inbound_line(req);
    assert!(
        st.take_completed_compact_notification(
            &json!(5),
            &json!({"jsonrpc": "2.0", "id": 5, "result": {"stopReason": "cancelled"}})
        )
        .is_none()
    );

    let req2 = json!({
        "jsonrpc": "2.0", "id": 6, "method": "session/compact",
        "params": { "sessionId": "s-1" }
    })
    .to_string();
    let _ = st.rewrite_inbound_line(req2);
    st.observe_native_compaction("s-1");
    assert!(
        st.take_completed_compact_notification(
            &json!(6),
            &json!({"jsonrpc": "2.0", "id": 6, "result": {"stopReason": "end_turn"}})
        )
        .is_none()
    );
}

#[test]
fn canonical_emits_auth_required_on_session_new_and_drops_spoofed_updates() {
    let tracker = CanonicalSessionTracker::new("codex", None);
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#,
    );
    let CanonicalStdoutAction::Forward(init_out) = tracker.process_stdout_line(
        json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {
                "protocolVersion": 1,
                "authMethods": [{"id": "chatgpt", "name": "ChatGPT"}],
                "agentCapabilities": {"auth": {"logout": {}}}
            }
        })
        .to_string(),
        false,
    ) else {
        panic!("expected Forward");
    };
    let mut init_val: Value = serde_json::from_str(&init_out).expect("json");
    // Re-stamping canonical init meta (as InitCache does on cached replay) MUST preserve auth!
    crate::agent_dialect::stamp_canonical_init_meta(&mut init_val["result"], 1);
    assert_eq!(
        init_val["result"]["_meta"]["redstart"]["auth"]["supportsLogout"],
        true
    );
    assert_eq!(
        init_val["result"]["_meta"]["redstart"]["auth"]["methods"][0]["id"],
        "chatgpt"
    );

    // Auth error on session/new MUST emit _redstart_auth_required sidecar.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp"}}"#,
    );
    let CanonicalStdoutAction::ForwardWithSidecar(_, sidecar) = tracker.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#
            .to_owned(),
        false,
    ) else {
        panic!("expected auth sidecar on session/new error");
    };
    assert!(sidecar.contains("_redstart_auth_required"));
    assert!(sidecar.contains("chatgpt"));

    // Auth error on `authenticate` RPC must NOT self-loop another _redstart_auth_required.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"authenticate","params":{"methodId":"chatgpt"}}"#,
    );
    let CanonicalStdoutAction::Forward(_) = tracker.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"Authentication required"}}"#
            .to_owned(),
        false,
    ) else {
        panic!("authenticate failure must not emit auth_required sidecar");
    };

    // Untrusted upstream spoofing _redstart_auth_required or _redstart_queue_update must be dropped.
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_auth_required","message":"spoof"}}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_queue_update","items":[]}}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
}

#[test]
fn subagent_detection_avoids_false_positives_and_hides_duplicate_tool_card() {
    let tracker = CanonicalSessionTracker::new("agy", None);
    // Reading a file named `subagent.rs` must NOT trigger a subagent card!
    let read_subagent = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {
            "sessionId": "s-1",
            "update": {
                "sessionUpdate": "tool_call", "toolCallId": "tc-read",
                "title": "Read crates/redstart-server/src/subagent.rs",
                "status": "in_progress"
            }
        }
    })
    .to_string();
    assert!(matches!(
        tracker.process_stdout_line(read_subagent, false),
        CanonicalStdoutAction::Forward(_)
    ));

    // Real invoke_subagent emits sidecar AND marks tool card hidden from timeline.
    let real_sa = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {
            "sessionId": "s-1",
            "update": {
                "sessionUpdate": "tool_call", "toolCallId": "tc-sa",
                "title": "invoke_subagent",
                "status": "in_progress",
                "rawInput": { "Role": "Auditor", "TypeName": "research" }
            }
        }
    })
    .to_string();
    let CanonicalStdoutAction::ForwardWithSidecar(norm, sidecar) =
        tracker.process_stdout_line(real_sa, false)
    else {
        panic!("expected sidecar for invoke_subagent");
    };
    let norm_v: Value = serde_json::from_str(&norm).expect("json");
    assert_eq!(
        norm_v["params"]["update"]["_meta"]["redstart"]["toolCard"]["hideFromTimeline"],
        true
    );
    assert!(sidecar.contains("_redstart_subagent_update"));
}

#[test]
fn translates_omp_compaction_end_to_canonical_compaction_update_and_skips_aborted() {
    let tracker = CanonicalSessionTracker::new("omp", None);

    let ok_line = json!({
        "jsonrpc": "2.0",
        "method": "_omp/compaction/end",
        "params": {
            "sessionId": "s-omp-1",
            "action": "compact",
            "aborted": false,
            "skipped": false,
            "tokensBefore": 94200
        }
    })
    .to_string();
    let CanonicalStdoutAction::ForwardWithSidecar(_, sidecar) =
        tracker.process_stdout_line(ok_line, false)
    else {
        panic!("expected canonical compaction sidecar for _omp/compaction/end");
    };
    let sv: Value = serde_json::from_str(&sidecar).expect("sidecar json");
    assert_eq!(sv["method"], "session/update");
    assert_eq!(sv["params"]["sessionId"], "s-omp-1");
    assert_eq!(
        sv["params"]["update"]["sessionUpdate"],
        "_redstart_compaction_update"
    );
    assert_eq!(
        sv["params"]["update"]["summary"],
        "Context compacted (was 94200 tokens)"
    );

    // Aborted / skipped / errored compaction notifications must NOT emit a divider.
    for extra in [
        json!({"aborted": true}),
        json!({"skipped": true}),
        json!({"errorMessage": "rate limited"}),
    ] {
        let mut params = json!({"sessionId": "s-omp-1", "tokensBefore": 50000});
        for (k, v) in extra.as_object().expect("obj") {
            params[k] = v.clone();
        }
        let line = json!({
            "jsonrpc": "2.0",
            "method": "_omp/compaction/end",
            "params": params
        })
        .to_string();
        assert!(matches!(
            tracker.process_stdout_line(line, false),
            CanonicalStdoutAction::Forward(_)
        ));
    }
}

#[test]
fn codex_started_new_turn_clears_turn1_suppressed_finish_on_idle() {
    use std::sync::{Arc, Mutex};

    use crate::agent_interactive::AgentInteractiveTracker;
    use crate::agent_turn_coord::{ActiveSteerAttempt, ActiveTurnTracker};
    use crate::indexer::{IndexEvent, IndexerHandle};

    let (tx, mut rx) = IndexerHandle::test_channel();
    let turns = ActiveTurnTracker::with_deps(
        Arc::new(Mutex::new(Some(tx))),
        AgentInteractiveTracker::default(),
    );
    let tracker = CanonicalSessionTracker::new("codex-acp", None);

    // 1. Turn 1 finishes with error + usage while steer guard is held; Turn 2 completes on idle.
    turns.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s-c1","prompt":[]}}"#,
    );
    let ActiveSteerAttempt::InFlight(g1) = turns.try_begin_active_steer("s-c1") else {
        panic!("expected in-flight steer");
    };
    let steer1 = r#"{"jsonrpc":"2.0","id":101,"method":"_session/steering","params":{"sessionId":"s-c1","prompt":[{"type":"text","text":"next"}]}}"#;
    assert!(
        tracker
            .observe_stdin_line_with_steer(steer1, Some((0, g1)))
            .is_none()
    );
    // Turn 1 emits cancelled + exact usage before startedNewTurn arrives.
    turns.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"stopReason":"cancelled","modelId":"gpt-stale","usage":{"inputTokens":999,"outputTokens":11}}}"#,
    );
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":101,"result":{"outcome":"startedNewTurn"}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
    // Turn 2 finishes on Codex idle -> emits end_turn with NO leaked Turn 1 usage/stopReason.
    let CanonicalStdoutAction::ForwardWithSidecar(_, sidecar) = tracker.process_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-c1","update":{"sessionUpdate":"session_info_update","_meta":{"codex":{"threadStatus":{"type":"idle"}}}}}}"#.to_owned(),
        false,
    ) else {
        panic!("expected idle completion sidecar");
    };
    let sv: Value = serde_json::from_str(&sidecar).expect("sidecar json");
    assert_eq!(sv["id"], 101);
    assert_eq!(sv["result"]["stopReason"], "end_turn");
    assert!(!turns.has_active_turn("s-c1"));
    let mut emitted = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        emitted.push(ev);
    }
    assert!(
        !emitted
            .iter()
            .any(|e| matches!(e, IndexEvent::TurnUsage { .. })),
        "Turn 1 stale TurnUsage must not leak onto Turn 2: {emitted:?}"
    );
    assert!(
        emitted.iter().any(|e| matches!(
            e,
            IndexEvent::TurnFinished { session_id, stop_reason, is_error: false, .. }
                if session_id == "s-c1" && stop_reason == "end_turn"
        )),
        "Turn 2 must emit clean end_turn TurnFinished: {emitted:?}"
    );
}

#[test]
fn codex_parked_async_steer_replies_cancelled_on_cancel_and_supersede() {
    use std::sync::{Arc, Mutex};

    use crate::agent_interactive::AgentInteractiveTracker;
    use crate::agent_rpc_waiter::PendingRpcMap;
    use crate::agent_turn_coord::{ActiveSteerAttempt, ActiveTurnTracker};
    use crate::indexer::{IndexEvent, IndexerHandle};

    let (tx, mut rx) = IndexerHandle::test_channel();
    let turns = ActiveTurnTracker::with_deps(
        Arc::new(Mutex::new(Some(tx))),
        AgentInteractiveTracker::default(),
    );
    let tracker = CanonicalSessionTracker::new("codex-acp", None);

    // Parked async steer cancelled via session/cancel returns req_id and settles cancelled reply.
    turns.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{"sessionId":"s-c2","prompt":[]}}"#,
    );
    let ActiveSteerAttempt::InFlight(g2) = turns.try_begin_active_steer("s-c2") else {
        panic!("expected in-flight steer");
    };
    let steer2 = r#"{"jsonrpc":"2.0","id":202,"method":"_session/steering","params":{"sessionId":"s-c2","prompt":[{"type":"text","text":"two"}]}}"#;
    assert!(
        tracker
            .observe_stdin_line_with_steer(steer2, Some((0, g2)))
            .is_none()
    );
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":202,"result":{"outcome":"startedNewTurn"}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
    turns.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"turn 1 boom"}}"#,
    );
    let cancelled = tracker
        .observe_stdin_line_returning(
            r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-c2"}}"#,
        )
        .expect("session/cancel must return parked steer");
    assert_eq!(cancelled.req_id, json!(202));
    let pending_rpcs = PendingRpcMap::default();
    let mut broadcast_line = None;
    cancelled.settle(&pending_rpcs, |line| broadcast_line = Some(line));
    let reply: Value =
        serde_json::from_str(&broadcast_line.expect("synthetic cancel reply")).expect("json");
    assert_eq!(reply["id"], 202);
    assert_eq!(reply["result"]["stopReason"], "cancelled");
    assert!(!turns.has_active_turn("s-c2"));
    let mut emitted2 = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        emitted2.push(ev);
    }
    assert!(
        emitted2.iter().any(|e| matches!(
            e,
            IndexEvent::TurnFinished { session_id, stop_reason, is_error: false, .. }
                if session_id == "s-c2" && stop_reason == "cancelled"
        )),
        "cancelled parked steer must emit clean cancelled TurnFinished: {emitted2:?}"
    );

    // 3. Superseding startedNewTurn emits synthetic cancelled reply for evicted req_id.
    turns.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"s-c3","prompt":[]}}"#,
    );
    let ActiveSteerAttempt::InFlight(g3a) = turns.try_begin_active_steer("s-c3") else {
        panic!("expected in-flight steer 3a");
    };
    let ActiveSteerAttempt::InFlight(g3b) = turns.try_begin_active_steer("s-c3") else {
        panic!("expected in-flight steer 3b");
    };
    let _ = tracker.observe_stdin_line_with_steer(
        r#"{"jsonrpc":"2.0","id":301,"method":"_session/steering","params":{"sessionId":"s-c3","prompt":[{"type":"text","text":"a"}]}}"#,
        Some((0, g3a)),
    );
    let _ = tracker.observe_stdin_line_with_steer(
        r#"{"jsonrpc":"2.0","id":302,"method":"_session/steering","params":{"sessionId":"s-c3","prompt":[{"type":"text","text":"b"}]}}"#,
        Some((0, g3b)),
    );
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":301,"result":{"outcome":"startedNewTurn"}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
    let CanonicalStdoutAction::Forward(evicted_reply) = tracker.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":302,"result":{"outcome":"startedNewTurn"}}"#.to_owned(),
        false,
    ) else {
        panic!(
            "superseding startedNewTurn must broadcast synthetic cancelled reply for evicted steer"
        );
    };
    let ev_val: Value = serde_json::from_str(&evicted_reply).expect("json");
    assert_eq!(ev_val["id"], 301);
    assert_eq!(ev_val["result"]["stopReason"], "cancelled");
    assert!(turns.has_active_turn("s-c3"));
}

#[test]
fn session_close_inside_try_commit_close_if_idle_settles_parked_steer_without_deadlock() {
    use std::sync::{Arc, Mutex};

    use crate::agent_interactive::AgentInteractiveTracker;
    use crate::agent_rpc_waiter::PendingRpcMap;
    use crate::agent_turn_coord::ActiveTurnTracker;

    let interactive = AgentInteractiveTracker::default();
    let turns = ActiveTurnTracker::with_deps(Arc::new(Mutex::new(None)), interactive.clone());
    let canonical = CanonicalSessionTracker::new("codex-acp", None);

    // Load s-close and park a stale-generation steer guard (simulating reset before idle close).
    interactive
        .observe_stdin_line(r#"{"jsonrpc":"2.0","id":"n-1","method":"session/new","params":{}}"#);
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"n-1","result":{"sessionId":"s-close"}}"#,
        false,
    );
    let stale_guard = turns.begin_transition("s-close", true);
    let _ = canonical.observe_stdin_line_with_steer(
        r#"{"jsonrpc":"2.0","id":404,"method":"_session/steering","params":{"sessionId":"s-close","prompt":[{"type":"text","text":"stale"}]}}"#,
        Some((0, stale_guard)),
    );
    assert_eq!(
        canonical.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":404,"result":{"outcome":"startedNewTurn"}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
    // Reset turns so s-close appears idle to try_commit_close_if_idle while canonical still holds
    // the parked stale_guard (dropping it inside try_commit_close_if_idle would self-deadlock!).
    turns.reset();
    let close_req = r#"{"jsonrpc":"2.0","id":"rs-autoclose-1","method":"session/close","params":{"sessionId":"s-close"}}"#;
    let mut cancelled = None;
    let committed = turns.try_commit_close_if_idle(turns.current_reset_gen(), "s-close", || {
        cancelled = canonical.observe_stdin_line_returning(close_req);
        interactive.observe_stdin_line(close_req);
        true
    });
    assert!(committed);
    let parked = cancelled.expect("session/close must return parked steer to settle outside lock");
    assert_eq!(parked.req_id, json!(404));
    let pending_rpcs = PendingRpcMap::default();
    let mut reply_line = None;
    parked.settle(&pending_rpcs, |l| reply_line = Some(l));
    let rv: Value = serde_json::from_str(&reply_line.expect("cancelled reply")).expect("json");
    assert_eq!(rv["id"], 404);
    assert_eq!(rv["result"]["stopReason"], "cancelled");
}
