//! Adversarial-audit regression tests for [`ClientCoreActor`] and its domain sub-actors.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use super::*;
use crate::api::CoreTurnTelemetry;

fn make_telemetry(id: i64, turn_index: i32) -> CoreTurnTelemetry {
    CoreTurnTelemetry {
        id,
        session_id: "s-1".into(),
        turn_index,
        agent_id: None,
        model_id: None,
        stop_reason: None,
        started_at_ms: 0,
        completed_at_ms: 100,
        ttft_ms: None,
        duration_ms: 100,
        thinking_ms: 0,
        streaming_ms: 100,
        tool_ms: 0,
        tool_count: 0,
        input_tokens: None,
        output_tokens: 10,
        thought_tokens: 0,
        cached_read_tokens: None,
        cached_write_tokens: None,
        cost_amount: None,
        cost_currency: None,
        is_estimated: false,
        active_tps_x10: None,
        e2e_tps_x10: None,
        sparkline_tps_x10: vec![],
    }
}

#[test]
fn audit_regression_reentrant_panicking_listener_and_shutdown() {
    // Panicking and re-entrant listener calling set_listener/shutdown must NOT deadlock or poison.
    struct ReentrantPanickingListener {
        actor: Arc<ClientCoreActor>,
        hits: Arc<StdMutex<usize>>,
    }
    impl CoreActorListener for ReentrantPanickingListener {
        fn on_actor_event(&self, _event: CoreActorEvent) {
            let count = {
                let mut g = self.hits.lock().expect("hits");
                *g += 1;
                *g
            };
            assert!(count != 1, "simulated listener panic");
            self.actor.shutdown();
        }
    }

    let actor = ClientCoreActor::new();
    let hits = Arc::new(StdMutex::new(0usize));
    actor.set_listener(Some(Box::new(ReentrantPanickingListener {
        actor: Arc::clone(&actor),
        hits: Arc::clone(&hits),
    })));
    let rm = actor.remote_meta();
    let _ = rm.dispatch(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-1".into(),
        session_id: "s-reentrant".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while *hits.lock().expect("hits") < 2 {
        assert!(Instant::now() < deadline, "reentrant listener deadlocked");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Post-shutdown dispatch must be rejected without sticking in_flight.
    let rejected = rm.dispatch(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-1".into(),
        session_id: "s-after-shutdown".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    assert!(!rejected.accepted);
}

#[test]
fn audit_regression_remote_meta_telemetry_and_gate_guards() {
    // RemoteMeta in_flight_seq guard, monotonic seq across key removal, and cancel_key cleanup.
    let actor2 = ClientCoreActor::new();
    let rm2 = actor2.remote_meta();
    let a = rm2.enqueue_manual(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: " peer-x ".into(),
        session_id: " s-1 ".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    let b = rm2.enqueue_manual(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-x".into(),
        session_id: "s-1".into(),
        pinned: Some(false),
        archived: None,
        current_pinned: Some(true),
        current_archived: Some(false),
    });
    let bad = rm2.complete_success(
        a.epoch,
        "peer-x",
        "s-1",
        b.seq,
        Some(false),
        None,
        Some(false),
        None,
    );
    assert!(!bad.active);
    let cancelled = rm2.cancel_key(a.epoch, "peer-x", "s-1");
    assert_eq!(cancelled, vec![a.seq, b.seq]);
    assert_eq!(rm2.pending_overrides().len(), 0);
    let c = rm2.enqueue_manual(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-x".into(),
        session_id: "s-1".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    assert!(c.should_start_now && c.seq > b.seq);

    // 3. Telemetry clear keeps next_fetch_seq monotonic; pending_catch_up evicts oldest only.
    let telem = actor2.telemetry();
    let pre_clear_seq = telem.begin_fetch("h1", "s1");
    telem.clear();
    let post_clear_seq = telem.begin_fetch("h1", "s1");
    assert!(post_clear_seq > pre_clear_seq);
    assert!(
        telem
            .merge_fetched("h1", "s1", pre_clear_seq, vec![make_telemetry(1, 1)])
            .is_none()
    );
    for i in 0..33 {
        telem.mark_pending_catch_up("h1", &format!("p-{i}"));
    }
    telem.mark_pending_catch_up("h1", "p-32");
    assert!(!telem.take_pending_catch_up("h1", "p-0"));
    assert!(telem.take_pending_catch_up("h1", "p-1"));
    assert!(telem.take_pending_catch_up("h1", "p-32"));

    // 4. Negative catalog_rev rejected; SilentSnapshotGate bumps gen per run; connect gate guards in_flight.
    assert!(!actor2.catalog_accept_rev(-1, None, None));
    assert!(
        actor2
            .catalog_evaluate_push(-1, "turn_finished", None, None)
            .stale
    );
    let g1 = actor2.silent_snapshot_try_begin();
    assert!(!actor2.silent_snapshot_complete(g1.generation));
    let g2 = actor2.silent_snapshot_try_begin();
    assert_ne!(g1.generation, g2.generation);
    actor2.connect_gate_mark_started(5, false);
    assert!(actor2.connect_gate_finish_and_drain(5).is_none());
    let _ = actor2.connect_gate_defer_or_run(
        false,
        CorePendingPostConnectAction::SelectSession {
            session_id: "s-new".into(),
        },
    );
    assert!(actor2.connect_gate_take_pending_before_open(5).is_none());
    assert!(actor2.connect_gate_finish_and_drain(5).is_none());
}
