use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, oneshot, watch};

use super::*;
use crate::agent::OutboundFrame;
use crate::db_events::{MAX_BODY_BYTES, MAX_THOUGHT_BYTES, MAX_TOOL_FIELD_BYTES};

#[test]
fn replay_accumulator_enforces_item_and_byte_bounds_with_o1_tool_updates() {
    let mut acc = ReplayAccumulator::default();
    for i in 0..(MAX_REPLAY_ITEMS + 25) {
        let ev = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-bound",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": format!("tc-{i}"),
                    "title": "x".repeat(1000),
                    "status": "in_progress",
                    "rawInput": {"blob": "y".repeat(MAX_TOOL_FIELD_BYTES + 4096)}
                }
            }
        });
        acc.observe_update("s-bound", &ev);
    }
    let last_id = format!("tc-{}", MAX_REPLAY_ITEMS + 24);
    acc.observe_update(
        "s-bound",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-bound",
                "update": { "sessionUpdate": "tool_call_update", "toolCallId": last_id, "status": "completed" }
            }
        }),
    );
    acc.observe_update(
        "s-bound",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-bound",
                "update": { "sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "t".repeat(MAX_THOUGHT_BYTES + 2048)} }
            }
        }),
    );
    acc.observe_update(
        "s-bound",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-bound",
                "update": { "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "b".repeat(MAX_BODY_BYTES + 2048)} }
            }
        }),
    );

    let items = acc.into_items();
    assert_eq!(items.len(), MAX_REPLAY_ITEMS);
    let agent = items.last().unwrap();
    assert_eq!(agent.kind, "agent");
    assert_eq!(agent.thought.len(), MAX_THOUGHT_BYTES);
    assert_eq!(agent.body.len(), MAX_BODY_BYTES);
    let updated_tool = &items[items.len() - 2];
    assert_eq!(updated_tool.status.as_deref(), Some("completed"));
    assert!(updated_tool.title.as_deref().unwrap().len() <= 512);
    assert!(updated_tool.raw_json.as_deref().unwrap().len() <= MAX_TOOL_FIELD_BYTES);
}

#[tokio::test]
async fn collect_session_load_replay_discards_items_on_broadcast_lag_and_uses_oneshot() {
    let (tx, mut rx) = broadcast::channel::<OutboundFrame>(2);
    let (rpc_tx, mut rpc_rx) = oneshot::channel::<Value>();
    let (_gen_tx, mut gen_rx) = watch::channel(1u64);
    let mut acc = ReplayAccumulator::default();

    for i in 0..5 {
        let _ = tx.send(OutboundFrame {
            seq: None,
            line: json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-lag",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": format!("part-{i}")}
                    }
                }
            })
            .to_string(),
            finished_session_id: None,
            is_loading: true,
            loading_session_id: Some("s-lag".to_owned()),
        });
    }
    let _ = rpc_tx.send(json!({
        "jsonrpc": "2.0",
        "id": "rs-open-load-99",
        "result": {"configOptions": [{"id": "model", "currentValue": "pro"}]}
    }));

    let (loaded_ok, opts) = collect_session_load_replay(
        &mut rx,
        &mut rpc_rx,
        &mut gen_rx,
        &mut acc,
        "s-lag",
        "rs-open-load-99",
        1,
        Duration::from_secs(2),
    )
    .await;
    assert!(
        !loaded_ok,
        "lagged replay must return loaded_from_agent=false"
    );
    assert!(
        acc.into_items().is_empty(),
        "lagged partial replay items must be discarded"
    );
    assert_eq!(opts.len(), 1);
    assert_eq!(opts[0]["id"], "model");
}

#[tokio::test]
async fn session_load_coordinator_survives_leader_disconnect_and_delivers_to_follower() {
    let coord = SessionLoadCoordinator::default();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runs = Arc::new(AtomicUsize::new(0));

    let leader_coord = coord.clone();
    let started_tx = Arc::clone(&started);
    let release_rx = Arc::clone(&release);
    let runs_leader = Arc::clone(&runs);
    let leader_task = tokio::spawn(async move {
        leader_coord
            .run_or_join("agy", "s-detach", move || async move {
                runs_leader.fetch_add(1, Ordering::SeqCst);
                started_tx.notify_one();
                release_rx.notified().await;
                AgentLoadOutcome {
                    loaded_from_agent: true,
                    short_circuited: false,
                    items: vec![user_item("u1".to_owned(), "Replayed".to_owned())],
                    plan: Vec::new(),
                    config_options: Vec::new(),
                    usage: None,
                }
            })
            .await
    });

    started.notified().await;

    // Follower joins the in-flight load before the leader disconnects.
    let follower_coord = coord.clone();
    let runs_follower = Arc::clone(&runs);
    let follower_task = tokio::spawn(async move {
        follower_coord
            .run_or_join("agy", "s-detach", move || async move {
                runs_follower.fetch_add(1, Ordering::SeqCst);
                AgentLoadOutcome {
                    loaded_from_agent: false,
                    short_circuited: false,
                    items: Vec::new(),
                    plan: Vec::new(),
                    config_options: Vec::new(),
                    usage: None,
                }
            })
            .await
    });
    tokio::task::yield_now().await;

    // Simulate leader HTTP disconnect by aborting the leader's request future.
    leader_task.abort();
    let _ = leader_task.await;

    // Release the detached loader; the follower must receive the completed replay without re-running.
    release.notify_one();
    let outcome = tokio::time::timeout(Duration::from_secs(2), follower_task)
        .await
        .expect("follower completes")
        .expect("follower join")
        .expect("outcome present");
    assert!(outcome.loaded_from_agent);
    assert_eq!(outcome.items.len(), 1);
    assert_eq!(outcome.items[0].body, "Replayed");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "loader must execute only once"
    );
}

#[tokio::test]
async fn session_load_coordinator_enforces_hard_max_in_flight_bound() {
    let coord = SessionLoadCoordinator::default();
    let release = Arc::new(Notify::new());
    let mut handles = Vec::with_capacity(MAX_IN_FLIGHT_LOADS);

    for i in 0..MAX_IN_FLIGHT_LOADS {
        let c = coord.clone();
        let rel = Arc::clone(&release);
        let sid = format!("s-cap-{i}");
        let started = Arc::new(Notify::new());
        let started_tx = Arc::clone(&started);
        handles.push(tokio::spawn(async move {
            c.run_or_join("agy", &sid, move || async move {
                started_tx.notify_one();
                rel.notified().await;
                AgentLoadOutcome {
                    loaded_from_agent: true,
                    short_circuited: false,
                    items: Vec::new(),
                    plan: Vec::new(),
                    config_options: Vec::new(),
                    usage: None,
                }
            })
            .await
        }));
        started.notified().await;
    }

    // One more distinct session must be rejected immediately (returning None) without executing loader.
    let overflow_ran = Arc::new(AtomicUsize::new(0));
    let overflow_flag = Arc::clone(&overflow_ran);
    let overflow = coord
        .run_or_join("agy", "s-overflow", move || async move {
            overflow_flag.fetch_add(1, Ordering::SeqCst);
            AgentLoadOutcome {
                loaded_from_agent: true,
                short_circuited: false,
                items: Vec::new(),
                plan: Vec::new(),
                config_options: Vec::new(),
                usage: None,
            }
        })
        .await;
    assert!(overflow.is_none(), "saturated coordinator must return None");
    assert_eq!(overflow_ran.load(Ordering::SeqCst), 0);

    release.notify_waiters();
    for h in handles {
        let res = h.await.expect("in-flight load joins");
        assert!(res.is_some());
    }
}

#[test]
fn replay_accumulator_hides_followup_checklist_updates_and_clears_plan_on_nontext_user_chunk() {
    let mut acc = ReplayAccumulator::default();
    acc.observe_update(
        "s-cl",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-cl",
                "update": { "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Planning. "} }
            }
        }),
    );
    acc.observe_update(
        "s-cl",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-cl",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-todo-1",
                    "title": "TodoWrite",
                    "status": "in_progress",
                    "rawInput": {"todos": [{"content": "Step 1", "status": "completed"}]}
                }
            }
        }),
    );
    // Title-less follow-up update for hidden checklist tool must NOT create a phantom "Tool call".
    acc.observe_update(
        "s-cl",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-cl",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-todo-1",
                    "status": "completed"
                }
            }
        }),
    );
    acc.observe_update(
        "s-cl",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-cl",
                "update": { "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."} }
            }
        }),
    );
    assert_eq!(acc.plan.len(), 1);

    // Non-text user_message_chunk (e.g. image/audio) starts a new user turn and clears prior plan.
    acc.observe_update(
        "s-cl",
        &json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-cl",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "image", "mimeType": "image/png", "data": "AAAA"}
                }
            }
        }),
    );
    assert!(
        acc.plan.is_empty(),
        "non-text user_message_chunk must clear prior turn's plan"
    );
    let items = acc.into_items();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].kind, "agent");
    assert_eq!(items[0].body, "Planning. Done.");
    assert_eq!(items[1].kind, "user");
    assert_eq!(items[1].attachments.len(), 1);
    assert_eq!(items[1].attachments[0].kind, "image");
    assert_eq!(
        items[1].attachments[0].mime_type.as_deref(),
        Some("image/png")
    );
}

#[test]
fn replay_accumulator_merges_usage_without_wiping_context_size_or_cost() {
    let mut acc = ReplayAccumulator::default();
    acc.observe_update(
        "s-u",
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-u",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 40_000,
                    "size": 200_000,
                    "cost": { "amount": 0.042, "currency": "USD" },
                    "_meta": {
                        "_claude/rateLimit": {
                            "rateLimitType": "five_hour",
                            "status": "allowed",
                            "utilization": 0.25
                        }
                    }
                }
            }
        }),
    );
    // Follow-up agent_message_chunk._meta.usage omits `size`, `cost`, and rate limit.
    acc.observe_update(
        "s-u",
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-u",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "hello" },
                    "_meta": {
                        "usage": {
                            "inputTokens": 1200,
                            "outputTokens": 300,
                            "totalTokens": 1500
                        }
                    }
                }
            }
        }),
    );
    let usage = acc.usage.expect("merged usage present");
    assert_eq!(
        usage["size"], 200_000,
        "size from usage_update must be preserved"
    );
    assert_eq!(usage["used"], 1500);
    assert_eq!(usage["inputTokens"], 1200);
    assert_eq!(usage["outputTokens"], 300);
    assert_eq!(usage["cost"]["amount"], 0.042);
    assert_eq!(usage["cost"]["currency"], "USD");
    assert_eq!(usage["_meta"]["_claude/rateLimit"]["status"], "allowed");
}
