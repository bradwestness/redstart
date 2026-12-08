use super::*;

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
    assert_eq!(*hot_rx.borrow(), hot_gen);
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
    let map = PendingRpcMap::default();
    for i in 0..600 {
        let rx = map.register(&format!("closed-{i}"));
        drop(rx);
    }
    let mut live_rx = map.register("live-1");
    let len = map
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .len();
    assert!(len <= MAX_PENDING_RPCS);

    map.try_resolve(r#"{"jsonrpc":"2.0","id":"live-1","result":{"ok":true}}"#);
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
