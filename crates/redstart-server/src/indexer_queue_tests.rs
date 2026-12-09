use super::*;
use serde_json::json;

#[tokio::test]
async fn single_fifo_queue_preserves_order_across_saturation_and_drains_on_drop() {
    let (handle, mut rx) = IndexerHandle::channel();
    for i in 0..INDEXER_QUEUE_CAPACITY {
        handle.send(IndexEvent::Outbound {
            line: format!("chunk-{i}"),
            finished_session_id: None,
            is_loading: false,
        });
    }
    handle.send(IndexEvent::Outbound {
        line: "dropped-chunk".to_owned(),
        finished_session_id: None,
        is_loading: false,
    });
    handle.send(IndexEvent::TurnFinished {
        session_id: "s1".to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: false,
    });
    for _ in 0..256 {
        assert!(rx.try_recv().is_some());
    }
    handle.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "session/prompt",
            "params": {"sessionId": "s1", "prompt": [{"type": "text", "text": "Turn 2"}]}
        })
        .to_string(),
    ));
    handle.send(IndexEvent::Outbound {
        line: "turn2-tool".to_owned(),
        finished_session_id: None,
        is_loading: false,
    });
    let (ack_tx, _ack_rx) = oneshot::channel();
    handle.send(IndexEvent::Barrier(vec![ack_tx]));
    drop(handle);

    let mut remaining = Vec::new();
    while let Some(ev) = rx.recv().await {
        remaining.push(ev);
    }
    assert_eq!(remaining.len(), (INDEXER_QUEUE_CAPACITY - 256) + 4);
    let tail = &remaining[remaining.len() - 4..];
    assert!(matches!(tail[0], IndexEvent::TurnFinished { .. }));
    assert!(matches!(tail[1], IndexEvent::InboundPrompt { .. }));
    assert!(matches!(
        tail[2],
        IndexEvent::Outbound { ref line, .. } if line == "turn2-tool"
    ));
    assert!(matches!(tail[3], IndexEvent::Barrier(_)));
}

#[tokio::test]
async fn barrier_coalescing_and_turn_finish_compaction_never_starve_inbound_prompts() {
    let (handle, mut rx) = IndexerHandle::channel();
    let huge_resp = json!({
        "jsonrpc": "2.0", "id": 9,
        "result": { "stopReason": "end_turn", "blob": "x".repeat(2 * 1024 * 1024) }
    })
    .to_string();
    for _ in 0..20 {
        handle.send(IndexEvent::Outbound {
            line: huge_resp.clone(),
            finished_session_id: Some("s-big".to_owned()),
            is_loading: false,
        });
    }
    let mut live_rxs = Vec::new();
    for i in 0..5000 {
        let (tx, r) = oneshot::channel();
        if i % 2 != 0 {
            live_rxs.push(r);
        }
        handle.send(IndexEvent::Barrier(vec![tx]));
    }
    handle.send(IndexEvent::InboundPrompt {
        session_id: "s-big".to_owned(),
        body: "Must not be starved".to_owned(),
        raw_json: None,
    });
    handle.send(IndexEvent::InboundCancel {
        session_id: "s-big".to_owned(),
    });
    drop(handle);

    let mut events = Vec::new();
    while let Some(ev) = rx.recv().await {
        events.push(ev);
    }
    assert_eq!(events.len(), 23);
    assert!(
        events[..20]
            .iter()
            .all(|e| matches!(e, IndexEvent::TurnFinished { .. }))
    );
    assert!(
        matches!(&events[20], IndexEvent::Barrier(w) if !w.is_empty() && w.len() <= MAX_BARRIER_WAITERS)
    );
    assert!(matches!(events[21], IndexEvent::InboundPrompt { .. }));
    assert!(matches!(events[22], IndexEvent::InboundCancel { .. }));
    drop(live_rxs);
}
