use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::db_types::PersistedSessionEvent;
use redstart_server::indexer::{IndexEvent, spawn_indexer_with_wake};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::session_reconcile::{SnapshotItem, reconcile_timeline_items};
use serde_json::{Value, json};
use sqlx::Row;
use tokio::sync::{Notify, OnceCell, broadcast};
use tower::ServiceExt;

fn temp_db_path(prefix: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "redstart-{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ))
}

fn persisted_ev(key: &str, kind: &str, body: &str) -> PersistedSessionEvent {
    PersistedSessionEvent {
        item_key: key.to_owned(),
        kind: kind.to_owned(),
        tool_call_id: None,
        title: None,
        tool_kind: None,
        status: None,
        thought: String::new(),
        body: body.to_owned(),
        raw_json: None,
        updated_at: 1,
    }
}

fn snap_item(id: &str, kind: &str, body: &str) -> SnapshotItem {
    SnapshotItem {
        id: id.to_owned(),
        kind: kind.to_owned(),
        thought: String::new(),
        body: body.to_owned(),
        tool_call_id: None,
        title: None,
        tool_kind: None,
        status: None,
        detail: None,
        raw_json: None,
        ui_card: None,
        attachments: Vec::new(),
    }
}

fn chunk_update_event(sid: &str, update_kind: &str, text: &str) -> IndexEvent {
    IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": update_kind,
                    "content": {"type": "text", "text": text}
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    }
}

fn mock_app(agent: AgentHandle, db: ServerDb) -> axum::Router {
    build_router_with_db(
        AppState {
            registry: AgentRegistry::single("mock", "Mock", agent),
            token: None,
            connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    )
}

#[tokio::test]
async fn sqlite_wal_normal_sync_and_coalesced_fts5_search_across_bpe_chunks() {
    let dir = temp_db_path("wal-fts");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");

    let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(db.pool())
        .await
        .expect("journal_mode");
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    let sync_mode: i64 = sqlx::query_scalar("PRAGMA synchronous")
        .fetch_one(db.pool())
        .await
        .expect("synchronous");
    assert_eq!(sync_mode, 1, "WAL mode must use PRAGMA synchronous=NORMAL");

    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(32);
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, None);

    indexer.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0", "id": "p-1", "method": "session/prompt",
            "params": { "sessionId": "s-bpe", "prompt": [{"type": "text", "text": "Fix FTS5 indexing"}] }
        })
        .to_string(),
    ));
    // Echoed user_message_chunk must NOT create a duplicate FTS5 row or corrupt the user message.
    indexer.send(chunk_update_event(
        "s-bpe",
        "user_message_chunk",
        "Fix FTS5 indexing",
    ));

    // Stream assistant response in realistic tiny BPE chunks (<4 bytes and split words).
    for chunk in [
        "Imp",
        "lement",
        "ed ",
        "SQL",
        "ite ",
        "FTS5",
        " indexing",
        " on ",
        "the ",
        "Red",
        "start",
        " server.",
    ] {
        indexer.send(chunk_update_event("s-bpe", "agent_message_chunk", chunk));
    }
    indexer.send(IndexEvent::TurnFinished {
        session_id: "s-bpe".to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: false,
    });
    indexer.flush().await;

    for query in ["fts5 server", "redstart", "sql"] {
        let hits = db.search(query, 10).await.expect("search");
        assert_eq!(hits.len(), 1, "expected hit for query `{query}`");
        assert_eq!(hits[0].session_id, "s-bpe");
    }

    let fts_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_turns_fts WHERE session_id = 's-bpe'")
            .fetch_one(db.pool())
            .await
            .expect("fts count");
    assert_eq!(fts_count, 2);

    let empty = db
        .list_session_events("s-brand-new-empty", 50)
        .await
        .expect("empty");
    assert_eq!(empty.len(), 0);

    db.index_turn("s-legacy", "Agent", "Legacy reconstructed answer")
        .await
        .expect("legacy index");
    let legacy = db
        .list_session_events("s-legacy", 50)
        .await
        .expect("legacy list");
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].body, "Legacy reconstructed answer");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn consecutive_user_prompts_echo_suppression_and_stale_plan_rejection() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(16);
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, None);

    indexer.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0", "id": "p-1", "method": "session/prompt",
            "params": {
                "sessionId": "s-user",
                "prompt": [
                    {"type": "text", "text": "Describe this"},
                    {"type": "resource", "resource": {"uri": "file:///a.rs"}}
                ]
            }
        })
        .to_string(),
    ));
    for echo_chunk in ["[System instruction: concise]\n", "Describe ", "this"] {
        indexer.send(chunk_update_event(
            "s-user",
            "user_message_chunk",
            echo_chunk,
        ));
    }
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-user",
                "update": { "sessionUpdate": "plan", "entries": [{"content": "Old Turn 1 step", "status": "in_progress"}] }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0", "id": "p-2", "method": "_session/steering",
            "params": { "sessionId": "s-user", "prompt": [{"type": "text", "text": "Check tests first"}] }
        })
        .to_string(),
    ));
    indexer.flush().await;

    let events = db.list_session_events("s-user", 50).await.expect("events");
    let user_rows: Vec<&PersistedSessionEvent> =
        events.iter().filter(|e| e.kind == "user").collect();
    assert_eq!(
        user_rows.len(),
        2,
        "consecutive user prompts must not merge"
    );
    assert_eq!(user_rows[0].body, "Describe this\n[Attached file:///a.rs]");
    assert_eq!(user_rows[1].body, "Check tests first");
    assert!(db.latest_plan_json("s-user").await.expect("plan").is_none());

    db.insert_session_message("s-direct", "user", "", "Turn 1")
        .await
        .expect("u1");
    db.upsert_plan_event(
        "s-direct",
        r#"{"steps":[{"title":"Stale","status":"in_progress"}]}"#,
    )
    .await
    .expect("plan");
    assert!(
        db.latest_plan_json("s-direct")
            .await
            .expect("active")
            .is_some()
    );
    db.append_session_message("s-direct", "user", "", "Turn 2", true)
        .await
        .expect("u2");
    assert!(
        db.latest_plan_json("s-direct")
            .await
            .expect("stale")
            .is_none()
    );
    let direct_rows: Vec<i64> = sqlx::query(
        "SELECT id FROM session_events WHERE session_id = 's-direct' AND kind = 'user' ORDER BY id ASC",
    )
    .fetch_all(db.pool())
    .await
    .expect("ids")
    .into_iter()
    .map(|r| r.get("id"))
    .collect();
    assert_eq!(direct_rows.len(), 2);
    assert!(direct_rows[1] > direct_rows[0]);
}

#[tokio::test]
async fn turn_without_stop_reason_finalizes_tools_plan_and_wakes_queue() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(16);
    let wake = Arc::new(Notify::new());
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, Some(Arc::clone(&wake)));

    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-compact",
                "update": { "sessionUpdate": "tool_call", "toolCallId": "tc-comp", "title": "compact", "status": "in_progress" }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-compact",
                "update": { "sessionUpdate": "plan", "steps": [{"title": "Compact context", "status": "in_progress"}] }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    let notified = wake.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "id": "rs-ccomp-1", "result": {"freedTokens": 1200}
        })
        .to_string(),
        finished_session_id: Some("s-compact".to_owned()),
        is_loading: false,
    });

    tokio::time::timeout(Duration::from_secs(3), notified)
        .await
        .expect("on_turn_finished wake must fire even without stopReason");
    indexer.flush().await;

    let notif = phone_rx.try_recv().expect("turn_finished broadcast");
    assert!(notif.contains("\"turn_finished\"") && notif.contains("\"end_turn\""));

    let (events, plan) = db
        .read_session_snapshot("s-compact", 50)
        .await
        .expect("snapshot");
    let tool = events
        .iter()
        .find(|e| e.tool_call_id.as_deref() == Some("tc-comp"))
        .expect("tool exists");
    assert_eq!(tool.status.as_deref(), Some("completed"));
    assert!(plan.unwrap_or_default().contains("\"completed\""));
}

#[tokio::test]
async fn session_catalog_uses_lossless_rpc_under_heavy_broadcast_burst() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      i=0
      while [ "$i" -lt 4500 ]; do
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"noisy","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}\n'
        i=$((i + 1))
      done
      printf '{"jsonrpc":"2.0","id":"%s","result":{"sessions":[{"sessionId":"s-survives","title":"Survived Lag"}]}}\n' "$id"
      ;;
  esac
done
"#;
    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = mock_app(agent.clone(), db);

    let resp = tokio::time::timeout(
        Duration::from_secs(8),
        app.oneshot(
            Request::builder()
                .uri("/api/sessions")
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .expect("catalog RPC must not stall on broadcast lag")
    .expect("router response");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let sessions = parsed["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["session_id"], "s-survives");

    agent.shutdown();
}

#[tokio::test]
async fn concurrent_open_coalesces_single_flight_and_validates_inputs() {
    let counter_file = temp_db_path("load-count");
    let script = format!(
        r#"
COUNT_FILE="{}"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '1\n' >> "$COUNT_FILE"
      sleep 0.15
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-co","update":{{"sessionUpdate":"user_message_chunk","content":{{"type":"text","text":"Hi"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-co","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Hello"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"configOptions":[{{"id":"mode","currentValue":"fast"}}]}}}}\n' "$id"
      ;;
  esac
done
"#,
        counter_file.display()
    );
    let agent = AgentHandle::spawn("sh".to_owned(), vec!["-c".to_owned(), script], None);
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = mock_app(agent.clone(), db);

    let huge_sid = "s".repeat(300);
    for req in [
        Request::builder()
            .method("POST")
            .uri(format!("/api/sessions/{huge_sid}/open"))
            .body(Body::empty())
            .unwrap(),
        Request::builder()
            .uri(format!("/api/sessions/{huge_sid}/snapshot"))
            .body(Body::empty())
            .unwrap(),
        Request::builder()
            .method("POST")
            .uri("/api/sessions/s-co/open")
            .body(Body::from(json!({"cwd": "a".repeat(5000)}).to_string()))
            .unwrap(),
    ] {
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    let mut handles = Vec::new();
    for _ in 0..4 {
        let router = app.clone();
        handles.push(tokio::spawn(async move {
            let resp = router
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/sessions/s-co/open")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }));
    }
    for h in handles {
        let snap = h.await.unwrap();
        assert_eq!(snap["loaded_from_agent"], true);
        let items = snap["items"].as_array().unwrap();
        assert_eq!(
            items.len(),
            2,
            "concurrent /open must not duplicate: {items:?}"
        );
        assert_eq!(items[0]["body"], "Hi");
        assert_eq!(items[1]["body"], "Hello");
    }

    let load_count = std::fs::read_to_string(&counter_file)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(load_count, 1, "expected single-flight session/load");

    let _ = std::fs::remove_file(&counter_file);
    agent.shutdown();
}

#[tokio::test]
async fn open_session_discards_lagged_replay_and_falls_back_to_sqlite_without_stall() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      i=0
      while [ "$i" -lt 4500 ]; do
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-lag","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"chunk"}}}}\n'
        i=$((i + 1))
      done
      printf '{"jsonrpc":"2.0","id":"%s","result":{"configOptions":[{"id":"mode","currentValue":"deep"}]}}\n' "$id"
      ;;
  esac
done
"#;
    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    db.insert_session_message("s-lag", "user", "", "Intact user turn")
        .await
        .expect("u");
    db.insert_session_message("s-lag", "agent", "", "Intact persisted answer")
        .await
        .expect("a");
    let app = mock_app(agent.clone(), db);

    let resp = tokio::time::timeout(
        Duration::from_secs(8),
        app.oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/s-lag/open")
                .body(Body::from("{}"))
                .unwrap(),
        ),
    )
    .await
    .expect("must not stall 20s on lagged broadcast")
    .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["config_options"][0]["id"], "mode");
    if parsed["loaded_from_agent"] == false {
        let items = parsed["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["body"], "Intact user turn");
        assert_eq!(items[1]["body"], "Intact persisted answer");
    }

    agent.shutdown();
}

#[tokio::test]
async fn snapshot_barrier_flushes_debounced_chunks_before_returning_replay_seq() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-live","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Streaming "}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-live","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"immediately!"}}}}\n'
      sleep 2
      ;;
  esac
done
"#;
    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = mock_app(agent.clone(), db);

    let mut rx = agent.subscribe();
    agent
        .send_line(
            json!({
                "jsonrpc": "2.0", "id": "live-1", "method": "session/prompt",
                "params": {"sessionId": "s-live", "prompt": [{"type": "text", "text": "Go"}]}
            })
            .to_string(),
        )
        .await
        .expect("send prompt");

    let mut seen_second = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
            && frame.line.contains("immediately!")
        {
            seen_second = true;
            break;
        }
    }
    assert!(seen_second, "agent should emit both streaming chunks");

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/sessions/s-live/snapshot")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert!(parsed["replay_seq"].as_u64().unwrap() >= 2);
    let items = parsed["items"].as_array().unwrap();
    let agent_msg = items.iter().find(|i| i["kind"] == "agent").expect("agent");
    assert_eq!(agent_msg["body"], "Streaming immediately!");

    agent.shutdown();
}

#[test]
fn reconcile_preserves_repeated_prompts_attachments_non_tail_and_unanchored_windows() {
    let persisted_3turns = vec![
        persisted_ev("u1", "user", "continue"),
        persisted_ev("a1", "agent", "Step 1"),
        persisted_ev("u2", "user", "continue"),
        persisted_ev("a2", "agent", "Step 2"),
        persisted_ev("u3", "user", "continue"),
        persisted_ev("a3", "agent", "Step 3"),
    ];
    let merged1 = reconcile_timeline_items(
        &[snap_item("r1", "user", "continue")],
        &persisted_3turns,
        false,
    );
    assert_eq!(merged1.len(), 6);
    assert_eq!(merged1[1].body, "Step 1");
    assert_eq!(merged1[3].body, "Step 2");
    assert_eq!(merged1[5].body, "Step 3");

    let merged2 = reconcile_timeline_items(
        &[
            snap_item("r1", "user", "continue"),
            snap_item("r2", "agent", "Step 1"),
            snap_item("r3", "user", "continue"),
        ],
        &persisted_3turns,
        false,
    );
    assert_eq!(merged2.len(), 6);
    assert_eq!(merged2[3].body, "Step 2");
    assert_eq!(merged2[5].body, "Step 3");

    let merged_att = reconcile_timeline_items(
        &[
            snap_item("r1", "agent", "Earlier reply"),
            snap_item("r2", "user", "Check this"),
        ],
        &[
            persisted_ev("a0", "agent", "Earlier reply"),
            persisted_ev("u1", "user", "Check this\n[Attached file:///a.rs]"),
            persisted_ev("a1", "agent", "Done checking"),
        ],
        false,
    );
    assert_eq!(merged_att.len(), 3);
    assert_eq!(merged_att[1].body, "Check this\n[Attached file:///a.rs]");
    assert_eq!(merged_att[2].body, "Done checking");

    let merged_nontail = reconcile_timeline_items(
        &[
            snap_item("r1", "user", "Anchor prompt"),
            snap_item("r2", "agent", "Different replay wording"),
        ],
        &[
            persisted_ev("u1", "user", "Anchor prompt"),
            persisted_ev("a1", "agent", "Persisted wording"),
            persisted_ev("u2", "user", "Next turn"),
        ],
        false,
    );
    assert_eq!(merged_nontail.len(), 3);
    assert_eq!(merged_nontail[2].body, "Next turn");

    let merged_unanchored = reconcile_timeline_items(
        &[
            snap_item("r1", "user", "Newest question 99"),
            snap_item("r2", "agent", "Newest answer 99"),
        ],
        &[
            persisted_ev("u1", "user", "Old Q1"),
            persisted_ev("a1", "agent", "Old A1"),
            persisted_ev("u2", "user", "Old Q2"),
            persisted_ev("a2", "agent", "Old A2"),
        ],
        false,
    );
    assert_eq!(merged_unanchored.len(), 2);
    assert_eq!(merged_unanchored[0].body, "Newest question 99");
    assert_eq!(merged_unanchored[1].body, "Newest answer 99");
}

fn persisted_tool_ev(key: &str, tool_id: &str, title: &str, status: &str) -> PersistedSessionEvent {
    PersistedSessionEvent {
        item_key: key.to_owned(),
        kind: "tool".to_owned(),
        tool_call_id: Some(tool_id.to_owned()),
        title: Some(title.to_owned()),
        tool_kind: None,
        status: Some(status.to_owned()),
        thought: String::new(),
        body: String::new(),
        raw_json: None,
        updated_at: 1,
    }
}

fn snap_tool_item(tool_id: &str, title: &str, status: &str) -> SnapshotItem {
    SnapshotItem {
        id: format!("t-{tool_id}"),
        kind: "tool".to_owned(),
        thought: String::new(),
        body: String::new(),
        tool_call_id: Some(tool_id.to_owned()),
        title: Some(title.to_owned()),
        tool_kind: None,
        status: Some(status.to_owned()),
        detail: None,
        raw_json: None,
        ui_card: None,
        attachments: Vec::new(),
    }
}

fn assert_compacted_image_prompt(raw: &str) {
    let compacted = IndexEvent::from_inbound_line(raw).expect("image prompt kept");
    let IndexEvent::InboundPrompt {
        session_id,
        body,
        raw_json,
    } = compacted
    else {
        panic!("expected InboundPrompt");
    };
    assert_eq!(session_id, "s-img");
    assert_eq!(body, "[Image attached]");
    assert!(raw_json.as_deref().is_some_and(|r| r.contains("\"image\"")));
}

#[tokio::test]
async fn indexer_single_fifo_preserves_order_barrier_and_compacts_large_inbound_under_saturation() {
    // 1. Pre-filter drops non-indexable RPCs and compacts huge base64 image prompts.
    assert!(
        IndexEvent::from_inbound_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/list","params":{}}"#
        )
        .is_none()
    );
    let huge_base64 = "A".repeat(17 * 1024 * 1024);
    let huge_img_prompt = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/prompt",
        "params": {
            "sessionId": "s-img",
            "prompt": [{"type": "image", "data": huge_base64, "mimeType": "image/png"}]
        }
    })
    .to_string();
    assert_compacted_image_prompt(&huge_img_prompt);

    // 2. Huge 17 MiB raw Inbound image prompt must NOT blow the 16 MiB byte budget or drop
    // immediately following non-critical outbound chunks (even with zero yield in between).
    let dir = temp_db_path("fifo-sat");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(64);
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, None);

    indexer.send(IndexEvent::Inbound(huge_img_prompt));
    indexer.send(chunk_update_event(
        "s-img",
        "agent_message_chunk",
        "Saw your screenshot",
    ));
    indexer.flush().await;

    let img_events = db.list_session_events("s-img", 50).await.expect("list img");
    assert!(
        img_events.iter().any(|e| e.body == "[Image attached]"),
        "compacted image prompt must be persisted"
    );
    assert!(
        img_events
            .iter()
            .any(|e| e.body.contains("Saw your screenshot")),
        "outbound chunk after large base64 prompt must not be dropped"
    );

    // 3. Under queue saturation (>4096 streaming chunks), Turn 1's completion is enqueued while
    // saturated; after a batch drains and slots reopen for Turn 2's prompt + active tool + Barrier,
    // strict FIFO guarantees Turn 1 completes BEFORE Turn 2's prompt/tool and Barrier.
    for i in 0..4096 {
        indexer.send(chunk_update_event(
            "s-noise",
            "agent_message_chunk",
            &format!("n{i} "),
        ));
    }
    // Enqueued at capacity (in old dual-channel code this spilled to ctrl_tx).
    indexer.send(IndexEvent::Outbound {
        line: json!({"jsonrpc": "2.0", "id": "p-t1", "result": {"stopReason": "end_turn"}})
            .to_string(),
        finished_session_id: Some("s-fifo".to_owned()),
        is_loading: false,
    });
    // Allow at least one drain batch so slots reopen while Turn 1's completion is still queued.
    tokio::time::sleep(Duration::from_millis(5)).await;
    indexer.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0", "id": "p-t2", "method": "session/prompt",
            "params": {"sessionId": "s-fifo", "prompt": [{"type": "text", "text": "Turn 2 prompt"}]}
        })
        .to_string(),
    ));
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-fifo",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-turn2",
                    "title": "cargo check",
                    "status": "in_progress"
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.flush().await;

    let fifo_events = db.list_session_events("s-fifo", 50).await.expect("list");
    assert_eq!(
        fifo_events.len(),
        2,
        "Turn 2 prompt + tool must both be persisted"
    );
    assert_eq!(fifo_events[0].body, "Turn 2 prompt");
    assert_eq!(
        fifo_events[1].status.as_deref(),
        Some("in_progress"),
        "Turn 1 completion must NOT run out-of-order after Turn 2's active tool"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reconcile_anchors_context_over_tail_windowed_tail_tiebreak_and_preserves_unmatched_tools() {
    // Scenario A: has_context + tool_matches MUST outrank bare is_tail on repeated "Done." replies.
    let mut persisted = vec![
        persisted_ev("u0", "user", "Turn 1"),
        persisted_ev("a0", "agent", "Done."),
    ];
    let mut replayed = vec![
        snap_item("r-u0", "user", "Turn 1"),
        snap_item("r-a0", "agent", "Done."),
    ];
    for i in 1..20 {
        let u = format!("Turn {i}");
        let tc = format!("tc-{i}");
        let a = format!("Reply {i}");
        persisted.push(persisted_ev(&format!("u{i}"), "user", &u));
        persisted.push(persisted_tool_ev(&format!("t{i}"), &tc, "run", "completed"));
        persisted.push(persisted_ev(&format!("a{i}"), "agent", &a));
        replayed.push(snap_item(&format!("r-u{i}"), "user", &u));
        replayed.push(snap_tool_item(&tc, "run", "completed"));
        replayed.push(snap_item(&format!("r-a{i}"), "agent", &a));
    }
    // Turn 20: matching tool tc-20, followed by replayed "Done." absent in persisted.
    persisted.push(persisted_ev("u20", "user", "Turn 20"));
    persisted.push(persisted_tool_ev(
        "t20",
        "tc-20",
        "final_check",
        "completed",
    ));
    replayed.push(snap_item("r-u20", "user", "Turn 20"));
    replayed.push(snap_tool_item("tc-20", "final_check", "completed"));
    replayed.push(snap_item("r-a20", "agent", "Done."));

    let merged_a = reconcile_timeline_items(&replayed, &persisted, false);
    assert_eq!(
        merged_a.len(),
        replayed.len(),
        "must anchor on Turn 20 context/tool instead of Turn 1's bare 'Done.' tail"
    );

    // Scenario B: windowed replay [User("continue"), Agent("Done.")] against 20-turn persisted
    // history where that pair appeared at Turn 2 AND Turn 20 + 1 new trailing persisted item.
    let mut persisted_b = vec![
        persisted_ev("u0", "user", "Start project"),
        persisted_ev("a0", "agent", "Initialized"),
        persisted_ev("u1", "user", "continue"),
        persisted_ev("a1", "agent", "Done."),
    ];
    for i in 2..20 {
        persisted_b.push(persisted_ev(&format!("u{i}"), "user", &format!("Step {i}")));
        persisted_b.push(persisted_ev(&format!("a{i}"), "agent", &format!("Ok {i}")));
    }
    persisted_b.push(persisted_ev("u20", "user", "continue"));
    persisted_b.push(persisted_ev("a20", "agent", "Done."));
    persisted_b.push(persisted_ev("u21", "user", "Follow-up after window"));

    let windowed = vec![
        snap_item("w-u", "user", "continue"),
        snap_item("w-a", "agent", "Done."),
    ];
    let merged_b = reconcile_timeline_items(&windowed, &persisted_b, false);
    assert_eq!(
        merged_b.len(),
        3,
        "windowed replay must anchor at latest tail-aligned match (Turn 20), not Turn 2"
    );
    assert_eq!(merged_b[2].body, "Follow-up after window");

    // Scenario C (SEC-04): non-tail anchor followed by distinct tool calls or distinct user prompts
    // must NOT silently skip unmatched persisted items of the same kind.
    let merged_tools = reconcile_timeline_items(
        &[
            snap_item("ru1", "user", "Run checks"),
            snap_tool_item("tc-1", "fmt", "completed"),
            snap_tool_item("tc-2", "clippy", "completed"),
        ],
        &[
            persisted_ev("u1", "user", "Run checks"),
            persisted_tool_ev("t1", "tc-1", "fmt", "completed"),
            persisted_tool_ev("t3", "tc-3", "test", "completed"),
        ],
        false,
    );
    let tool_ids: Vec<&str> = merged_tools
        .iter()
        .filter_map(|i| i.tool_call_id.as_deref())
        .collect();
    assert_eq!(tool_ids, vec!["tc-1", "tc-2", "tc-3"]);

    let merged_users = reconcile_timeline_items(
        &[
            snap_item("ru1", "user", "First"),
            snap_tool_item("tc-1", "fmt", "completed"),
            snap_item("ru2", "user", "Prompt A"),
        ],
        &[
            persisted_ev("u1", "user", "First"),
            persisted_tool_ev("t1", "tc-1", "fmt", "completed"),
            persisted_ev("u2", "user", "Prompt B"),
        ],
        false,
    );
    assert!(merged_users.iter().any(|i| i.body == "Prompt A"));
    assert!(merged_users.iter().any(|i| i.body == "Prompt B"));
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_turn_without_stop_reason_finalizes_and_wakes_queue_on_drop() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-guard","update":{"sessionUpdate":"tool_call","toolCallId":"tc-g1","title":"cargo test","status":"in_progress"}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-guard","update":{"sessionUpdate":"plan","entries":[{"content":"Verify build","status":"in_progress"}]}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-guard","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Guarded reply without stopReason"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":"rs-prompt-g-1","result":{}}'
      ;;
  esac
done
"#;
    let dir = temp_db_path("guard-nostop");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(32);
    let wake = Arc::new(Notify::new());
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, Some(Arc::clone(&wake)));

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    agent.attach_indexer(indexer.clone());

    let guard = agent.begin_transition("s-guard", false);
    let resp = agent
        .call_internal_rpc(
            "rs-prompt-g-1",
            json!({
                "jsonrpc": "2.0",
                "id": "rs-prompt-g-1",
                "method": "session/prompt",
                "params": {"sessionId": "s-guard", "prompt": [{"type": "text", "text": "Run"}]}
            })
            .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("prompt response");
    assert_eq!(resp["id"], "rs-prompt-g-1");

    // Guard is still held; dropping it must emit TurnFinished("end_turn") even though result omitted stopReason.
    let notified = wake.notified();
    drop(guard);
    tokio::time::timeout(Duration::from_secs(3), notified)
        .await
        .expect("prompt queue wake must fire on guarded turn without stopReason");
    indexer.flush().await;

    let events = db.list_session_events("s-guard", 50).await.expect("events");
    let tool = events
        .iter()
        .find(|e| e.tool_call_id.as_deref() == Some("tc-g1"))
        .expect("tool event");
    assert_eq!(tool.status.as_deref(), Some("completed"));
    let plan_raw = db
        .latest_plan_json("s-guard")
        .await
        .expect("plan")
        .expect("plan json");
    assert!(plan_raw.contains("\"completed\""));
    let hits = db.search("Guarded reply", 10).await.expect("fts search");
    assert_eq!(hits.len(), 1);
    let notif = phone_rx.try_recv().expect("turn_finished broadcast");
    assert!(notif.contains("\"turn_finished\"") && notif.contains("\"end_turn\""));

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn session_catalog_fanout_uses_lossless_rpc_under_heavy_broadcast_burst() {
    let dir = temp_db_path("qwen-fanout-lag");
    let ws1 = dir.join("ws1");
    let ws2 = dir.join("ws2");
    std::fs::create_dir_all(&ws1).expect("ws1");
    std::fs::create_dir_all(&ws2).expect("ws2");
    let ws2_str = std::fs::canonicalize(&ws2)
        .expect("canon ws2")
        .to_string_lossy()
        .into_owned();

    let script = format!(
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1,"agentInfo":{{"name":"qwen-code-mock"}}}}}}\n' "$id"
      ;;
    *'"session/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      i=0
      while [ "$i" -lt 4500 ]; do
        printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-burst","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"x"}}}}}}}}\n'
        i=$((i + 1))
      done
      case "$line" in
        *"{ws2_str}"*)
          printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessions":[{{"sessionId":"s-ws2","title":"WS2 Session","cwd":"{ws2_str}"}}]}}}}\n' "$id"
          ;;
        *)
          printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessions":[{{"sessionId":"s-ws1","title":"WS1 Session"}}]}}}}\n' "$id"
          ;;
      esac
      ;;
  esac
done
"#
    );

    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    // Seed ws2 as a known workspace hint so plan_session_list_fanout triggers!
    db.upsert_meta("s-hint", None, None, Some("Hint"), Some(&ws2_str))
        .await
        .expect("seed meta");

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script],
        Some(ws1.clone()),
    );
    let app = build_router_with_db(
        AppState {
            registry: AgentRegistry::single("qwen", "Qwen", agent.clone()),
            token: None,
            connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/sessions?agent=qwen")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("catalog response");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    let sessions = json["sessions"].as_array().expect("sessions array");
    let ids: Vec<&str> = sessions
        .iter()
        .filter_map(|s| s["session_id"].as_str())
        .collect();
    assert!(
        ids.contains(&"s-ws1") && ids.contains(&"s-ws2"),
        "fanned-out per-cwd catalog must return all workspace sessions despite broadcast lag: {ids:?}"
    );

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
async fn get_ok_json(app: axum::Router, uri: &str) -> Value {
    let resp = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn cross_agent_active_turn_does_not_bleed_into_other_agent_snapshot_catalog_or_history() {
    let mock_script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"session/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"sessions":[{"sessionId":"shared-sid","title":"Shared"}]}}\n' "$id"
      ;;
  esac
done
"#;
    let dir = temp_db_path("cross-agent-turn");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    db.upsert_tool_event(
        "shared-sid",
        "tc-shared",
        Some("build"),
        None,
        Some("in_progress"),
        None,
        None,
    )
    .await
    .expect("tool");
    db.upsert_plan_event(
        "shared-sid",
        r#"{"entries":[{"content":"Step 1","status":"in_progress"}]}"#,
    )
    .await
    .expect("plan");

    let spec = |id: &str, label: &str| AgentSpec {
        id: id.to_owned(),
        label: label.to_owned(),
        command: "sh".to_owned(),
        args: vec!["-c".to_owned(), mock_script.to_owned()],
        cwd: None,
    };
    let registry = AgentRegistry::from_specs(
        vec![spec("agent_a", "Agent A"), spec("agent_b", "Agent B")],
        false,
        None,
    );
    let agent_a = registry.get_or_spawn("agent_a").expect("agent_a");
    let agent_b = registry.get_or_spawn("agent_b").expect("agent_b");
    let _guard_a = agent_a.begin_transition("shared-sid", false);

    let app = build_router_with_db(
        AppState {
            registry,
            token: None,
            connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );

    // Snapshot for idle agent_b must NOT see agent_a's active_turn and MUST settle stale tool/plan.
    let body_b = get_ok_json(
        app.clone(),
        "/api/sessions/shared-sid/snapshot?agent=agent_b",
    )
    .await;
    assert_eq!(body_b["agent_id"], "agent_b");
    assert!(body_b["active_turn"].is_null());
    assert_eq!(body_b["items"][0]["status"], "cancelled");
    assert_eq!(body_b["plan"][0]["status"], "completed");

    // Snapshot for active agent_a MUST see agent_a's active_turn and keep tool/plan in_progress.
    let body_a = get_ok_json(
        app.clone(),
        "/api/sessions/shared-sid/snapshot?agent=agent_a",
    )
    .await;
    assert_eq!(body_a["active_turn"]["agent_id"], "agent_a");
    assert_eq!(body_a["items"][0]["status"], "in_progress");
    assert_eq!(body_a["plan"][0]["status"], "in_progress");

    // Catalog for agent_b must NOT attach agent_a's active_turn to agent_b's session row.
    let cat_json = get_ok_json(app.clone(), "/api/sessions?agent=agent_b").await;
    assert_eq!(cat_json["sessions"][0]["session_id"], "shared-sid");
    assert!(cat_json["sessions"][0]["active_turn"].is_null());
    assert!(
        cat_json["active_turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["agent_id"] == "agent_a"),
        "top-level cross-agent active_turns list must still include agent_a"
    );

    // History filtered by ?agent=agent_b must NOT show agent_a's active_turn.
    let hist_json = get_ok_json(app, "/api/sessions/shared-sid/history?agent=agent_b").await;
    assert!(hist_json["active_turn"].is_null());

    agent_a.shutdown();
    agent_b.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn live_prompt_clears_hung_session_load_tracker_so_updates_are_not_blackholed() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"session/load"'*)
      # Intentionally hang: never respond to session/load!
      ;;
    *'"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-hung","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Live reply after hung load"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":"p-live-1","result":{"stopReason":"end_turn"}}'
      ;;
  esac
done
"#;
    let dir = temp_db_path("hung-load-clear");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(16);
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, None);

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    agent.attach_indexer(indexer.clone());

    // Send a hung session/load that never replies.
    agent
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "rs-open-load-hung",
                "method": "session/load",
                "params": {"sessionId": "s-hung", "cwd": "."}
            })
            .to_string(),
        )
        .await
        .expect("send hung load");
    assert!(agent.is_loading_session("s-hung"));
    assert!(agent.has_active_load("s-hung"));

    // Wait until the silent load exceeds STALE_LOAD_IDLE_THRESHOLD (no longer active).
    let stale_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while agent.has_active_load("s-hung") {
        assert!(
            tokio::time::Instant::now() < stale_deadline,
            "hung session/load never became stale"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Now send a live session/prompt; SessionLoadTracker must clear the stale hung entry so live
    // updates are NOT tagged is_loading=true and are both broadcast live and indexed into SQLite.
    let mut rx = agent.subscribe();
    let resp = agent
        .call_internal_rpc(
            "p-live-1",
            json!({
                "jsonrpc": "2.0",
                "id": "p-live-1",
                "method": "session/prompt",
                "params": {"sessionId": "s-hung", "prompt": [{"type": "text", "text": "Hello live"}]}
            })
            .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("live prompt reply");
    assert_eq!(resp["id"], "p-live-1");
    assert!(!agent.is_loading_session("s-hung"));

    let mut saw_live_update = false;
    while let Ok(frame) = rx.try_recv() {
        if frame.line.contains("Live reply after hung load") {
            assert!(
                !frame.is_loading && frame.loading_session_id.is_none(),
                "live update after prompt must not be tagged is_loading"
            );
            assert!(
                frame.seq.is_some(),
                "live update must be recorded in replay_ring"
            );
            saw_live_update = true;
        }
    }
    assert!(saw_live_update, "expected live session/update frame");

    indexer.flush().await;
    let events = db.list_session_events("s-hung", 50).await.expect("events");
    assert!(
        events
            .iter()
            .any(|e| e.body.contains("Live reply after hung load")),
        "live reply must be persisted into SQLite"
    );

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn checklist_tool_does_not_split_sqlite_agent_rows_or_emit_phantom_tool() {
    let dir = temp_db_path("checklist-coalesce");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(16);
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, None);

    indexer.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "session/prompt",
            "params": {"sessionId": "s-cl", "prompt": [{"type": "text", "text": "Implement X"}]}
        })
        .to_string(),
    ));
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s-cl", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Planning the work now. "}}}
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s-cl", "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-todo",
                "title": "TodoWrite",
                "status": "in_progress",
                "rawInput": {"todos": [{"content": "Do X", "status": "in_progress"}]}
            }}
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    // Title-less completion frame for the same hidden checklist tool must also be skipped.
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s-cl", "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-todo",
                "status": "completed"
            }}
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s-cl", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "All steps done."}}}
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.send(IndexEvent::TurnFinished {
        session_id: "s-cl".to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: false,
    });
    indexer.flush().await;

    let events = db.list_session_events("s-cl", 50).await.expect("events");
    let non_plan: Vec<_> = events.iter().filter(|e| e.kind != "plan").collect();
    assert_eq!(non_plan.len(), 2, "expected [user, single coalesced agent]");
    assert_eq!(non_plan[0].kind, "user");
    assert_eq!(non_plan[1].kind, "agent");
    assert_eq!(non_plan[1].body, "Planning the work now. All steps done.");
    assert!(
        !events.iter().any(|e| e.kind == "tool"),
        "hidden checklist tool must not insert a tool row"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn db_enforces_memory_and_schedule_field_and_row_bounds() {
    use redstart_server::db::UpsertScheduledTask;

    let db = ServerDb::open_in_memory().await.expect("in-memory db");

    // Memory field validation & tag sanitization.
    assert!(db.upsert_memory("global", "", "body", &[]).await.is_err());
    assert!(
        db.upsert_memory(&"s".repeat(513), "k", "body", &[])
            .await
            .is_err()
    );
    assert!(
        db.upsert_memory("global", &"k".repeat(257), "body", &[])
            .await
            .is_err()
    );
    let saved = db
        .upsert_memory(
            "global",
            "bounded-tags",
            "hello",
            &[format!("a,b,{}", "t".repeat(100))],
        )
        .await
        .expect("valid memory");
    assert_eq!(saved.tags.len(), 1);
    assert!(!saved.tags[0].contains(','));
    assert!(saved.tags[0].len() <= 64);

    // Schedule field validation & 200-row cap.
    let base_sched = |id: String| UpsertScheduledTask {
        id,
        name: "Check".to_owned(),
        prompt: "Run checks".to_owned(),
        cron_expr: "0 8 * * *".to_owned(),
        agent_id: Some("agy".to_owned()),
        cwd: ".".to_owned(),
        reuse_session: false,
        enabled: true,
        next_run_at: None,
    };
    let mut bad = base_sched("s-bad".to_owned());
    bad.prompt = "p".repeat(64 * 1024 + 1);
    assert!(db.upsert_scheduled_task(&bad).await.is_err());

    let mut bad_id = base_sched("i".repeat(129));
    bad_id.prompt = "ok".to_owned();
    assert!(db.upsert_scheduled_task(&bad_id).await.is_err());

    for i in 0..200 {
        db.upsert_scheduled_task(&base_sched(format!("sched-{i}")))
            .await
            .expect("within 200 cap");
    }
    // Updating an existing schedule at capacity succeeds.
    db.upsert_scheduled_task(&base_sched("sched-0".to_owned()))
        .await
        .expect("update existing at capacity");
    // Inserting a 201st distinct schedule is rejected.
    assert!(
        db.upsert_scheduled_task(&base_sched("sched-overflow".to_owned()))
            .await
            .is_err()
    );
    assert_eq!(db.list_scheduled_tasks().await.expect("list").len(), 200);
}

#[cfg(unix)]
#[tokio::test]
async fn open_session_discards_stale_replayed_plan_when_persisted_has_newer_turn() {
    use redstart_server::plan_store::{CanonicalPlanStep, reconcile_plan_steps};

    // Unit check: different plans prefer persisted even when replayed has more resolved steps.
    let old_plan = vec![
        CanonicalPlanStep {
            content: "Old 1".to_owned(),
            status: "completed".to_owned(),
        },
        CanonicalPlanStep {
            content: "Old 2".to_owned(),
            status: "completed".to_owned(),
        },
    ];
    let new_plan = vec![CanonicalPlanStep {
        content: "New 1".to_owned(),
        status: "in_progress".to_owned(),
    }];
    let reconciled = reconcile_plan_steps(&old_plan, &new_plan, true);
    assert_eq!(reconciled, new_plan);

    // End-to-end `/open`: agent replays Turn 1 (with 2-step completed plan) while SQLite already
    // has Turn 2 with no plan — Turn 1's stale plan MUST NOT resurrect on Turn 2.
    let script = r#"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1,"agentInfo":{"name":"mock","version":"1"}}}\n' "$id"
      ;;
    *'"session/load"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-plan-turn","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Turn 1"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-plan-turn","update":{"sessionUpdate":"plan","steps":[{"title":"Old 1","status":"completed"},{"title":"Old 2","status":"completed"}]}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-plan-turn","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Turn 1 done"}}}}'
      printf '{"jsonrpc":"2.0","id":"%s","result":{}}\n' "$id"
      ;;
  esac
done
"#;
    let dir = temp_db_path("stale-replayed-plan");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    db.insert_session_message("s-plan-turn", "user", "", "Turn 1")
        .await
        .expect("u1");
    db.insert_session_message("s-plan-turn", "agent", "", "Turn 1 done")
        .await
        .expect("a1");
    db.insert_session_message("s-plan-turn", "user", "", "Turn 2 follow-up")
        .await
        .expect("u2");

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    let app = mock_app(agent.clone(), db);

    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/s-plan-turn/open")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("open resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 1024).await.expect("body");
    let json_val: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json_val["items"].as_array().unwrap().len(), 3);
    assert!(
        json_val["plan"].as_array().unwrap().is_empty(),
        "stale Turn 1 replayed plan must not resurrect after Turn 2"
    );

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn streaming_session_load_stays_suppressed_when_prompt_enqueued_mid_replay() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"session/load"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-mid","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"HISTORICAL_FRAME_1"}}}}'
      sleep 0.25
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-mid","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"HISTORICAL_FRAME_2"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":"rs-open-load-mid","result":{}}'
      ;;
    *'"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-mid","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"LIVE_REPLY_AFTER_LOAD"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":"p-mid-1","result":{"stopReason":"end_turn"}}'
      ;;
  esac
done
"#;
    let dir = temp_db_path("mid-replay-prompt");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(16);
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, None);

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    agent.attach_indexer(indexer.clone());
    let mut rx = agent.subscribe();

    agent
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "rs-open-load-mid",
                "method": "session/load",
                "params": {"sessionId": "s-mid", "cwd": "."}
            })
            .to_string(),
        )
        .await
        .expect("send load");

    // Wait for HISTORICAL_FRAME_1 so SessionLoadTracker records active replay activity.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut saw_frame_1 = false;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            && frame.line.contains("HISTORICAL_FRAME_1")
        {
            assert!(frame.is_loading);
            saw_frame_1 = true;
            break;
        }
    }
    assert!(saw_frame_1, "expected HISTORICAL_FRAME_1");

    // Enqueue a live prompt while HISTORICAL_FRAME_2 is still pending on stdout.
    let resp = agent
        .call_internal_rpc(
            "p-mid-1",
            json!({
                "jsonrpc": "2.0",
                "id": "p-mid-1",
                "method": "session/prompt",
                "params": {"sessionId": "s-mid", "prompt": [{"type": "text", "text": "Follow up"}]}
            })
            .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("prompt reply");
    assert_eq!(resp["id"], "p-mid-1");

    let mut saw_frame_2 = false;
    let mut saw_live = false;
    while let Ok(frame) = rx.try_recv() {
        if frame.line.contains("HISTORICAL_FRAME_2") {
            assert!(
                frame.is_loading && frame.loading_session_id.as_deref() == Some("s-mid"),
                "remaining historical replay frame must stay suppressed"
            );
            saw_frame_2 = true;
        } else if frame.line.contains("LIVE_REPLY_AFTER_LOAD") {
            assert!(!frame.is_loading && frame.loading_session_id.is_none());
            saw_live = true;
        }
    }
    assert!(saw_frame_2 && saw_live);

    indexer.flush().await;
    let events = db.list_session_events("s-mid", 50).await.expect("events");
    assert!(
        !events.iter().any(|e| e.body.contains("HISTORICAL_FRAME")),
        "historical replay frames must never be persisted into SQLite"
    );
    assert!(
        events
            .iter()
            .any(|e| e.body.contains("LIVE_REPLY_AFTER_LOAD")),
        "live reply after session/load completion must be persisted"
    );

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn snapshot_after_unguarded_turn_completion_never_falsely_cancels_completed_tool() {
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-hb","update":{"sessionUpdate":"tool_call","toolCallId":"tc-hb","title":"cargo test","status":"in_progress"}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":"p-hb-1","result":{"stopReason":"end_turn"}}'
      ;;
  esac
done
"#;
    let dir = temp_db_path("turn-finish-happens-before");
    let db = ServerDb::open(&dir.join("state.db"))
        .await
        .expect("open db");
    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), script.to_owned()],
        None,
    );
    let app = mock_app(agent.clone(), db);

    let resp = agent
        .call_internal_rpc(
            "p-hb-1",
            json!({
                "jsonrpc": "2.0",
                "id": "p-hb-1",
                "method": "session/prompt",
                "params": {"sessionId": "s-hb", "prompt": [{"type": "text", "text": "Run tests"}]}
            })
            .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("prompt reply");
    assert_eq!(resp["id"], "p-hb-1");
    assert!(!agent.has_active_turn("s-hb"));

    // Immediate snapshot must see the tool finalized as "completed", never "cancelled".
    let snap = get_ok_json(app, "/api/sessions/s-hb/snapshot").await;
    let tool = snap["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "tool")
        .expect("tool item");
    assert_eq!(tool["status"], "completed");

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
