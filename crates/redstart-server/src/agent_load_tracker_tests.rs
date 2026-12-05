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
}

#[test]
fn clear_stale_session_preserves_actively_streaming_load_and_clears_hung_load() {
    let tracker = SessionLoadTracker::default();
    tracker.record_load("s-hung", Value::String("rs-open-load-1".to_owned()));
    assert!(tracker.has_active_load("s-hung", STALE_LOAD_IDLE_THRESHOLD));
    // Never emitted a replay frame: clear_stale_session clears it immediately.
    tracker.clear_stale_session("s-hung", STALE_LOAD_IDLE_THRESHOLD);
    assert!(!tracker.is_loading("s-hung"));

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
    let (_preempt_tx, mut preempt_rx) = tokio::sync::watch::channel(0u64);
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
}
