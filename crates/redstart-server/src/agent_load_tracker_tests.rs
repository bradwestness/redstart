use super::*;
use crate::agent::OutboundFrame;

#[test]
fn client_load_tracker_isolates_replays_and_prevents_id_collisions() {
    let mut viewer = ClientLoadTracker::default();
    let mut loader = ClientLoadTracker::default();
    let rewritten = loader.rewrite_inbound(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/load","params":{"sessionId":"s-1"}}"#
            .to_owned(),
    );
    let mapped_id = serde_json::from_str::<Value>(&rewritten).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(mapped_id.starts_with("rs-cload-"));

    // Unrelated client response with id: 1 must NOT clear loader's session/load state.
    let other_resp = OutboundFrame {
        seq: None,
        line: r#"{"jsonrpc":"2.0","id":1,"result":{"sessions":[]}}"#.to_owned(),
        finished_session_id: None,
        is_loading: false,
        loading_session_id: None,
    };
    assert!(loader.transform_outbound(&other_resp).is_some());

    let replay_frame = OutboundFrame {
        seq: None,
        line: r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk"}}}"#.to_owned(),
        finished_session_id: None,
        is_loading: true,
        loading_session_id: Some("s-1".to_owned()),
    };
    assert!(viewer.transform_outbound(&replay_frame).is_none());
    assert!(loader.transform_outbound(&replay_frame).is_some());

    let done_resp = OutboundFrame {
        seq: None,
        line: format!(r#"{{"jsonrpc":"2.0","id":"{mapped_id}","result":{{}}}}"#),
        finished_session_id: None,
        is_loading: false,
        loading_session_id: None,
    };
    assert!(viewer.transform_outbound(&done_resp).is_none());
    let restored = loader
        .transform_outbound(&done_resp)
        .expect("owner receives restored id");
    assert_eq!(serde_json::from_str::<Value>(&restored).unwrap()["id"], 1);
    assert!(loader.transform_outbound(&replay_frame).is_none());
}

#[test]
fn rejects_reserved_internal_rpc_ids_with_or_without_method() {
    for frame in [
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","method":"_noop"}"#,
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0"}"#,
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","result":{}}"#,
    ] {
        let spoof =
            reject_reserved_client_rpc_id(frame).expect("spoofed internal id must be rejected");
        let parsed: Value = serde_json::from_str(&spoof).unwrap();
        assert_eq!(parsed["id"], "qprompt-1-0");
        assert_eq!(parsed["error"]["code"], -32600);
    }

    // Normal client requests and legitimate client responses to agent requests are allowed.
    assert!(
        reject_reserved_client_rpc_id(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/list","params":{}}"#
        )
        .is_none()
    );
    assert!(
        reject_reserved_client_rpc_id(r#"{"jsonrpc":"2.0","id":"perm-1","result":{}}"#).is_none()
    );

    // Internal `rs-autoclose-*` RPC IDs must be rejected inbound and suppressed outbound.
    let autoclose_req = r#"{"jsonrpc":"2.0","id":"rs-autoclose-1","method":"session/close","params":{"sessionId":"s-1"}}"#;
    assert!(validate_client_rpc_metadata(autoclose_req).is_some());
    assert!(reject_reserved_client_rpc_id(autoclose_req).is_some());
    let autoclose_ok = r#"{"jsonrpc":"2.0","id":"rs-autoclose-1","result":{}}"#;
    let autoclose_err =
        r#"{"jsonrpc":"2.0","id":"rs-autoclose-2","error":{"code":-32601,"message":"not found"}}"#;
    assert!(is_internal_host_rpc_frame(autoclose_ok));
    assert!(is_internal_host_rpc_frame(autoclose_err));
    let mut tracker = ClientLoadTracker::default();
    for line in [
        autoclose_ok,
        autoclose_err,
        r#"{"jsonrpc":"2.0","id":"rt-deadbeef-1","result":{}}"#,
    ] {
        assert!(is_internal_host_rpc_frame(line));
        let frame = OutboundFrame {
            seq: None,
            line: line.to_owned(),
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(tracker.transform_outbound(&frame).is_none());
    }
    assert!(is_reserved_internal_rpc_id_str("rt-deadbeef-1"));
    let rt_req = r#"{"jsonrpc":"2.0","id":"rt-deadbeef-1","method":"session/prompt","params":{"sessionId":"s-1"}}"#;
    assert!(validate_client_rpc_metadata(rt_req).is_some());
    assert!(reject_reserved_client_rpc_id(rt_req).is_some());
}

#[test]
fn clear_stale_session_preserves_fresh_and_streaming_loads_and_clears_stalled_loads() {
    let tracker = SessionLoadTracker::default();
    tracker.record_load("s-fresh", Value::String("rs-open-load-1".to_owned()));
    assert!(tracker.has_active_load("s-fresh", STALE_LOAD_IDLE_THRESHOLD));
    // Freshly started load before first replay frame arrives must be preserved within idle_threshold.
    tracker.clear_stale_session("s-fresh", STALE_LOAD_IDLE_THRESHOLD);
    assert!(tracker.is_loading("s-fresh"));
    // Once idle threshold elapses with no activity, clear_stale_session clears it.
    tracker.clear_stale_session("s-fresh", Duration::ZERO);
    assert!(!tracker.is_loading("s-fresh"));

    tracker.record_load("s-stream", Value::String("rs-open-load-2".to_owned()));
    assert!(tracker.note_replay_update("s-stream"));
    // Actively streaming replay within idle threshold: must be preserved across prompt enqueue.
    tracker.clear_stale_session("s-stream", STALE_LOAD_IDLE_THRESHOLD);
    assert!(tracker.is_loading("s-stream"));
    // Once idle threshold elapses (0ns threshold simulates stall), clear_stale_session clears it.
    tracker.clear_stale_session("s-stream", Duration::ZERO);
    assert!(!tracker.is_loading("s-stream"));
}

#[tokio::test]
async fn wait_for_prompts_idle_wakes_immediately_and_reservation_is_atomic() {
    let tracker = crate::agent_turn_coord::ActiveTurnTracker::default();
    let res1 = tracker.try_begin_dispatch_reservation("s-1");
    assert!(res1.is_some());
    assert!(tracker.try_begin_dispatch_reservation("s-1").is_none());
    drop(res1);
    assert!(!tracker.has_active_turn("s-1"));

    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-1","method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );
    let (_gen_tx, mut gen_rx) = tokio::sync::watch::channel(0u64);
    let (_preempt_tx, mut preempt_rx) =
        tokio::sync::watch::channel(crate::agent_rpc_waiter::PreemptState::default());
    let t2 = tracker.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(15)).await;
        t2.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":"p-1","result":{"stopReason":"cancelled"}}"#,
        );
    });
    let started = tokio::time::Instant::now();
    assert!(
        tracker
            .wait_for_prompts_idle(
                "s-1",
                &mut gen_rx,
                0,
                &mut preempt_rx,
                0,
                Duration::from_secs(5),
            )
            .await
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"qload-9","method":"session/load","params":{"sessionId":"s-9"}}"#,
    );
    assert!(tracker.is_loading_session("s-9"));
    tracker.unregister_loading_session("s-9", &Value::String("qload-9".to_owned()));
    assert!(!tracker.is_loading_session("s-9"));
}

#[test]
fn interactive_tracker_tracks_bg_tools_loaded_sessions_and_pending_elicitations() {
    use crate::agent_interactive::{AgentInteractiveTracker, InteractiveKind};
    let tracker = AgentInteractiveTracker::default();
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-wf","update":{"sessionUpdate":"tool_call","toolCallId":"call-wf-1","name":"run_workflow","title":"Run run_workflow","status":"in_progress"}}}"#,
        false,
    );
    assert!(tracker.has_open_background_tool("s-wf"));
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-wf","update":{"sessionUpdate":"tool_call_update","toolCallId":"call-wf-1","status":"completed"}}}"#,
        false,
    );
    assert!(!tracker.has_open_background_tool("s-wf"));

    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":7,"method":"session/new","params":{"cwd":"/repo"}}"#,
    );
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":7,"result":{"sessionId":"s-new"}}"#,
        false,
    );
    assert!(tracker.is_session_loaded("s-new"));

    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"1","method":"elicitation/create","params":{"sessionId":"s-el","mode":"form","message":"Choose option","elicitationId":"el-abc"}}"#,
        false,
    );
    assert_eq!(tracker.pending_for_session("s-el").0.len(), 1);
    let resolved = tracker
        .resolve_by_client_response(
            r#"{"jsonrpc":"2.0","id":"1","result":{"action":"accept","content":{"q1":"1"}}}"#,
        )
        .expect("should match pending elicitation");
    assert_eq!(resolved.session_id, "s-el");
    assert_eq!(resolved.kind, InteractiveKind::Elicitation);
    assert_eq!(tracker.pending_for_session("s-el").0.len(), 0);

    tracker.reset();
    assert!(!tracker.is_session_loaded("s-new"));
    assert!(!tracker.is_native_session("s-new"));
}

#[test]
fn resolve_by_client_response_handles_nested_method_and_rejects_requests() {
    use crate::agent_interactive::{AgentInteractiveTracker, InteractiveKind};

    let tracker = AgentInteractiveTracker::default();
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"el-method","method":"elicitation/create","params":{"sessionId":"s-m","mode":"form","message":"HTTP verb","elicitationId":"eid-m"}}"#,
        false,
    );
    // Request with top-level "method" sharing the same ID must NOT resolve it.
    assert!(
        tracker
            .resolve_by_client_response(
                r#"{"jsonrpc":"2.0","id":"el-method","method":"session/prompt","params":{"sessionId":"s-m"}}"#,
            )
            .is_none()
    );
    // Frame without result or error must NOT resolve it.
    assert!(
        tracker
            .resolve_by_client_response(r#"{"jsonrpc":"2.0","id":"el-method"}"#)
            .is_none()
    );
    assert_eq!(tracker.pending_for_session("s-m").0.len(), 1);

    // Valid client response whose nested payload contains a "method" key MUST resolve it.
    let resolved = tracker
        .resolve_by_client_response(
            r#"{"jsonrpc":"2.0","id":"el-method","result":{"action":"accept","content":{"method":"POST"}}}"#,
        )
        .expect("response containing nested method field must resolve pending elicitation");
    assert_eq!(resolved.session_id, "s-m");
    assert_eq!(resolved.kind, InteractiveKind::Elicitation);
    assert_eq!(resolved.elicitation_id.as_deref(), Some("eid-m"));
    assert_eq!(tracker.pending_for_session("s-m").0.len(), 0);
}

#[test]
fn pending_interactive_clears_on_guarded_finish_cancel_timeout_and_replaces_reused_ids() {
    use crate::agent_interactive::AgentInteractiveTracker;
    use crate::agent_turn_coord::ActiveTurnTracker;

    let interactive = AgentInteractiveTracker::default();
    let turns = ActiveTurnTracker::with_deps(Arc::new(Mutex::new(None)), interactive.clone());

    // 1. Guarded prompt (e.g. WS client prompt holding turn_guard with steer_pending == 1):
    //    prompt response arrives while guard is held -> ActiveTurnTracker defers finished_sid,
    //    yet pending_interactive MUST be cleared immediately.
    let guard = turns.begin_transition("s-g", false);
    let prompt_req = r#"{"jsonrpc":"2.0","id":"p-1","method":"session/prompt","params":{"sessionId":"s-g","prompt":[]}}"#;
    turns.observe_stdin_line(prompt_req);
    interactive.observe_stdin_line(prompt_req);
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{"sessionId":"s-g","toolCall":{"toolCallId":"tc-1"}}}"#,
        false,
    );
    assert_eq!(interactive.pending_for_session("s-g").1.len(), 1);
    let (finished_sid, _) = turns
        .observe_stdout_line(r#"{"jsonrpc":"2.0","id":"p-1","result":{"stopReason":"cancelled"}}"#);
    assert!(finished_sid.is_none(), "guard should defer finished_sid");
    assert!(
        interactive.pending_for_session("s-g").1.is_empty(),
        "guarded prompt finish must clear pending permission"
    );

    // 2. Guard drop without stdout prompt reply (aborted steer / early bailout) must clear pending.
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{"sessionId":"s-g","message":"Stale"}}"#,
        false,
    );
    assert_eq!(interactive.pending_for_session("s-g").0.len(), 1);
    drop(guard);
    assert_eq!(interactive.pending_for_session("s-g").0.len(), 0);

    // 3. Prompt timeout via unregister_pending_prompt must clear pending.
    let p2 = r#"{"jsonrpc":"2.0","id":"p-2","method":"session/prompt","params":{"sessionId":"s-g","prompt":[]}}"#;
    turns.observe_stdin_line(p2);
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"elicitation/create","params":{"sessionId":"s-g","message":"Timeout"}}"#,
        false,
    );
    turns.unregister_pending_prompt("s-g", &Value::String("p-2".to_owned()));
    assert_eq!(interactive.pending_for_session("s-g").0.len(), 0);

    // 4. Inbound session/cancel clears pending interactive immediately.
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"elicitation/create","params":{"sessionId":"s-g","message":"Cancel me"}}"#,
        false,
    );
    interactive.observe_stdin_line(
        r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-g"}}"#,
    );
    assert_eq!(interactive.pending_for_session("s-g").0.len(), 0);

    // 5. Reused numeric/string request ID replaces the older entry instead of dropping the new one.
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{"sessionId":"s-g","message":"Old"}}"#,
        false,
    );
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{"sessionId":"s-g","message":"New"}}"#,
        false,
    );
    let (elicits, _) = interactive.pending_for_session("s-g");
    assert_eq!(elicits.len(), 1);
    assert_eq!(elicits[0]["params"]["message"], "New");
}

#[test]
fn interactive_tracker_distinguishes_native_new_and_bounds_bg_tools() {
    use std::time::Instant;

    use crate::agent_interactive::{AgentInteractiveTracker, BG_TOOL_TTL, MAX_BG_TOOL_SESSIONS};

    let tracker = AgentInteractiveTracker::default();
    // session/new => native + loaded; session/fork, session/load, session/prompt => loaded only.
    tracker.observe_stdin_line(r#"{"jsonrpc":"2.0","id":1,"method":"session/new","params":{}}"#);
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"sessionId":"s-native"}}"#,
        false,
    );
    tracker.observe_stdin_line(r#"{"jsonrpc":"2.0","id":2,"method":"session/fork","params":{}}"#);
    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-fork"}}"#,
        false,
    );
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"session/load","params":{"sessionId":"s-cli"}}"#,
    );
    tracker.observe_stdout_line(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#, false);
    assert!(tracker.is_native_session("s-native"));
    assert!(!tracker.is_native_session("s-fork"));
    assert!(!tracker.is_native_session("s-cli"));
    assert!(tracker.is_session_loaded("s-fork"));
    assert!(tracker.is_session_loaded("s-cli"));

    // Oversized toolCallId is rejected.
    let huge_id = "x".repeat(MAX_RPC_ID_BYTES + 1);
    let huge_frame = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-huge",
            "update": {"sessionUpdate": "tool_call", "toolCallId": huge_id, "name": "run_workflow", "status": "in_progress"}
        }
    })
    .to_string();
    let t0 = Instant::now();
    tracker.observe_stdout_line_at(&huge_frame, false, t0);
    assert!(!tracker.has_open_background_tool_at("s-huge", t0));

    // TTL expiration + progress refresh without name/title.
    let start_bg = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-ttl","update":{"sessionUpdate":"tool_call","toolCallId":"wf-ttl","name":"run_workflow","status":"in_progress"}}}"#;
    let progress_bg = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-ttl","update":{"sessionUpdate":"tool_call_update","toolCallId":"wf-ttl","status":"in_progress"}}}"#;
    tracker.observe_stdout_line_at(start_bg, false, t0);
    assert!(tracker.has_open_background_tool_at("s-ttl", t0));
    let half_ttl = t0 + BG_TOOL_TTL / 2;
    tracker.observe_stdout_line_at(progress_bg, false, half_ttl);
    assert!(tracker.has_open_background_tool_at("s-ttl", t0 + BG_TOOL_TTL));
    assert!(!tracker.has_open_background_tool_at("s-ttl", half_ttl + BG_TOOL_TTL));

    // session_not_found clears loaded_set, native_new_set, bg_tools, and pending_interactive.
    let bg_native = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-native","update":{"sessionUpdate":"tool_call","toolCallId":"wf-n","name":"run_workflow","status":"in_progress"}}}"#;
    tracker.observe_stdout_line_at(bg_native, false, t0);
    tracker.observe_stdout_line_at(
        r#"{"jsonrpc":"2.0","id":"el-n","method":"elicitation/create","params":{"sessionId":"s-native","message":"Hi"}}"#,
        false,
        t0,
    );
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-nf","method":"session/prompt","params":{"sessionId":"s-native","prompt":[]}}"#,
    );
    tracker.observe_stdout_line_at(
        r#"{"jsonrpc":"2.0","id":"p-nf","error":{"code":-32000,"message":"Session not found"}}"#,
        false,
        t0,
    );
    assert!(!tracker.is_session_loaded("s-native"));
    assert!(!tracker.is_native_session("s-native"));
    assert!(!tracker.has_open_background_tool_at("s-native", t0));
    assert_eq!(tracker.pending_for_session("s-native").0.len(), 0);

    // LRU eviction when exceeding MAX_BG_TOOL_SESSIONS evicts oldest and admits newest.
    for i in 0..=(MAX_BG_TOOL_SESSIONS + 3) {
        let ts = t0 + Duration::from_secs(i as u64);
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": format!("s-lru-{i}"),
                "update": {"sessionUpdate": "tool_call", "toolCallId": format!("wf-{i}"), "name": "run_workflow", "status": "in_progress"}
            }
        })
        .to_string();
        tracker.observe_stdout_line_at(&frame, false, ts);
    }
    let t_end = t0 + Duration::from_secs((MAX_BG_TOOL_SESSIONS + 3) as u64);
    assert!(!tracker.has_open_background_tool_at("s-lru-0", t_end));
    assert!(
        tracker.has_open_background_tool_at(&format!("s-lru-{}", MAX_BG_TOOL_SESSIONS + 3), t_end,)
    );
}

#[test]
fn open_background_turns_surfaces_workflow_label_and_tracks_pending_interactive() {
    use crate::agent_interactive::AgentInteractiveTracker;
    use std::time::Instant;

    let tracker = AgentInteractiveTracker::default();
    let t0 = Instant::now();
    tracker.observe_stdout_line_at(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-bg","update":{"sessionUpdate":"tool_call","toolCallId":"wf-1","name":"run_workflow","status":"in_progress"}}}"#,
        false,
        t0,
    );
    let turns = tracker.open_background_turns_at(t0);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].session_id, "s-bg");
    assert_eq!(turns[0].label, "Running workflow…");

    tracker.observe_stdout_line_at(
        r#"{"jsonrpc":"2.0","id":"el-1","method":"elicitation/create","params":{"sessionId":"s-bg","message":"Approve?"}}"#,
        false,
        t0,
    );
    assert!(tracker.has_pending_interactive("s-bg"));
    assert!(
        tracker
            .resolve_by_client_response(
                r#"{"jsonrpc":"2.0","id":"el-1","result":{"action":"accept"}}"#
            )
            .is_some()
    );
    assert!(!tracker.has_pending_interactive("s-bg"));

    tracker.observe_stdout_line_at(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-bg","update":{"sessionUpdate":"tool_call_update","toolCallId":"wf-1","status":"completed"}}}"#,
        false,
        t0,
    );
    assert_eq!(tracker.open_background_turns_at(t0).len(), 0);
}

#[tokio::test]
async fn active_turn_reset_emits_child_exited_for_detached_background_tools() {
    use crate::agent_interactive::AgentInteractiveTracker;
    use crate::agent_turn_coord::ActiveTurnTracker;
    use crate::indexer_queue::{IndexEvent, IndexerHandle};
    use std::sync::{Arc, Mutex};

    let interactive = AgentInteractiveTracker::default();
    let (tx, mut rx) = IndexerHandle::channel();
    let slot = Arc::new(Mutex::new(Some(tx)));
    let turns = ActiveTurnTracker::with_deps(slot, interactive.clone());

    // Foreground turn on s-fg, detached background tool on s-bg-only, and both on s-fg.
    turns.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"p-1","method":"session/prompt","params":{"sessionId":"s-fg","prompt":[]}}"#,
    );
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-bg-only","update":{"sessionUpdate":"tool_call","toolCallId":"wf-bg","name":"run_workflow","status":"in_progress"}}}"#,
        false,
    );
    interactive.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-fg","update":{"sessionUpdate":"tool_call","toolCallId":"wf-fg","name":"run_workflow","status":"in_progress"}}}"#,
        false,
    );

    turns.reset();
    let mut exited = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let IndexEvent::ChildExited(sids) = ev {
            exited = sids;
        }
    }
    exited.sort();
    assert_eq!(exited, vec!["s-bg-only".to_owned(), "s-fg".to_owned()]);
}
