use super::*;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

#[tokio::test]
async fn indexes_full_turn_fifo_without_ws_clients_and_broadcasts_turn_finished() {
    let dir = std::env::temp_dir().join(format!(
        "redstart-indexer-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db = ServerDb::open(&dir.join("state.db")).await.unwrap();
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(16);
    let mut buf = IndexerBuffer::default();

    let deps = IndexerDeps {
        phone_action_tx: &phone_tx,
        on_turn_finished: None,
        push_dispatcher: None,
        runs: None,
    };

    process_event(
        &db_cell,
        deps,
        &mut buf,
        IndexEvent::Inbound(
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "session/prompt",
                "params": { "sessionId": "s-idx", "prompt": [{"type": "text", "text": "Run checks"}] }
            })
            .to_string(),
        ),
    )
    .await;
    process_event(
        &db_cell,
        deps,
        &mut buf,
        IndexEvent::Outbound {
            line: json!({
                "jsonrpc": "2.0", "method": "session/update",
                "params": {
                    "sessionId": "s-idx",
                    "update": { "sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "cargo test", "status": "in_progress" }
                }
            })
            .to_string(),
            finished_session_id: None,
            is_loading: false,
        },
    )
    .await;
    process_event(
        &db_cell,
        deps,
        &mut buf,
        IndexEvent::Outbound {
            line: json!({
                "jsonrpc": "2.0", "method": "session/update",
                "params": {
                    "sessionId": "s-idx",
                    "update": { "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "REPLAYED DUPLICATE"} }
                }
            })
            .to_string(),
            finished_session_id: None,
            is_loading: true,
        },
    )
    .await;
    process_event(
        &db_cell,
        deps,
        &mut buf,
        IndexEvent::Outbound {
            line:
                json!({ "jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": "boom"} })
                    .to_string(),
            finished_session_id: Some("s-idx".to_owned()),
            is_loading: false,
        },
    )
    .await;

    let events = db.list_session_events("s-idx", 50).await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].body, "Run checks");
    assert_eq!(events[1].status.as_deref(), Some("failed"));

    let first_notif = phone_rx.try_recv().unwrap();
    assert!(first_notif.contains("\"active_turns_changed\"") && first_notif.contains("\"s-idx\""));
    let notif = phone_rx.try_recv().unwrap();
    assert!(notif.contains("\"turn_finished\"") && notif.contains("\"s-idx\""));

    let _ = std::fs::remove_dir_all(&dir);
}
