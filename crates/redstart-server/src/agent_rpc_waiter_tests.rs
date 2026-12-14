use tokio::sync::oneshot;

use super::*;
use crate::agent_protocol_world::{MAX_PENDING_RPCS, PendingRpcWorldState};

#[test]
fn preempt_tracker_is_monotonic_across_pruning_and_pins_subscribers() {
    let tracker = SessionPreemptTracker::default();
    let (hot_gen, hot_rx) = tracker.preempt_and_subscribe("s-hot");
    assert!(hot_gen >= 1);

    // Exceed MAX_PREEMPT_ENTRIES with unsubscribed sessions to force pruning.
    for i in 0..300 {
        let _ = tracker.preempt(&format!("s-cold-{i}"));
    }
    // Active subscriber must NEVER be evicted, and its generation stays intact.
    assert_eq!(hot_rx.borrow().generation, hot_gen);
    assert_eq!(tracker.current_gen("s-hot"), hot_gen);

    // Even after a session is dropped and pruned, recreating it must NEVER reuse its old gen.
    drop(hot_rx);
    for i in 300..600 {
        let _ = tracker.preempt(&format!("s-cold-{i}"));
    }
    let next_gen = tracker.preempt("s-hot");
    assert!(next_gen > hot_gen);
    let mut ran = false;
    assert!(!tracker.run_if_gen("s-hot", hot_gen, || ran = true));
    assert!(!ran);
    assert!(tracker.run_if_gen("s-hot", next_gen, || ran = true));
    assert!(ran);
    let big_sid = "s".repeat(MAX_RPC_SESSION_ID_BYTES + 1);
    let cancel = json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":big_sid}})
        .to_string();
    assert!(extract_cancel_session_id(&cancel).is_none());
}

#[test]
fn pending_rpc_map_prunes_closed_waiters_and_enforces_bound() {
    let mut map = PendingRpcWorldState::default();
    let now = tokio::time::Instant::now();
    for i in 0..600 {
        let (rx, _evicted) = map.register(&format!("closed-{i}"), now);
        drop(rx);
    }
    let (mut live_rx, _evicted) = map.register("live-1", now);
    assert!(map.len() <= MAX_PENDING_RPCS);

    let (tx, val) = map
        .take_matching_line(r#"{"jsonrpc":"2.0","id":"live-1","result":{"ok":true}}"#)
        .expect("live waiter should match");
    let _ = tx.send(val);
    let resolved = live_rx.try_recv().expect("live waiter should resolve");
    assert_eq!(resolved["result"]["ok"], true);
}

#[test]
fn retryable_busy_classifier_respects_elapsed_window_and_omp_dialect() {
    assert!(is_retryable_busy_error(
        "Turn is being cancelled",
        Duration::from_millis(100)
    ));
    assert!(!is_retryable_busy_error(
        "Turn is being cancelled",
        Duration::from_secs(4)
    ));
    assert!(is_retryable_busy_error(
        "Session is busy",
        Duration::from_secs(1)
    ));
    assert!(!is_retryable_busy_error(
        "Session is busy",
        Duration::from_secs(10)
    ));

    // omp -32003 sessionBusy error with data.reason = "session_busy"
    let omp_busy = json!({
        "code": -32003,
        "message": "Agent is currently streaming",
        "data": { "reason": "session_busy", "hint": "steer|followUp|wait" }
    });
    let detail = extract_error_detail(&omp_busy);
    assert!(
        is_transient_busy_error(&detail),
        "expected omp sessionBusy detail to classify as busy: {detail}"
    );

    // omp -32003 without data.reason still classifies via code fallback
    let omp_busy_code_only = json!({
        "code": -32003,
        "message": "Already streaming"
    });
    assert!(is_transient_busy_error(&extract_error_detail(
        &omp_busy_code_only
    )));

    // -32003 with non-empty data.details (not matching busy phrases) still preserves session_busy
    let omp_busy_with_details = json!({
        "code": -32003,
        "message": "Agent is currently streaming",
        "data": { "details": "Retry after current turn finishes" }
    });
    let details_out = extract_error_detail(&omp_busy_with_details);
    assert!(
        is_transient_busy_error(&details_out) && details_out.contains("Retry after current turn"),
        "expected -32003 with data.details to classify as busy and keep details: {details_out}"
    );

    // -32003 with "Session busy" phrasing or "Busy" + data classifies as busy
    for err in [
        json!({ "code": -32003, "message": "Session busy" }),
        json!({ "code": -32003, "message": "Busy", "data": "turn 42" }),
        json!({ "code": -32003, "data": "turn 42" }),
        json!({ "code": -32003 }),
    ] {
        let out = extract_error_detail(&err);
        assert!(
            is_transient_busy_error(&out),
            "expected -32003 error {err} to classify as busy, got: {out}"
        );
    }
    assert!(is_transient_busy_error("Session busy"));

    // omp -32002 Resource not found classifies as session_not_found for reload-and-retry
    let omp_missing = json!({
        "code": -32002,
        "message": "Resource not found: 01a2519b-abc",
        "data": { "uri": "01a2519b-abc" }
    });
    assert!(is_session_not_found_error(&extract_error_detail(
        &omp_missing
    )));
}

#[tokio::test]
async fn evaluate_session_load_reply_rejects_errors_and_timeouts_but_allows_already_loaded() {
    use crate::agent_prompt_wait::evaluate_session_load_reply;

    let (tx_ok, rx_ok) = oneshot::channel();
    let _ = tx_ok.send(json!({"jsonrpc":"2.0","id":"l1","result":{}}));
    assert!(
        evaluate_session_load_reply(
            tokio::time::timeout(Duration::from_secs(1), rx_ok).await,
            "s-1",
            "l1"
        )
        .is_ok()
    );

    let (tx_al, rx_al) = oneshot::channel();
    let _ = tx_al.send(json!({"jsonrpc":"2.0","id":"l2","error":{"code":-32000,"message":"Session already loaded"}}));
    assert!(
        evaluate_session_load_reply(
            tokio::time::timeout(Duration::from_secs(1), rx_al).await,
            "s-1",
            "l2"
        )
        .is_ok()
    );

    let (tx_err, rx_err) = oneshot::channel();
    let _ = tx_err.send(json!({"jsonrpc":"2.0","id":"l3","error":{"code":-32000,"message":"Session permanently deleted"}}));
    let err = evaluate_session_load_reply(
        tokio::time::timeout(Duration::from_secs(1), rx_err).await,
        "s-1",
        "l3",
    )
    .expect_err("explicit RPC error must fail");
    assert!(err.contains("Session permanently deleted"));

    let (tx_drop, rx_drop) = oneshot::channel::<Value>();
    drop(tx_drop);
    assert!(
        evaluate_session_load_reply(
            tokio::time::timeout(Duration::from_secs(1), rx_drop).await,
            "s-1",
            "l4"
        )
        .is_err()
    );

    let (_tx_hang, rx_hang) = oneshot::channel::<Value>();
    assert!(
        evaluate_session_load_reply(
            tokio::time::timeout(Duration::from_millis(5), rx_hang).await,
            "s-1",
            "l5"
        )
        .is_err()
    );
}

#[test]
fn preempt_tracker_distinguishes_cancel_vs_steer_and_preserves_cancel_across_pipelined_steer() {
    let tracker = SessionPreemptTracker::default();
    let (g1, rx1) = tracker.preempt_and_subscribe_with_kind("s-k", PreemptKind::Steer);
    assert_eq!(
        *rx1.borrow(),
        PreemptState {
            generation: g1,
            last_cancel_gen: 0,
        }
    );
    let g2 = tracker.preempt("s-k");
    assert_eq!(
        *rx1.borrow(),
        PreemptState {
            generation: g2,
            last_cancel_gen: g2,
        }
    );
    assert_eq!(rx1.borrow().kind_since(g1), PreemptKind::Cancel);

    // A subsequent Steer must NOT erase the earlier Cancel for waiters from `g1`.
    let (g3, rx3) = tracker.preempt_and_subscribe_with_kind("s-k", PreemptKind::Steer);
    assert_eq!(
        *rx1.borrow(),
        PreemptState {
            generation: g3,
            last_cancel_gen: g2,
        }
    );
    assert_eq!(rx1.borrow().kind_since(g1), PreemptKind::Cancel);
    // Waiters created at `g2` only saw the later Steer (`g3`).
    assert_eq!(rx3.borrow().kind_since(g2), PreemptKind::Steer);
}
