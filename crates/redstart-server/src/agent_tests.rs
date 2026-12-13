use super::*;
use crate::agent_canonical::{CanonicalStdoutAction, RetryStdinRequest};
use crate::agent_turn_coord::ActiveTurnTracker;
use serde_json::json;

#[test]
fn caches_initialize_result_and_rewrites_request_id() {
    let cache = InitCache::default();

    // First initialize is forwarded (returns None) and tracked as pending.
    let req1 = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;
    assert!(cache.try_handle_initialize(req1).is_none());

    // Agent responds with result for id 1.
    let resp1 = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"strict-agent","version":"0.1.0"}}}"#;
    cache.observe_stdout_line(resp1);

    // Second initialize with a different id (including string id) is answered from cache.
    let req2 = r#"{"jsonrpc":"2.0","id":"reconnect-42","method":"initialize","params":{"protocolVersion":1}}"#;
    let cached = cache
        .try_handle_initialize(req2)
        .expect("second initialize should be served from cache");
    let parsed: Value = serde_json::from_str(&cached).expect("valid json");
    assert_eq!(parsed["id"], "reconnect-42");
    assert_eq!(parsed["result"]["agentInfo"]["name"], "strict-agent");

    // Non-initialize requests are never intercepted.
    let prompt = r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{}}"#;
    assert!(cache.try_handle_initialize(prompt).is_none());

    // Reset clears the cache (e.g. on child process restart).
    cache.reset();
    assert!(cache.try_handle_initialize(req2).is_none());
}

#[test]
fn active_turn_tracker_tracks_prompt_updates_and_completion() {
    let tracker = ActiveTurnTracker::default();
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":42,"method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );
    let snap = tracker.snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].session_id, "s-1");
    assert_eq!(snap[0].label, "Thinking…");

    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"tool_call","title":"cargo test","status":"in_progress"}}}"#,
    );
    assert_eq!(tracker.snapshot()[0].label, "Running cargo test…");

    tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi"}}}}"#,
    );
    assert_eq!(tracker.snapshot()[0].label, "Responding…");

    tracker.observe_stdout_line(r#"{"jsonrpc":"2.0","id":42,"result":{"stopReason":"end_turn"}}"#);
    assert_eq!(tracker.snapshot().len(), 0);
}

#[test]
fn short_circuits_session_load_while_turn_is_active_and_allows_after_completion() {
    let tracker = ActiveTurnTracker::default();
    let check = |req| {
        crate::agent_load_tracker::try_short_circuit_active_session_load(req, |sid| {
            tracker.has_active_turn(sid)
        })
    };
    let load_req =
        r#"{"jsonrpc":"2.0","id":7,"method":"session/load","params":{"sessionId":"s-active"}}"#;
    // Idle session: should forward normally.
    assert!(check(load_req).is_none());

    // Start a prompt on s-active: session/load MUST be short-circuited.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":10,"method":"session/prompt","params":{"sessionId":"s-active","prompt":[]}}"#,
    );
    let resp = check(load_req).expect("active session/load should short-circuit");
    let parsed: Value = serde_json::from_str(&resp).expect("valid JSON");
    assert_eq!(parsed["id"], 7);
    assert_eq!(parsed["result"]["_redstartActiveTurn"], true);

    // Other idle sessions still forward normally.
    let other_load =
        r#"{"jsonrpc":"2.0","id":8,"method":"session/load","params":{"sessionId":"s-other"}}"#;
    assert!(check(other_load).is_none());

    // Once the prompt finishes, session/load forwards normally again.
    tracker.observe_stdout_line(r#"{"jsonrpc":"2.0","id":10,"result":{"stopReason":"end_turn"}}"#);
    assert!(check(load_req).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn initial_spawn_preserves_immediate_stdin_line() {
    let handle = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let mut rx = handle.subscribe();
    let line = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    handle.send_line(line.to_owned()).await.expect("send_line");
    let frame = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("initial line must not be drained on first spawn")
        .expect("broadcast frame");
    assert_eq!(frame.line, line);
    handle.shutdown();
}

#[test]
fn guard_defers_turn_finished_across_retries_and_aborted_steers_and_ignores_stale_reset() {
    let (tx, mut rx) = crate::indexer::IndexerHandle::test_channel();
    let tracker =
        ActiveTurnTracker::with_deps(Arc::new(Mutex::new(Some(tx))), AgentSessionActor::default());
    let guard = tracker.begin_transition("s-1", false);
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"rs-prompt-1-0","method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );
    let (fin, _) = tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"rs-prompt-1-0","result":{"stopReason":"cancelled"}}"#,
    );
    assert!(
        fin.is_none() && tracker.has_active_turn("s-1") && !tracker.has_in_flight_prompts("s-1")
    );
    assert!(rx.try_recv().is_err());

    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"rs-prompt-1-1","method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );
    let (fin, _) = tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"rs-prompt-1-1","result":{"stopReason":"end_turn"}}"#,
    );
    assert!(fin.is_none());
    drop(guard);
    assert!(!tracker.has_active_turn("s-1"));
    assert!(matches!(
        rx.try_recv().expect("deferred TurnFinished"),
        crate::indexer::IndexEvent::TurnFinished {
            session_id,
            stop_reason,
            is_error: false,
            suppress_push: false,
        } if session_id == "s-1" && stop_reason == "end_turn"
    ));

    // Aborted steer emits suppressed Turn 1 finish; stale reset guard is ignored.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","method":"session/prompt","params":{"sessionId":"s-2","prompt":[]}}"#,
    );
    let steer_guard = tracker.begin_transition("s-2", true);
    let (fin, _) = tracker.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","result":{"stopReason":"cancelled"}}"#,
    );
    assert!(fin.is_none());
    drop(steer_guard);
    assert!(!tracker.has_active_turn("s-2"));
    assert!(matches!(
        rx.try_recv().expect("aborted steer finish"),
        crate::indexer::IndexEvent::TurnFinished { session_id, stop_reason, .. }
            if session_id == "s-2" && stop_reason == "cancelled"
    ));

    let stale = tracker.begin_transition("s-3", true);
    tracker.reset();
    let fresh = tracker.begin_transition("s-3", true);
    drop(stale);
    assert!(tracker.has_active_turn("s-3"));
    drop(fresh);
    assert!(!tracker.has_active_turn("s-3"));
}

fn make_test_supervisor_state() -> (
    SupervisorState,
    mpsc::Receiver<String>,
    broadcast::Receiver<OutboundFrame>,
) {
    let (stdin_tx, stdin_rx) = mpsc::channel::<String>(16);
    let (stdout_tx, stdout_rx) = broadcast::channel::<OutboundFrame>(32);
    let indexer_tx: IndexerSlot = Arc::new(Mutex::new(None));
    let sessions = AgentSessionActor::with_indexer(Arc::clone(&indexer_tx));
    sessions.set_running(true);
    let state = SupervisorState {
        agent_id: Some("omp".to_owned()),
        auto_auth_done_gen: Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
        stdin_tx,
        stdout_tx,
        sessions,
        init_cache: InitCache::default(),
        canonical: CanonicalSessionTracker::new("omp", None),
        replay_ring: EventRingBuffer::default(),
        pending_rpcs: PendingRpcMap::default(),
        preempt: SessionPreemptTracker::default(),
        indexer_tx,
    };
    (state, stdin_rx, stdout_rx)
}

fn expect_in_flight_steer(tracker: &ActiveTurnTracker, sid: &str) -> SteerTransitionGuard {
    match tracker.try_begin_active_steer(sid) {
        ActiveSteerAttempt::InFlight(g) => g,
        ActiveSteerAttempt::Transitioning => panic!("expected InFlight, got Transitioning"),
        ActiveSteerAttempt::Idle => panic!("expected InFlight, got Idle"),
    }
}

#[test]
fn live_empty_session_cache_updates_config_and_evicts_on_prompt() {
    let sessions = AgentSessionActor::default();
    sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":10,"method":"session/new","params":{"cwd":"/tmp"}}"#,
    );
    let _ = sessions.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":10,"result":{"sessionId":"qwen-1","configOptions":[{"id":"mode","name":"Mode","currentValue":"auto","options":[{"value":"auto","name":"Auto"}]}]}}"#,
        false,
    );
    sessions.update_live_empty_config_options(
        "qwen-1",
        &json!([{"id":"fast_model","name":"Fast Model","currentValue":"llama-fast","options":[]}]),
    );
    let load = sessions
        .try_handle_live_empty_load(
            r#"{"jsonrpc":"2.0","id":11,"method":"session/load","params":{"sessionId":"qwen-1","cwd":"/tmp"}}"#,
        )
        .expect("cached");
    let parsed: Value = serde_json::from_str(&load).expect("json");
    assert_eq!(
        parsed["result"]["configOptions"][0]["currentValue"],
        "llama-fast"
    );
    sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":12,"method":"session/prompt","params":{"sessionId":"qwen-1","prompt":[]}}"#,
    );
    assert!(
        sessions
            .try_handle_live_empty_load(
                r#"{"jsonrpc":"2.0","id":13,"method":"session/load","params":{"sessionId":"qwen-1","cwd":"/tmp"}}"#,
            )
            .is_none()
    );
}

#[test]
fn try_begin_active_steer_rejects_reservation_only_turns() {
    let tracker = ActiveTurnTracker::default();
    assert!(matches!(
        tracker.try_begin_active_steer("s-1"),
        ActiveSteerAttempt::Idle
    ));
    let reservation = tracker.begin_transition("s-1", false);
    assert!(tracker.has_active_turn("s-1"));
    assert!(matches!(
        tracker.try_begin_active_steer("s-1"),
        ActiveSteerAttempt::Transitioning
    ));
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":"rs-prompt-1-0","method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );
    let steer_guard = expect_in_flight_steer(&tracker, "s-1");
    drop(steer_guard);
    drop(reservation);
}

#[tokio::test]
async fn native_steer_prompt_required_respects_preempt_and_keeps_turn_guarded() {
    let (st, mut stdin_rx, mut stdout_rx) = make_test_supervisor_state();

    // Case 1: Preempted by session/cancel -> no fallback prompt sent, synthetic cancelled reply.
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );
    let guard1 = expect_in_flight_steer(&st.sessions.turns(), "s-1");
    let gen1 = st.preempt.current_gen("s-1");
    let steer1 = r#"{"jsonrpc":"2.0","id":42,"method":"_session/steering","params":{"sessionId":"s-1","prompt":[{"type":"text","text":"pivot"}]}}"#;
    assert!(
        st.canonical
            .observe_stdin_line_with_steer(steer1, Some((gen1, guard1)))
            .is_none()
    );

    // Turn 1 finishes while steer is in flight -> active_turns stays live (no idle gap).
    let (fin, _) = st
        .sessions
        .turns()
        .observe_stdout_line(r#"{"jsonrpc":"2.0","id":1,"result":{"stopReason":"cancelled"}}"#);
    assert!(fin.is_none());
    assert!(st.sessions.turns().has_active_turn("s-1"));
    assert!(
        st.sessions
            .turns()
            .try_begin_dispatch_reservation("s-1")
            .is_none()
    );

    // User pressed Stop (`session/cancel`), bumping preemption generation.
    let _ = st.preempt.preempt("s-1");

    let CanonicalStdoutAction::RetryStdin(retry1) = st.canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":42,"result":{"outcome":"promptRequired"}}"#.to_owned(),
        false,
    ) else {
        panic!("expected RetryStdin on promptRequired");
    };
    // Still guarded while RetryStdin is queued for commit_retry_stdin.
    assert!(st.sessions.turns().has_active_turn("s-1"));
    st.commit_retry_stdin(0, retry1).await;

    assert!(
        stdin_rx.try_recv().is_err(),
        "preempted promptRequired retry must NOT write session/prompt to stdin"
    );
    let frame = stdout_rx
        .try_recv()
        .expect("synthetic cancelled reply must be broadcast");
    let v: Value = serde_json::from_str(&frame.line).expect("json");
    assert_eq!(v["id"], 42);
    assert_eq!(v["result"]["stopReason"], "cancelled");
    assert!(
        !st.sessions.turns().has_active_turn("s-1"),
        "guard must release cleanly after preempted retry"
    );

    // Case 2: Healthy promptRequired -> zero idle gap across handoff to fallback session/prompt.
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{"sessionId":"s-2","prompt":[]}}"#,
    );
    let guard2 = expect_in_flight_steer(&st.sessions.turns(), "s-2");
    let gen2 = st.preempt.current_gen("s-2");
    let steer2 = r#"{"jsonrpc":"2.0","id":43,"method":"_session/steering","params":{"sessionId":"s-2","prompt":[{"type":"text","text":"follow-up"}]}}"#;
    assert!(
        st.canonical
            .observe_stdin_line_with_steer(steer2, Some((gen2, guard2)))
            .is_none()
    );
    st.sessions
        .turns()
        .observe_stdout_line(r#"{"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}}"#);
    assert!(st.sessions.turns().has_active_turn("s-2"));
    assert!(
        st.sessions
            .try_record_load_if_idle(
                "s-2",
                json!("load-1"),
                r#"{"jsonrpc":"2.0","id":"load-1","method":"session/load","params":{"sessionId":"s-2"}}"#
                    .to_owned(),
                |_| panic!("rejected session/load must not invoke commit"),
            )
            .is_none(),
        "session/load must be blocked across native steer promptRequired window"
    );
    let CanonicalStdoutAction::RetryStdin(retry2) = st.canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":43,"result":{"outcome":"promptRequired"}}"#.to_owned(),
        false,
    ) else {
        panic!("expected RetryStdin");
    };
    st.commit_retry_stdin(0, retry2).await;
    let written = stdin_rx
        .try_recv()
        .expect("fallback session/prompt written");
    let written_v: Value = serde_json::from_str(&written).expect("json");
    assert_eq!(written_v["method"], "session/prompt");
    assert_eq!(written_v["id"], 43);
    assert!(
        st.sessions.turns().has_active_turn("s-2"),
        "session must stay continuously active after fallback prompt commit"
    );
    st.sessions
        .turns()
        .observe_stdout_line(r#"{"jsonrpc":"2.0","id":43,"result":{"stopReason":"end_turn"}}"#);
    assert!(!st.sessions.turns().has_active_turn("s-2"));
}

#[tokio::test]
async fn native_steer_retry_notifies_client_on_child_restart_or_closed_stdin() {
    let (st, stdin_rx, mut stdout_rx) = make_test_supervisor_state();

    // Case 1: Child generation changed before commit_retry_stdin -> broadcasts -32000 error.
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s-r","prompt":[]}}"#,
    );
    let guard = expect_in_flight_steer(&st.sessions.turns(), "s-r");
    let preempt_gen = st.preempt.current_gen("s-r");
    let steer = r#"{"jsonrpc":"2.0","id":50,"method":"_session/steering","params":{"sessionId":"s-r","prompt":[{"type":"text","text":"hi"}]}}"#;
    let _ = st
        .canonical
        .observe_stdin_line_with_steer(steer, Some((preempt_gen, guard)));
    let CanonicalStdoutAction::RetryStdin(retry) = st.canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":50,"result":{"outcome":"promptRequired"}}"#.to_owned(),
        false,
    ) else {
        panic!("expected RetryStdin");
    };
    st.reset_child_state();
    st.commit_retry_stdin(0, retry).await;

    let frame = stdout_rx
        .try_recv()
        .expect("interrupted error must be broadcast");
    let v: Value = serde_json::from_str(&frame.line).expect("json");
    assert_eq!(v["id"], 50);
    assert_eq!(v["error"]["code"], -32000);
    assert!(
        v["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("interrupted"))
    );

    // Case 2: Pending native steer dropped during child reset also broadcasts -32000 error.
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{"sessionId":"s-r2","prompt":[]}}"#,
    );
    let guard2 = expect_in_flight_steer(&st.sessions.turns(), "s-r2");
    let steer2 = r#"{"jsonrpc":"2.0","id":51,"method":"_session/steering","params":{"sessionId":"s-r2","prompt":[{"type":"text","text":"hi2"}]}}"#;
    let _ = st
        .canonical
        .observe_stdin_line_with_steer(steer2, Some((0, guard2)));
    st.reset_child_state();
    let frame2 = stdout_rx
        .try_recv()
        .expect("reset_child_state must notify pending native steer");
    let v2: Value = serde_json::from_str(&frame2.line).expect("json");
    assert_eq!(v2["id"], 51);
    assert_eq!(v2["error"]["code"], -32000);

    // Case 3: Closed stdin channel -> broadcasts -32000 error.
    let current_gen = st.sessions.current_child_gen();
    drop(stdin_rx);
    let retry_closed = RetryStdinRequest {
        req_id: json!(52),
        line: r#"{"jsonrpc":"2.0","id":52,"method":"session/prompt","params":{"sessionId":"s-r3","prompt":[]}}"#.to_owned(),
        native_steer: None,
    };
    st.commit_retry_stdin(current_gen, retry_closed).await;
    let frame3 = stdout_rx
        .try_recv()
        .expect("closed stdin must broadcast -32000");
    let v3: Value = serde_json::from_str(&frame3.line).expect("json");
    assert_eq!(v3["id"], 52);
    assert_eq!(v3["error"]["code"], -32000);
}

#[tokio::test]
async fn reset_after_committed_prompt_required_fallback_notifies_client_once() {
    let (st, mut stdin_rx, mut stdout_rx) = make_test_supervisor_state();

    // Case 1: Fallback prompt committed, then child restarts mid-turn -> broadcasts -32000.
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s-f1","prompt":[]}}"#,
    );
    let g1 = expect_in_flight_steer(&st.sessions.turns(), "s-f1");
    let steer1 = r#"{"jsonrpc":"2.0","id":53,"method":"_session/steering","params":{"sessionId":"s-f1","prompt":[{"type":"text","text":"fallback"}]}}"#;
    let _ = st
        .canonical
        .observe_stdin_line_with_steer(steer1, Some((0, g1)));
    let CanonicalStdoutAction::RetryStdin(retry1) = st.canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":53,"result":{"outcome":"promptRequired"}}"#.to_owned(),
        false,
    ) else {
        panic!("expected RetryStdin");
    };
    st.commit_retry_stdin(0, retry1).await;
    assert!(stdin_rx.try_recv().is_ok(), "fallback prompt written");

    st.reset_child_state();
    let frame = stdout_rx
        .try_recv()
        .expect("reset after committed fallback prompt must broadcast -32000");
    let v: Value = serde_json::from_str(&frame.line).expect("json");
    assert_eq!(v["id"], 53);
    assert_eq!(v["error"]["code"], -32000);
    assert!(stdout_rx.try_recv().is_err(), "no duplicate error");

    // Case 2: Fallback prompt completes normally -> later child reset emits NO error for it.
    let gen2 = st.sessions.current_child_gen();
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{"sessionId":"s-f2","prompt":[]}}"#,
    );
    let g2 = expect_in_flight_steer(&st.sessions.turns(), "s-f2");
    let steer2 = r#"{"jsonrpc":"2.0","id":54,"method":"_session/steering","params":{"sessionId":"s-f2","prompt":[{"type":"text","text":"done"}]}}"#;
    let _ = st
        .canonical
        .observe_stdin_line_with_steer(steer2, Some((0, g2)));
    let CanonicalStdoutAction::RetryStdin(retry2) = st.canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":54,"result":{"outcome":"promptRequired"}}"#.to_owned(),
        false,
    ) else {
        panic!("expected RetryStdin");
    };
    st.commit_retry_stdin(gen2, retry2).await;
    assert!(stdin_rx.try_recv().is_ok());
    let _ = st.canonical.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":54,"result":{"stopReason":"end_turn"}}"#.to_owned(),
        false,
    );
    st.reset_child_state();
    assert!(
        stdout_rx.try_recv().is_err(),
        "settled fallback prompt must not be notified on later reset"
    );
}
