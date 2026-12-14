use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast, mpsc, oneshot};

use super::*;
use crate::agent::OutboundFrame;
use crate::agent_canonical::CanonicalSessionTracker;
use crate::agent_rpc_waiter::{SessionPreemptTracker, extract_cancel_session_id};
use crate::agent_session_actor::AgentSessionActor;
use crate::agent_supervisor_state::SupervisorState;
use crate::agent_turn_coord::ActiveSteerAttempt;
use crate::db::ServerDb;
use crate::indexer::{IndexEvent, IndexerHandle, spawn_indexer};
use crate::indexer_queue::IndexerSlot;
use crate::terminal::TerminalManager;
use crate::turn_telemetry_store::list_session_turn_telemetry;

#[test]
fn does_not_cache_initialize_error_and_dedups_integral_float_ids() {
    let mut cache = InitWorldState::default();
    let req1 = r#"{"jsonrpc":"2.0","id":42,"method":"initialize","params":{}}"#;
    let req1_flt = r#"{"jsonrpc":"2.0","id":42.0,"method":"initialize","params":{}}"#;
    assert!(cache.try_handle_initialize(req1).is_none());
    // Timed-out fallback with equivalent float ID 42.0 must not duplicate pending_ids.
    assert!(matches!(
        cache.step_coalesced_initialize(req1_flt, true),
        InitAttempt::SendToAgent
    ));
    let err_resp = r#"{"jsonrpc":"2.0","id":42,"error":{"code":-32602,"message":"bad params"}}"#;
    assert!(
        cache.observe_stdout_line(err_resp),
        "single deduplicated ID cleared must settle init"
    );
    assert!(cache.is_settled());
    let req2 = r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":1}}"#;
    assert!(cache.try_handle_initialize(req2).is_none());
}

#[test]
fn ring_buffer_records_session_updates_skips_auth_required_and_preserves_seq_on_clear() {
    let mut ring = ReplayRingWorldState::default();
    assert_eq!(
        ring.record_if_session_update_line(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#),
        None
    );
    let auth_req = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_auth_required"}}}"#;
    assert_eq!(ring.record_if_session_update_line(auth_req), None);
    assert_eq!(ring.latest_seq(), 0);

    let u1 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":1}}"#;
    let u2 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":2}}"#;
    assert_eq!(ring.record_if_session_update_line(u1), Some(1));
    assert_eq!(ring.record_if_session_update_line(u2), Some(2));
    assert_eq!(ring.replay_since(1), vec![(2, u2.to_owned())]);

    ring.clear_events_preserve_seq();
    assert_eq!(ring.replay_since(0), Vec::<(u64, String)>::new());
    assert_eq!(ring.latest_seq(), 2);
    let u3 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"n":3}}"#;
    assert_eq!(ring.record_if_session_update_line(u3), Some(3));
    assert_eq!(ring.replay_since(2), vec![(3, u3.to_owned())]);
}

#[test]
fn reset_for_new_child_atomically_resets_all_protocol_caches_and_preserves_monotonic_seq() {
    let actor = AgentSessionActor::default();
    let init_req =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;
    assert!(actor.protocol().try_handle_initialize(init_req).is_none());
    let init_resp =
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"a"}}}"#;
    assert!(
        !actor
            .protocol()
            .observe_stdout_state_if_gen(0, init_resp, false)
            .dropped_stale_gen
    );
    assert!(actor.protocol().cached_init_value().is_some());

    let mut rpc_rx = actor.protocol().register_rpc("rs-rpc-1");
    let u1 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}}}"#;
    assert_eq!(actor.protocol().record_session_update(u1), Some(1));
    assert_eq!(actor.protocol().record_session_update(u1), Some(2));
    assert!(actor.protocol().try_claim_auto_auth(0));
    assert!(!actor.protocol().try_claim_auto_auth(0));
    actor.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":7,"method":"session/prompt","params":{"sessionId":"s-1","prompt":[]}}"#,
    );

    let next_gen = actor.reset_for_new_child();
    assert_eq!(next_gen, 1);
    assert_eq!(actor.snapshot().child_gen, 1);
    assert!(!actor.turns().has_active_turn("s-1"));
    assert!(actor.protocol().cached_init_value().is_none());
    assert_eq!(
        rpc_rx.try_recv().unwrap_err(),
        oneshot::error::TryRecvError::Closed
    );
    assert_eq!(
        actor.protocol().replay_since(0),
        Vec::<(u64, String)>::new()
    );
    assert_eq!(actor.protocol().latest_seq(), 2);
    assert!(!actor.protocol().try_claim_auto_auth(0));
    assert!(actor.protocol().try_claim_auto_auth(1));
    assert!(!actor.protocol().try_claim_auto_auth(1));
}

#[test]
fn stale_gen_stdout_frames_cannot_poison_new_child_init_rpcs_canonical_or_replay_ring() {
    let (stdin_tx, _stdin_rx) = mpsc::channel::<String>(16);
    let (stdout_tx, mut stdout_rx) = broadcast::channel::<OutboundFrame>(16);
    let sessions = AgentSessionActor::default();
    let st = SupervisorState {
        agent_id: Some("agy".to_owned()),
        stdin_tx,
        stdout_tx,
        sessions,
        canonical: CanonicalSessionTracker::new("agy", None),
        preempt: SessionPreemptTracker::default(),
        indexer_tx: Arc::new(Mutex::new(None)),
    };
    let terminals = TerminalManager::default();
    let init_req =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;
    assert!(
        st.sessions
            .protocol()
            .try_handle_initialize(init_req)
            .is_none()
    );
    st.canonical.observe_stdin_line(init_req);
    let _old_rpc = st.sessions.protocol().register_rpc("rs-same-id");

    // Reset to gen 1 and register fresh pending init + RPC with the SAME IDs.
    st.reset_child_state();
    assert_eq!(st.sessions.current_child_gen(), 1);
    assert!(
        st.sessions
            .protocol()
            .try_handle_initialize(init_req)
            .is_none()
    );
    st.canonical.observe_stdin_line(init_req);
    let (mut new_rpc_rx, _guard) = st
        .sessions
        .protocol()
        .register_rpc_if_gen("rs-same-id", 1)
        .expect("gen 1 registration must succeed");
    assert!(
        st.sessions
            .protocol()
            .register_rpc_if_gen("rs-stale", 0)
            .is_none()
    );

    // Delayed gen-0 stdout frames (init, RPC, session/update) must drop cleanly without touching
    // gen-1 canonical, init cache, RPC waiters, replay_ring, or stdout_tx.
    st.handle_stdout_line_for_gen(
        0,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"stale"},"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}"#.to_owned(),
        &terminals,
    );
    st.handle_stdout_line_for_gen(
        0,
        r#"{"jsonrpc":"2.0","id":"rs-same-id","result":{"from":"stale"}}"#.to_owned(),
        &terminals,
    );
    st.handle_stdout_line_for_gen(
        0,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"stale"}}}}"#.to_owned(),
        &terminals,
    );
    assert!(st.sessions.protocol().cached_init_value().is_none());
    assert!(!st.canonical.supports_session_close());
    assert_eq!(
        new_rpc_rx.try_recv().unwrap_err(),
        oneshot::error::TryRecvError::Empty
    );
    assert_eq!(st.sessions.protocol().latest_seq(), 0);
    assert!(stdout_rx.try_recv().is_err());

    // Real gen-1 responses succeed normally.
    st.handle_stdout_line_for_gen(
        1,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"fresh"}}}"#
            .to_owned(),
        &terminals,
    );
    st.handle_stdout_line_for_gen(
        1,
        r#"{"jsonrpc":"2.0","id":"rs-same-id","result":{"from":"fresh"}}"#.to_owned(),
        &terminals,
    );
    assert_eq!(
        st.sessions.protocol().cached_init_value().expect("cached")["agentInfo"]["name"],
        "fresh"
    );
    assert_eq!(
        new_rpc_rx.try_recv().expect("fresh rpc")["result"]["from"],
        "fresh"
    );
}

#[tokio::test]
async fn coalesced_initialize_prevents_thundering_herd_on_reset_and_preserves_slow_leader_on_timeout()
 {
    let actor = AgentSessionActor::default();
    let req1 = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;
    let req2 = r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":1}}"#;
    let req3 = r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":1}}"#;

    // Leader 1 claims gen 0; Waiters 2 and 3 both park behind Leader 1.
    assert!(
        actor
            .protocol()
            .try_handle_initialize_coalesced(req1, Duration::from_secs(5))
            .await
            .is_none()
    );
    let a2 = actor.clone();
    let mut w2 = tokio::spawn(async move {
        a2.protocol()
            .try_handle_initialize_coalesced(req2, Duration::from_secs(5))
            .await
    });
    let a3 = actor.clone();
    let mut w3 = tokio::spawn(async move {
        a3.protocol()
            .try_handle_initialize_coalesced(req3, Duration::from_secs(5))
            .await
    });
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;

    // Reset wakes both waiters: EXACTLY ONE takes gen-1 leadership (returns None), while the
    // other re-coalesces behind the new leader and waits for gen-1's reply!
    assert_eq!(actor.reset_for_new_child(), 1);
    let (leader_id, follower_handle) = tokio::select! {
        r2 = &mut w2 => { assert!(r2.expect("join").is_none()); (2u64, w3) }
        r3 = &mut w3 => { assert!(r3.expect("join").is_none()); (3u64, w2) }
    };
    tokio::task::yield_now().await;
    assert!(
        !follower_handle.is_finished(),
        "second waiter must re-coalesce behind new leader instead of stampeding"
    );

    // A short-timeout waiter 4 falls back without clearing leader_id from pending_ids.
    let req4 = r#"{"jsonrpc":"2.0","id":4,"method":"initialize","params":{"protocolVersion":1}}"#;
    assert!(
        actor
            .protocol()
            .try_handle_initialize_coalesced(req4, Duration::from_millis(1))
            .await
            .is_none()
    );
    // Slow leader's reply still caches cleanly and wakes the re-coalesced follower!
    let gen1_resp = json!({
        "jsonrpc": "2.0", "id": leader_id,
        "result": { "protocolVersion": 1, "agentInfo": { "name": "gen1" } }
    })
    .to_string();
    assert!(
        !actor
            .protocol()
            .observe_stdout_state_if_gen(1, &gen1_resp, false)
            .dropped_stale_gen
    );
    let cached = tokio::time::timeout(Duration::from_secs(2), follower_handle)
        .await
        .expect("follower must wake promptly")
        .expect("join")
        .expect("follower must receive cached reply");
    let v: Value = serde_json::from_str(&cached).expect("json");
    assert_eq!(v["result"]["agentInfo"]["name"], "gen1");
}

#[test]
fn sidecar_response_delivers_during_load_and_emit_index_precedes_latest_seq() {
    let actor = AgentSessionActor::default();
    let (mut rpc_rx, _guard) = actor
        .protocol()
        .register_rpc_if_gen("rs-steer-1", 0)
        .expect("register");
    let rpc_sidecar = r#"{"jsonrpc":"2.0","id":"rs-steer-1","result":{"stopReason":"end_turn"}}"#;
    let upd_sidecar = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"s"}}}}"#;

    // During is_loading == true, notification sidecars are suppressed, but JSON-RPC response
    // sidecars STILL resolve pending_rpcs and broadcast!
    let suppressed = actor.protocol().commit_sidecar_if_gen(0, upd_sidecar, true);
    assert!(!suppressed.should_broadcast);
    assert_eq!(suppressed.seq, None);

    let delivered = actor.protocol().commit_sidecar_if_gen(0, rpc_sidecar, true);
    assert!(delivered.should_broadcast);
    assert_eq!(delivered.seq, None);
    assert_eq!(
        rpc_rx.try_recv().expect("steer rpc must resolve")["result"]["stopReason"],
        "end_turn"
    );

    // Stage 1 (observe_stdout_state_if_gen) must NOT advance latest_seq before emit_index;
    // Stage 2 (finish_stdout_frame_if_gen) advances latest_seq only after emit_index runs.
    let st_out = actor
        .protocol()
        .observe_stdout_state_if_gen(0, upd_sidecar, false);
    assert!(!st_out.dropped_stale_gen);
    assert_eq!(actor.protocol().latest_seq(), 0);
    assert_eq!(
        actor
            .protocol()
            .finish_stdout_frame_if_gen(0, upd_sidecar, false),
        crate::agent_protocol_actor::FinishFrameOutcome::Broadcast { seq: Some(1) }
    );
    assert_eq!(actor.protocol().latest_seq(), 1);

    // Escaped session\/cancel must still extract sessionId for preempt_session.
    assert_eq!(
        extract_cancel_session_id(
            r#"{"jsonrpc":"2.0","method":"session\/cancel","params":{"sessionId":"s-esc"}}"#
        )
        .as_deref(),
        Some("s-esc")
    );
}

#[test]
fn supervisor_reset_child_state_syncs_canonical_before_waking_and_emits_child_exited() {
    let (idx_tx, mut idx_rx) = IndexerHandle::test_channel();
    let indexer_tx: IndexerSlot = Arc::new(Mutex::new(Some(idx_tx)));
    let sessions = AgentSessionActor::with_indexer(Arc::clone(&indexer_tx));
    sessions.set_running(true);
    let (stdin_tx, _stdin_rx) = mpsc::channel::<String>(16);
    let (stdout_tx, mut stdout_rx) = broadcast::channel::<OutboundFrame>(16);
    let st = SupervisorState {
        agent_id: Some("codex".to_owned()),
        stdin_tx,
        stdout_tx,
        sessions,
        canonical: CanonicalSessionTracker::new("codex-acp", None),
        preempt: SessionPreemptTracker::default(),
        indexer_tx,
    };

    assert_eq!(st.sessions.reset_for_new_child(), 1);
    st.sessions.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{"sessionId":"s-sync","prompt":[]}}"#,
    );
    let ActiveSteerAttempt::InFlight(guard) = st.sessions.turns().try_begin_active_steer("s-sync")
    else {
        panic!("expected InFlight steer guard");
    };
    let steer = r#"{"jsonrpc":"2.0","id":77,"method":"_session/steering","params":{"sessionId":"s-sync","prompt":[{"type":"text","text":"go"}]}}"#;
    let _ = st
        .canonical
        .observe_stdin_line_with_steer(steer, Some((0, guard)));
    let _ = st.sessions.observe_stdout_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}"#,
        false,
    );
    while idx_rx.try_recv().is_ok() {}

    st.reset_child_state();
    assert_eq!(st.sessions.current_child_gen(), 2);
    let (ok_gen2, _) = st.canonical.observe_retry_stdin_if_gen(
        r#"{"jsonrpc":"2.0","id":88,"method":"session/prompt","params":{"sessionId":"s-ok","prompt":[]}}"#,
        2,
    );
    assert!(ok_gen2, "canonical.reset_gen must match child_gen == 2");
    let (ok_gen1, _) = st.canonical.observe_retry_stdin_if_gen(
        r#"{"jsonrpc":"2.0","id":89,"method":"session/prompt","params":{"sessionId":"s-old","prompt":[]}}"#,
        1,
    );
    assert!(!ok_gen1, "stale gen 1 retry must be rejected");

    let mut saw_child_exited = false;
    let mut saw_turn_finished = false;
    while let Ok(ev) = idx_rx.try_recv() {
        match ev {
            IndexEvent::ChildExited(session_ids) if session_ids.iter().any(|s| s == "s-sync") => {
                saw_child_exited = true;
            }
            IndexEvent::TurnFinished { session_id, .. } if session_id == "s-sync" => {
                saw_turn_finished = true;
            }
            _ => {}
        }
    }
    assert!(saw_child_exited);
    assert!(!saw_turn_finished);
    let err_frame = stdout_rx.try_recv().expect("interrupted steer error");
    let ev: Value = serde_json::from_str(&err_frame.line).expect("json");
    assert_eq!(ev["id"], json!(77));
    assert_eq!(ev["error"]["code"], -32000);
}

#[tokio::test]
async fn handle_stdout_line_preserves_exact_prompt_response_usage_and_model_id() {
    let dir = std::env::temp_dir().join(format!(
        "redstart-sup-telem-{}-{}",
        std::process::id(),
        crate::db_attention::now_epoch_millis()
    ));
    std::fs::create_dir_all(&dir).expect("tempdir");
    let db = ServerDb::open(&dir.join("sup.db")).await.expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (phone_tx, _phone_rx) = broadcast::channel(16);
    let indexer = spawn_indexer(Arc::clone(&db_cell), phone_tx);
    let indexer_slot: IndexerSlot = Arc::new(Mutex::new(Some(indexer.clone())));
    let sessions = AgentSessionActor::with_indexer(indexer_slot.clone());
    sessions.set_agent_id("claude".to_owned());
    sessions.set_running(true);
    let (stdin_tx, _stdin_rx) = mpsc::channel(16);
    let (stdout_tx, _stdout_rx) = broadcast::channel(16);
    let sup = SupervisorState {
        agent_id: Some("claude".to_owned()),
        stdin_tx,
        stdout_tx,
        sessions,
        canonical: CanonicalSessionTracker::default(),
        preempt: SessionPreemptTracker::default(),
        indexer_tx: indexer_slot,
    };
    let terminals = TerminalManager::default();
    let sid = "sess-sup-exact-1";
    let prompt_req = json!({
        "jsonrpc": "2.0", "id": 42, "method": "session/prompt",
        "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "Summarize" }] }
    })
    .to_string();
    sup.sessions.observe_stdin_line(&prompt_req);
    indexer.send(IndexEvent::Inbound(prompt_req));
    sup.handle_stdout_line(
        json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": { "sessionId": sid, "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "Here is the exact summary." }
            }}
        })
        .to_string(),
        &terminals,
    );
    sup.handle_stdout_line(
        json!({
            "jsonrpc": "2.0", "id": 42,
            "result": {
                "stopReason": "end_turn", "modelId": "claude-sonnet-4",
                "usage": {
                    "inputTokens": 2400, "outputTokens": 115, "cachedReadTokens": 1800,
                    "cost": { "amount": 0.015, "currency": "USD" }
                }
            }
        })
        .to_string(),
        &terminals,
    );
    indexer.flush().await;
    let rows = list_session_turn_telemetry(db.pool(), sid, 10)
        .await
        .expect("list telemetry");
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].is_estimated);
    assert_eq!(rows[0].model_id.as_deref(), Some("claude-sonnet-4"));
    assert_eq!(rows[0].input_tokens, Some(2400));
    assert_eq!(rows[0].output_tokens, 115);
    assert_eq!(rows[0].cached_read_tokens, Some(1800));
    assert_eq!(rows[0].cost_amount, Some(0.015));
    let _ = std::fs::remove_dir_all(&dir);
}
