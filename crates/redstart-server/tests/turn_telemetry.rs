use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use redstart_server::db::ServerDb;
use redstart_server::indexer::{IndexEvent, spawn_indexer};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::turn_telemetry_store::list_session_turn_telemetry;
use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast};
use tower::ServiceExt;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "redstart-telemetry-test-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn test_router(db: ServerDb, token: &str) -> Router {
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let state = AppState {
        registry,
        token: Some(Arc::new(token.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    build_router_with_db(state, db)
}

fn outbound(line: &Value, finished_session_id: Option<&str>) -> IndexEvent {
    IndexEvent::Outbound {
        line: line.to_string(),
        finished_session_id: finished_session_id.map(str::to_owned),
        is_loading: false,
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn indexer_captures_exact_and_estimated_turn_telemetry_and_serves_authenticated_api() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("telemetry.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (tx, mut rx) = broadcast::channel(32);
    let indexer = spawn_indexer(Arc::clone(&db_cell), tx);

    let sid = "sess-telem-1";
    indexer.send(IndexEvent::SessionAgent {
        session_id: sid.to_owned(),
        agent_id: "claude".to_owned(),
    });
    indexer.send(IndexEvent::InboundPrompt {
        session_id: sid.to_owned(),
        body: "Analyze throughput".to_owned(),
        raw_json: None,
    });
    tokio::time::sleep(Duration::from_millis(60)).await;

    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": { "type": "text", "text": "Checking kernel timings and buffers carefully." }
                }
            }
        }),
        None,
    ));
    tokio::time::sleep(Duration::from_millis(60)).await;

    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-1",
                    "title": "Run benchmark",
                    "status": "in_progress"
                }
            }
        }),
        None,
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;
    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-1",
                    "status": "completed"
                }
            }
        }),
        None,
    ));

    for chunk in [
        "Throughput improved significantly after eliminating innerHTML resets across inline spans. ",
        "Decode speed now tracks active generation separately from tool execution latency.",
    ] {
        indexer.send(outbound(
            &json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": chunk }
                    }
                }
            }),
            None,
        ));
        tokio::time::sleep(Duration::from_millis(55)).await;
    }

    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "stopReason": "end_turn",
                "modelId": "claude-sonnet-4",
                "usage": {
                    "inputTokens": 2000,
                    "outputTokens": 120,
                    "thoughtTokens": 40,
                    "cachedReadTokens": 1500,
                    "cachedWriteTokens": 100,
                    "cost": { "amount": 0.0125, "currency": "USD" }
                }
            }
        }),
        Some(sid),
    ));
    indexer.flush().await;

    // Turn 2: no ACP usage reported -> falls back to estimated tokens.
    indexer.send(IndexEvent::InboundPrompt {
        session_id: sid.to_owned(),
        body: "Short follow-up".to_owned(),
        raw_json: None,
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Estimated fallback reply with enough words to compute tokens." }
                }
            }
        }),
        None,
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;
    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": { "stopReason": "end_turn" }
        }),
        Some(sid),
    ));
    indexer.flush().await;

    let mut saw_broadcast = false;
    while let Ok(frame) = rx.try_recv() {
        if frame.contains("\"action\":\"turn_telemetry\"") && frame.contains("claude-sonnet-4") {
            saw_broadcast = true;
        }
    }
    assert!(
        saw_broadcast,
        "expected turn_telemetry phone_action broadcast"
    );

    let stored = list_session_turn_telemetry(db.pool(), sid, 20)
        .await
        .expect("list");
    assert_eq!(stored.len(), 2);
    let t1 = &stored[0];
    assert_eq!(t1.turn_index, 1);
    assert!(!t1.is_estimated);
    assert_eq!(t1.agent_id.as_deref(), Some("claude"));
    assert_eq!(t1.model_id.as_deref(), Some("claude-sonnet-4"));
    assert_eq!(t1.input_tokens, Some(2000));
    assert_eq!(t1.output_tokens, 120);
    assert_eq!(t1.thought_tokens, 40);
    assert_eq!(t1.cached_read_tokens, Some(1500));
    assert_eq!(t1.tool_count, 1);
    assert!(t1.ttft_ms.is_some());
    assert!(t1.active_tps_x10.is_some());
    assert!(t1.sparkline_tps_x10.len() >= 2);

    let t2 = &stored[1];
    assert_eq!(t2.turn_index, 2);
    assert!(t2.is_estimated);
    assert!(t2.output_tokens >= 10);

    let app = test_router(db, "telem-secret");
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/sessions/{sid}/telemetry"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/sessions/{sid}/telemetry"))
                .header(header::AUTHORIZATION, "Bearer telem-secret")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(ok.into_body(), 64 * 1024)
        .await
        .expect("bytes");
    let parsed: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(parsed["session_id"], sid);
    assert_eq!(parsed["turns"].as_array().map(Vec::len), Some(2));
    assert_eq!(parsed["turns"][0]["output_tokens"], 120);
}

#[tokio::test]
async fn telemetry_skips_tool_only_orphans_and_persists_cancelled_partial_turns() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("telemetry-align.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (tx, _rx) = broadcast::channel(32);
    let indexer = spawn_indexer(Arc::clone(&db_cell), tx);
    let sid = "sess-align-1";

    // Turn 1: tool-only turn with no visible agent text -> must NOT create an orphan row.
    indexer.send(IndexEvent::InboundPrompt {
        session_id: sid.to_owned(),
        body: "Run silent check".to_owned(),
        raw_json: None,
    });
    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-only",
                    "title": "Check",
                    "status": "completed"
                }
            }
        }),
        None,
    ));
    indexer.send(IndexEvent::TurnFinished {
        session_id: sid.to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: false,
    });

    // Turn 2: cancelled after emitting partial visible text -> MUST persist cancelled row.
    indexer.send(IndexEvent::InboundPrompt {
        session_id: sid.to_owned(),
        body: "Start long reply".to_owned(),
        raw_json: None,
    });
    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Partial answer before stop." }
                }
            }
        }),
        None,
    ));
    indexer.send(IndexEvent::InboundCancel {
        session_id: sid.to_owned(),
    });
    indexer.send(IndexEvent::TurnFinished {
        session_id: sid.to_owned(),
        stop_reason: "cancelled".to_owned(),
        is_error: false,
        suppress_push: false,
    });

    // Turn 3: ChildExited after partial visible text -> MUST persist cancelled row.
    indexer.send(IndexEvent::InboundPrompt {
        session_id: sid.to_owned(),
        body: "Crash mid-reply".to_owned(),
        raw_json: None,
    });
    indexer.send(outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Partial answer before crash." }
                }
            }
        }),
        None,
    ));
    indexer.send(IndexEvent::ChildExited(vec![sid.to_owned()]));
    indexer.flush().await;

    let rows = list_session_turn_telemetry(db.pool(), sid, 20)
        .await
        .expect("list");
    assert_eq!(
        rows.len(),
        2,
        "tool-only turn must be skipped while both cancelled partial-text turns persist"
    );
    assert_eq!(rows[0].stop_reason.as_deref(), Some("cancelled"));
    assert_eq!(rows[1].stop_reason.as_deref(), Some("cancelled"));
    assert_eq!(rows[0].turn_index, 1);
    assert_eq!(rows[1].turn_index, 2);
}

fn chunk_ev(sid: &str, update_kind: &str, text: &str) -> IndexEvent {
    outbound(
        &json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": update_kind,
                    "content": { "type": "text", "text": text }
                }
            }
        }),
        None,
    )
}

fn prompt_ev(sid: &str, body: &str) -> IndexEvent {
    IndexEvent::InboundPrompt {
        session_id: sid.to_owned(),
        body: body.to_owned(),
        raw_json: None,
    }
}

fn finish_ev(sid: &str, stop_reason: &str) -> IndexEvent {
    IndexEvent::TurnFinished {
        session_id: sid.to_owned(),
        stop_reason: stop_reason.to_owned(),
        is_error: false,
        suppress_push: false,
    }
}

#[tokio::test]
async fn mid_turn_steering_persists_partial_visible_turn_and_preserves_alignment() {
    let dir = TempDir::new().expect("tempdir");
    let db = ServerDb::open(&dir.path().join("telemetry-steer.db"))
        .await
        .expect("open db");
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let (tx, mut rx) = broadcast::channel(64);
    let indexer = spawn_indexer(Arc::clone(&db_cell), tx);
    let sid = "sess-steer-1";

    indexer.send(IndexEvent::SessionAgent {
        session_id: sid.to_owned(),
        agent_id: "claude".to_owned(),
    });

    // Turn 1: normal completion.
    indexer.send(prompt_ev(sid, "First question"));
    indexer.send(chunk_ev(
        sid,
        "agent_message_chunk",
        "First complete answer.",
    ));
    indexer.send(finish_ev(sid, "end_turn"));

    // Turn 2: emits partial visible reply, then user steers mid-turn via `_session/steering`
    // without a TurnFinished for the pre-steer segment.
    indexer.send(IndexEvent::SessionAgent {
        session_id: sid.to_owned(),
        agent_id: "claude".to_owned(),
    });
    indexer.send(prompt_ev(sid, "Second question"));
    indexer.send(chunk_ev(
        sid,
        "agent_message_chunk",
        "Partial answer before steer.",
    ));
    indexer.send(IndexEvent::Inbound(
        json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "_session/steering",
            "params": {
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "Change direction please" }]
            }
        })
        .to_string(),
    ));
    indexer.send(chunk_ev(
        sid,
        "agent_message_chunk",
        "Steered final answer.",
    ));
    indexer.send(finish_ev(sid, "end_turn"));

    // Turn 3: steered before any visible text (thinking only) -> must NOT persist an orphan row.
    indexer.send(prompt_ev(sid, "Third question"));
    indexer.send(chunk_ev(
        sid,
        "agent_thought_chunk",
        "Thinking before reply...",
    ));
    indexer.send(prompt_ev(sid, "Actually answer briefly"));
    indexer.send(chunk_ev(sid, "agent_message_chunk", "Brief final answer."));
    indexer.send(finish_ev(sid, "end_turn"));
    indexer.flush().await;

    let rows = list_session_turn_telemetry(db.pool(), sid, 20)
        .await
        .expect("list");
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].turn_index, 1);
    assert_eq!(rows[0].stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(rows[1].turn_index, 2);
    assert_eq!(rows[1].stop_reason.as_deref(), Some("steered"));
    assert_eq!(rows[1].agent_id.as_deref(), Some("claude"));
    assert_eq!(rows[2].turn_index, 3);
    assert_eq!(rows[2].stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(rows[2].agent_id.as_deref(), Some("claude"));
    assert_eq!(rows[3].turn_index, 4);
    assert_eq!(rows[3].stop_reason.as_deref(), Some("end_turn"));

    let events = db.list_session_events(sid, 100).await.expect("events");
    let mut visible_turns = 0usize;
    let mut had_agent_in_turn = false;
    for ev in &events {
        if ev.kind == "user" {
            if had_agent_in_turn {
                visible_turns += 1;
                had_agent_in_turn = false;
            }
        } else if ev.kind == "agent" && !ev.body.trim().is_empty() {
            had_agent_in_turn = true;
        }
    }
    if had_agent_in_turn {
        visible_turns += 1;
    }
    assert_eq!(visible_turns, rows.len());

    let mut saw_steered_broadcast = false;
    while let Ok(frame) = rx.try_recv() {
        if frame.contains("\"action\":\"turn_telemetry\"")
            && frame.contains("\"stop_reason\":\"steered\"")
        {
            saw_steered_broadcast = true;
        }
    }
    assert!(saw_steered_broadcast);
}
