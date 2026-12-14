//! Pure synchronous interleaving tests and async loopback FIFO/cancellation tests for
//! [`ClientCoreActor`].

use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::api::{CoreAttentionCounts, CoreAttentionInbox, CoreAttentionItem, CoreTurnTelemetry};
use crate::http_client::http_runtime_handle;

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

fn make_attention_item(id: &str, kind: &str, session_id: &str) -> CoreAttentionItem {
    CoreAttentionItem {
        id: id.into(),
        kind: kind.into(),
        priority: if kind == "permission" { 1 } else { 3 },
        agent_id: "claude".into(),
        agent_label: "Claude".into(),
        session_id: session_id.into(),
        session_title: "Test".into(),
        cwd: Some("/repo".into()),
        schedule_name: None,
        summary: "summary".into(),
        status: None,
        created_at_ms: 1_000,
        permission: None,
        elicitation: None,
        interrupted_run: None,
        parked_wait: None,
    }
}

#[test]
fn catalog_rev_watermarks_epoch_fencing_push_dedupe_and_delta_parse() {
    let actor = ClientCoreActor::new();
    assert!(actor.catalog_accept_rev(5, None, None));
    assert!(!actor.catalog_accept_rev(4, None, None));
    assert!(actor.catalog_accept_rev(5, None, None));
    assert!(actor.catalog_accept_rev(9, None, None));
    assert!(actor.catalog_accept_rev(0, None, None)); // legacy rev=0 accepted

    actor.catalog_begin_snapshot_session(Some("s1".into()), None, None);
    assert!(actor.catalog_accept_snapshot_rev("s1", 10, None, None));
    assert!(!actor.catalog_accept_snapshot_rev("s1", 9, None, None));
    actor.catalog_begin_snapshot_session(Some("s2".into()), None, None);
    assert!(actor.catalog_accept_snapshot_rev("s2", 2, None, None));

    let push1 = actor.catalog_evaluate_push(12, "session_created", None, None);
    assert!(!push1.stale);
    assert!(push1.should_refresh_catalog);
    assert!(push1.should_refresh_fleet);
    assert!(!push1.should_sync_active_turns);

    let push_stale = actor.catalog_evaluate_push(11, "session_created", None, None);
    assert!(push_stale.stale);

    let push_turn = actor.catalog_evaluate_push(13, "turn_finished", None, None);
    assert!(!push_turn.stale);
    assert!(push_turn.should_sync_active_turns);
    assert!(push_turn.should_refresh_attention);

    // Epoch bump resets watermarks and rejects stale epoch calls.
    actor.catalog_reset(2);
    assert!(!actor.catalog_accept_rev(1, Some(1), Some(2)));
    assert!(actor.catalog_accept_rev(1, Some(2), Some(2)));

    let delta = core_parse_catalog_session_delta(Some(
        r#"{"session_id":"s-fresh","title":null,"cwd":"/repo","updated_at":42,"pinned":true}"#
            .into(),
    ))
    .expect("delta");
    assert_eq!(delta.session_id, "s-fresh");
    assert!(delta.has_title);
    assert_eq!(delta.title, None);
    assert!(delta.has_cwd);
    assert_eq!(delta.cwd.as_deref(), Some("/repo"));
    assert_eq!(delta.updated_at, Some(42));
    assert_eq!(delta.pinned, Some(true));
    assert_eq!(delta.archived, None);
}

#[test]
fn silent_snapshot_gate_and_pending_connect_gate_transitions() {
    let actor = ClientCoreActor::new();
    let d1 = actor.silent_snapshot_try_begin();
    assert!(d1.should_run);
    // Second concurrent trigger coalesces as pending.
    let d2 = actor.silent_snapshot_try_begin();
    assert!(!d2.should_run);
    assert!(actor.silent_snapshot_complete(d1.generation));
    // Cancel bumps generation so stale completion never triggers rerun.
    let d3 = actor.silent_snapshot_try_begin();
    assert!(d3.should_run);
    let _ = actor.silent_snapshot_try_begin();
    let next_gen = actor.silent_snapshot_cancel_and_reset();
    assert_ne!(next_gen, d3.generation);
    assert!(!actor.silent_snapshot_complete(d3.generation));

    // Pending connect gate transitions.
    assert_eq!(
        actor.connect_gate_defer_or_run(
            false,
            CorePendingPostConnectAction::SelectSession {
                session_id: "s-1".into()
            }
        ),
        CorePendingConnectDispatch::StartConnect
    );
    actor.connect_gate_mark_started(1, false);
    assert!(actor.connect_gate_is_in_flight());
    assert_eq!(
        actor.connect_gate_take_pending_before_open(1),
        Some(CorePendingPostConnectAction::SelectSession {
            session_id: "s-1".into()
        })
    );
    assert_eq!(
        actor.connect_gate_defer_or_run(
            true,
            CorePendingPostConnectAction::StartNewSession {
                cwd: Some("/repo".into())
            }
        ),
        CorePendingConnectDispatch::DeferredToConnect
    );
    assert_eq!(
        actor.connect_gate_finish_and_drain(1),
        Some(CorePendingPostConnectAction::StartNewSession {
            cwd: Some("/repo".into())
        })
    );
    assert!(!actor.connect_gate_is_in_flight());
}

#[test]
fn remote_meta_fifo_preserves_newer_queued_field_on_prior_failure_and_resets_cleanly() {
    let actor = ClientCoreActor::new();
    let rm = actor.remote_meta();
    let r1 = rm.enqueue_manual(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-a".into(),
        session_id: "s-1".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    assert!(r1.accepted && r1.should_start_now);

    // Queue second toggle while first is in flight: should NOT start immediately.
    let r2 = rm.enqueue_manual(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-a".into(),
        session_id: "s-1".into(),
        pinned: Some(false),
        archived: None,
        current_pinned: Some(true),
        current_archived: Some(false),
    });
    assert!(r2.accepted && !r2.should_start_now);

    // First fails -> because pinned_seq == r2.seq, rollback must NOT clobber newer r2 pending value,
    // and next_request pops r2!
    let fail1 = rm.complete_failure(r1.epoch, "peer-a", "s-1", r1.seq, Some(true), None);
    assert!(fail1.active);
    assert!(!fail1.is_latest);
    assert!(!fail1.all_idle);
    assert_eq!(fail1.patch_pinned, None);
    assert_eq!(fail1.next_request.as_ref().map(|q| q.seq), Some(r2.seq));

    // Second succeeds -> all_idle becomes true and pending overrides drain.
    let ok2 = rm.complete_success(
        r2.epoch,
        "peer-a",
        "s-1",
        r2.seq,
        Some(false),
        None,
        Some(false),
        None,
    );
    assert!(ok2.active && ok2.is_latest && ok2.all_idle);
    assert_eq!(rm.pending_overrides().len(), 0);

    // Resetting epoch drops late completions deterministically.
    let r3 = rm.enqueue_manual(CoreRemoteMetaRequest {
        ws_url: "http://127.0.0.1:9".into(),
        token: None,
        host_id: "peer-a".into(),
        session_id: "s-2".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    rm.reset();
    let stale = rm.complete_success(
        r3.epoch,
        "peer-a",
        "s-2",
        r3.seq,
        Some(true),
        None,
        Some(true),
        None,
    );
    assert!(!stale.active);
}

#[test]
fn attention_pending_reads_and_telemetry_lru_eviction_are_single_writer() {
    let actor = ClientCoreActor::new();
    let att = actor.attention();
    let telem = actor.telemetry();
    let ticket = att.begin_refresh(None).expect("ticket");
    assert!(att.add_pending_reads(ticket.host_gen, vec!["s-read".into()]));
    // Adding pending reads invalidates any pre-markRead refresh_seq so stale snapshots cannot
    // overwrite optimistic dismissal; a fresh refresh_seq filters the pending session cleanly.
    let stale_before_mark = att.accept_refresh(
        ticket.host_gen,
        ticket.refresh_seq,
        CoreAttentionInbox {
            counts: CoreAttentionCounts::default(),
            items: vec![],
        },
    );
    assert!(!stale_before_mark.accepted);
    let ticket2 = att.begin_refresh(Some(ticket.host_gen)).expect("ticket2");
    let inbox = CoreAttentionInbox {
        counts: CoreAttentionCounts {
            total: 2,
            permissions: 1,
            unread_turns: 1,
            ..CoreAttentionCounts::default()
        },
        items: vec![
            make_attention_item("perm:1", "permission", "s-read"),
            make_attention_item("unread:s-read", "unread_turn", "s-read"),
        ],
    };
    let filtered = att.accept_refresh(ticket2.host_gen, ticket2.refresh_seq, inbox);
    assert!(filtered.accepted);
    let kept = filtered.inbox.expect("inbox");
    assert_eq!(kept.items.len(), 1);
    assert_eq!(kept.items[0].id, "perm:1");
    assert_eq!(kept.counts.unread_turns, 0);
    assert_eq!(kept.counts.permissions, 1);

    // Clear bumps host_gen so stale refresh is dropped and stale expected_host_gen is rejected.
    let old_gen = ticket2.host_gen;
    let new_gen = att.clear();
    assert_ne!(old_gen, new_gen);
    assert!(att.begin_refresh(Some(old_gen)).is_none());
    let dropped = att.accept_refresh(
        old_gen,
        ticket2.refresh_seq,
        CoreAttentionInbox {
            counts: CoreAttentionCounts::default(),
            items: vec![],
        },
    );
    assert!(!dropped.accepted);

    // Telemetry LRU caps at 32 sessions and fences fetch sequences.
    for i in 0..35 {
        let sid = format!("s-{i}");
        let seq = telem.begin_fetch("h1", &sid);
        let merged = telem.merge_fetched("h1", &sid, seq, vec![make_telemetry(i, 1)]);
        assert!(merged.is_some());
    }
    assert_eq!(telem.get_cached("h1", "s-0").len(), 0);
    assert_eq!(telem.get_cached("h1", "s-34").len(), 1);

    let seq1 = telem.begin_fetch("h1", "s-34");
    let seq2 = telem.begin_fetch("h1", "s-34");
    assert!(
        telem
            .merge_fetched("h1", "s-34", seq1, vec![make_telemetry(99, 2)])
            .is_none()
    );
    assert!(
        telem
            .merge_fetched("h1", "s-34", seq2, vec![make_telemetry(99, 2)])
            .is_some()
    );
}

#[test]
fn async_remote_meta_dispatch_executes_fifo_over_http_and_notifies_listener() {
    struct Collector {
        events: Arc<StdMutex<Vec<CoreActorEvent>>>,
    }
    impl CoreActorListener for Collector {
        fn on_actor_event(&self, event: CoreActorEvent) {
            self.events.lock().expect("lock").push(event);
        }
    }

    let seen_bodies: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let seen_for_srv = Arc::clone(&seen_bodies);

    let addr = http_runtime_handle().block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = req_text
                    .split_once("\r\n\r\n")
                    .map_or_else(String::new, |(_, b)| b.to_owned());
                seen_for_srv.lock().expect("seen").push(body.clone());
                let pinned_val = body.contains("\"pinned\":true");
                let resp_body = format!(r#"{{"ok":true,"pinned":{pinned_val}}}"#);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        addr
    });

    let actor = ClientCoreActor::new();
    let events = Arc::new(StdMutex::new(Vec::new()));
    actor.set_listener(Some(Box::new(Collector {
        events: Arc::clone(&events),
    })));
    let ws_url = format!("ws://{addr}/acp");

    let rm = actor.remote_meta();
    let r1 = rm.dispatch(CoreRemoteMetaRequest {
        ws_url: ws_url.clone(),
        token: None,
        host_id: "peer-1".into(),
        session_id: "s-fifo".into(),
        pinned: Some(true),
        archived: None,
        current_pinned: Some(false),
        current_archived: Some(false),
    });
    let r2 = rm.dispatch(CoreRemoteMetaRequest {
        ws_url,
        token: None,
        host_id: "peer-1".into(),
        session_id: "s-fifo".into(),
        pinned: Some(false),
        archived: None,
        current_pinned: Some(true),
        current_archived: Some(false),
    });
    assert!(r1.accepted && r1.should_start_now);
    assert!(r2.accepted && !r2.should_start_now);

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = events
            .lock()
            .expect("events")
            .iter()
            .any(|e| matches!(e, CoreActorEvent::RemoteMetaRefreshRequested));
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for FIFO refresh event"
        );
        std::thread::sleep(Duration::from_millis(15));
    }

    let bodies = seen_bodies.lock().expect("seen").clone();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].contains("\"pinned\":true"));
    assert!(bodies[1].contains("\"pinned\":false"));
    assert_eq!(rm.pending_overrides().len(), 0);
    actor.shutdown();
}
