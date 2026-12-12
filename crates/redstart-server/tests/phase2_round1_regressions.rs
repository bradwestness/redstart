//! Targeted regression tests for Phase 2 Round 1 turn-engine, prompt-queue,
//! interactive-tracker, indexer, and remote-tunnel fixes (P2-1 through P2-7).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{FleetPeerRecord, PeerSource};
use redstart_server::indexer::{IndexEvent, spawn_indexer_with_wake};
use redstart_server::prompt_queue::PromptQueueHandle;
use redstart_server::prompt_queue_store::{
    EnqueuePromptInput, enqueue_prompt, list_queued_prompts,
};
use redstart_server::registry::AgentRegistry;
use redstart_server::remote_agent_catalog::RemoteAgentSpec;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::{Notify, OnceCell, broadcast};
use tower::ServiceExt;

async fn wait_phone_action(
    rx: &mut broadcast::Receiver<String>,
    needle: &str,
    timeout: Duration,
) -> Vec<String> {
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(rem, rx.recv()).await {
            Ok(Ok(msg)) => {
                let matched = msg.contains(needle);
                seen.push(msg);
                if matched {
                    break;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            _ => break,
        }
    }
    seen
}

#[cfg(unix)]
#[tokio::test]
async fn p2_1_unavailable_agent_id_never_falls_back_to_default_agent() {
    let script = r#"
import json, sys
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1}}), flush=True)
    elif m == "session/prompt":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn","unexpectedDefault":True}}), flush=True)
"#;
    let default_agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), script.to_owned()],
        None,
    );
    assert!(
        default_agent
            .wait_until_running(Duration::from_secs(5))
            .await
    );
    let mut default_rx = default_agent.subscribe();

    let db = ServerDb::open_in_memory().await.expect("db");
    let registry = AgentRegistry::single("local-default", "Local Default", default_agent.clone());
    let app = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );

    let created = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-remote-only",
            agent_id: "remote-offline:codex",
            cwd: "/tmp",
            text: "Run on offline remote only",
            blocks_json: r#"[{"type":"text","text":"Run on offline remote only"}]"#,
            display_label: "Run on offline remote only",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");

    // 1. Explicit send-now must fail with 503 and preserve the prompt in SQLite without touching default_agent.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/queue/{}/send-now", created.id))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    // 2. Allow a drain tick; prompt must still be queued and never sent to default_agent.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let queued = list_queued_prompts(db.pool(), Some("s-remote-only"))
        .await
        .expect("list");
    assert_eq!(
        queued.len(),
        1,
        "prompt must remain queued when target agent is unavailable"
    );
    assert_eq!(queued[0].id, created.id);
    assert_eq!(
        queued[0].requeue_count, 0,
        "unavailable agent must not burn requeue_count"
    );
    assert!(
        default_rx.try_recv().is_err(),
        "default agent must never receive prompts targeting an unavailable explicit agent_id"
    );
    let meta = db.list_meta().await.expect("list_meta");
    assert!(
        !meta
            .iter()
            .any(|m| m.session_id == "s-remote-only"
                && m.agent_id.as_deref() == Some("local-default")),
        "session_meta.agent_id must not be corrupted to local-default"
    );

    default_agent.shutdown();
}

#[tokio::test]
async fn p2_4_indexer_clears_open_bg_tools_on_cancel_and_failed_turn_while_keeping_telemetry() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());
    let indexer = spawn_indexer_with_wake(Arc::clone(&db_cell), phone_tx, Some(Arc::clone(&wake)));

    // 1. Start a turn with a background tool, stream text, then send InboundCancel + cancelled TurnFinished.
    indexer.send(IndexEvent::InboundPrompt {
        session_id: "s-idx-bg".to_owned(),
        body: "Start workflow".to_owned(),
        raw_json: None,
    });
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-idx-bg",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "wf-cancel",
                    "name": "run_workflow",
                    "status": "in_progress"
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-idx-bg",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Working on it..." }
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.flush().await;

    // Drain earlier broadcasts.
    while phone_rx.try_recv().is_ok() {}

    // InboundCancel must clear open_bg_tools and emit active_turns_changed + notify wake,
    // without wiping in-flight turn telemetry!
    indexer.send(IndexEvent::InboundCancel {
        session_id: "s-idx-bg".to_owned(),
    });
    indexer.flush().await;
    let mut saw_active_turns_changed = false;
    while let Ok(msg) = phone_rx.try_recv() {
        if msg.contains("\"active_turns_changed\"") && msg.contains("\"s-idx-bg\"") {
            saw_active_turns_changed = true;
        }
    }
    assert!(
        saw_active_turns_changed,
        "InboundCancel with open bg tool must broadcast active_turns_changed"
    );

    // Partial terminal update omitting name/title after cancel must NOT trigger active_turns_changed.
    indexer.send(IndexEvent::Outbound {
        line: json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-idx-bg",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "wf-cancel",
                    "status": "completed"
                }
            }
        })
        .to_string(),
        finished_session_id: None,
        is_loading: false,
    });
    indexer.flush().await;
    while let Ok(msg) = phone_rx.try_recv() {
        assert!(
            !msg.contains("\"active_turns_changed\""),
            "cleared bg tool must not re-trigger active_turns_changed: {msg}"
        );
    }

    // Subsequent cancelled TurnFinished must still persist telemetry (proving InboundCancel didn't wipe it).
    indexer.send(IndexEvent::TurnFinished {
        session_id: "s-idx-bg".to_owned(),
        stop_reason: "cancelled".to_owned(),
        is_error: false,
        suppress_push: false,
    });
    indexer.flush().await;
    let telem = redstart_server::turn_telemetry_store::list_session_turn_telemetry(
        db.pool(),
        "s-idx-bg",
        10,
    )
    .await
    .expect("list telemetry");
    assert_eq!(telem.len(), 1, "cancelled turn telemetry must be preserved");
    assert_eq!(telem[0].stop_reason.as_deref(), Some("cancelled"));
}

#[tokio::test]
async fn p2_5_remote_tunnel_shutdown_resets_child_state_and_wakes_waiters() {
    // Bind and immediately drop a loopback TCP listener so connection fails quickly and enters backoff.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let closed_port = listener.local_addr().expect("addr").port();
    drop(listener);

    let peer = FleetPeerRecord {
        id: "peer-dead".to_owned(),
        name: "Dead Peer".to_owned(),
        web_url: format!("http://127.0.0.1:{closed_port}/ui"),
        ws_url: format!("ws://127.0.0.1:{closed_port}/acp"),
        host_id: Some("host-dead".to_owned()),
        tailnet_dns_name: None,
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 0,
        updated_at: 0,
        source: PeerSource::Manual,
        role: Some("host".to_owned()),
        tailscale_tags: Vec::new(),
    };
    let spec = RemoteAgentSpec {
        id: "remote-dead:mock".to_owned(),
        label: "Mock Remote".to_owned(),
        peer,
        remote_host_id: "host-dead".to_owned(),
        remote_host_name: "Dead Peer".to_owned(),
        remote_agent_id: "mock".to_owned(),
        self_host_id: "host-self".to_owned(),
        self_host_name: "Self".to_owned(),
        default_cwd: PathBuf::from("/tmp"),
    };
    let handle = AgentHandle::spawn_remote_tunnel(spec);
    let mut gen_rx = handle.child_generation();
    let start_gen = *gen_rx.borrow();

    // Register an in-flight internal RPC call with a long timeout (15s) that would hang if shutdown
    // skipped st.reset_child_state().
    let h2 = handle.clone();
    let rpc_task = tokio::spawn(async move {
        h2.call_internal_rpc(
            "rs-shutdown-test-1",
            r#"{"jsonrpc":"2.0","id":"rs-shutdown-test-1","method":"initialize","params":{}}"#
                .to_owned(),
            Duration::from_secs(15),
        )
        .await
    });

    // Wait briefly for the call to register in PendingRpcMap, then trigger shutdown.
    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.shutdown();

    // child_generation MUST bump and the pending RPC waiter MUST fail immediately instead of timing out.
    tokio::time::timeout(Duration::from_secs(3), gen_rx.wait_for(|g| *g != start_gen))
        .await
        .expect("child_generation must bump on remote tunnel shutdown")
        .expect("gen_rx open");

    let rpc_err = tokio::time::timeout(Duration::from_secs(3), rpc_task)
        .await
        .expect("call_internal_rpc must wake promptly on remote tunnel shutdown")
        .expect("join")
        .expect_err("rpc must fail on shutdown");
    assert!(
        rpc_err.to_string().contains("restarted"),
        "expected reset error, got: {rpc_err}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn p2_6_session_load_rpc_error_aborts_retry_without_second_prompt() {
    let dir = std::env::temp_dir().join(format!("redstart-p2-6-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tempdir");
    let count_file = dir.join("prompt_count.txt");
    let _ = std::fs::remove_file(&count_file);

    let script = format!(
        r#"
import json, sys
count_path = {path:?}
count = 0
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"protocolVersion":1}}}}), flush=True)
    elif m == "session/prompt":
        count += 1
        with open(count_path, "w") as f:
            f.write(str(count))
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"error":{{"code":-32000,"message":"Session not found"}}}}), flush=True)
    elif m == "session/load":
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"error":{{"code":-32000,"message":"Session permanently deleted"}}}}), flush=True)
"#,
        path = count_file.to_string_lossy()
    );
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), script],
        None,
    );
    assert!(agent.wait_until_running(Duration::from_secs(5)).await);

    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());
    let indexer = spawn_indexer_with_wake(
        Arc::clone(&db_cell),
        phone_tx.clone(),
        Some(Arc::clone(&wake)),
    );
    agent.attach_indexer(indexer);
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);

    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-deleted",
            agent_id: "mock",
            cwd: "/tmp",
            text: "Hello deleted",
            blocks_json: r#"[{"type":"text","text":"Hello deleted"}]"#,
            display_label: "Hello deleted",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");
    queue.notify_change();

    let frames = wait_phone_action(&mut phone_rx, "\"steer_failed\"", Duration::from_secs(5)).await;
    assert!(
        frames
            .iter()
            .any(|f| f.contains("\"steer_failed\"") && f.contains("Session permanently deleted")),
        "expected steer_failed with concrete session/load error, got: {frames:?}"
    );
    let prompt_count: usize = std::fs::read_to_string(&count_file)
        .expect("count file")
        .trim()
        .parse()
        .expect("parse count");
    assert_eq!(
        prompt_count, 1,
        "must NOT dispatch a doomed second session/prompt after session/load RPC error"
    );

    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
async fn spawn_slow_steer_test_app(
    label: &str,
) -> (PathBuf, PathBuf, AgentHandle, ServerDb, axum::Router) {
    let dir = std::env::temp_dir().join(format!("redstart-p2-7-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tempdir");
    let log_file = dir.join("prompts.log");
    let _ = std::fs::remove_file(&log_file);
    let script = format!(
        r#"
import json, sys, time
log_path = {path:?}
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"protocolVersion":1}}}}), flush=True)
    elif m == "session/prompt":
        blocks = msg["params"]["prompt"]
        with open(log_path, "a") as f:
            f.write(json.dumps(blocks) + "\n")
        if blocks[0].get("text", "") == "slow-turn-1":
            time.sleep(0.25)
            print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"stopReason":"cancelled"}}}}), flush=True)
        else:
            print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"stopReason":"end_turn"}}}}), flush=True)
"#,
        path = log_file.to_string_lossy()
    );
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), script],
        None,
    );
    assert!(agent.wait_until_running(Duration::from_secs(5)).await);
    let db = ServerDb::open_in_memory().await.expect("db");
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let app = build_router_with_db(
        AppState {
            registry,
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );
    let mut agent_rx = agent.subscribe();
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"init-0","method":"initialize","params":{"protocolVersion":1}}"#
                .to_owned(),
        )
        .await
        .expect("init");
    let _ = tokio::time::timeout(Duration::from_secs(5), agent_rx.recv()).await;
    (dir, log_file, agent, db, app)
}

#[cfg(unix)]
#[tokio::test]
async fn p2_7_steer_preempted_by_second_steer_requeues_with_attachments() {
    let (dir, log_file, agent, db, app) = spawn_slow_steer_test_app("requeue").await;
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"turn-1","method":"session/prompt","params":{"sessionId":"s-steer","prompt":[{"type":"text","text":"slow-turn-1"}]}}"#
                .to_owned(),
        )
        .await
        .expect("turn-1");
    let rec_a = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-steer",
            agent_id: "mock",
            cwd: "/tmp",
            text: "steer-A",
            blocks_json: r#"[{"type":"text","text":"steer-A"},{"type":"image","mimeType":"image/png","data":"QUFB"}]"#,
            display_label: "steer-A",
            attachment_count: 1,
        },
    )
    .await
    .expect("enqueue A");
    let rec_b = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-steer",
            agent_id: "mock",
            cwd: "/tmp",
            text: "steer-B",
            blocks_json: r#"[{"type":"text","text":"steer-B"}]"#,
            display_label: "steer-B",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue B");

    for id in [&rec_a.id, &rec_b.id] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/queue/{id}/send-now"))
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut delivered = String::new();
    while tokio::time::Instant::now() < deadline {
        if let Ok(contents) = std::fs::read_to_string(&log_file)
            && contents.contains("steer-A")
            && contents.contains("steer-B")
        {
            delivered = contents;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(
        delivered.contains("steer-B")
            && delivered.contains("steer-A")
            && delivered.contains("QUFB"),
        "both steers and displaced steer-A's attachment must be delivered without loss: {delivered}"
    );
    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn p2_7_steer_preempted_by_cancel_is_not_requeued() {
    let (dir, log_file, agent, db, app) = spawn_slow_steer_test_app("cancel").await;
    agent
        .send_line(
            r#"{"jsonrpc":"2.0","id":"turn-2","method":"session/prompt","params":{"sessionId":"s-cancel-steer","prompt":[{"type":"text","text":"slow-turn-1"}]}}"#
                .to_owned(),
        )
        .await
        .expect("turn-2");
    let rec_c = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-cancel-steer",
            agent_id: "mock",
            cwd: "/tmp",
            text: "steer-C-cancel",
            blocks_json: r#"[{"type":"text","text":"steer-C-cancel"}]"#,
            display_label: "steer-C-cancel",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue C");
    let resp_c = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/queue/{}/send-now", rec_c.id))
                .body(Body::empty())
                .expect("req C"),
        )
        .await
        .expect("resp C");
    assert_eq!(resp_c.status(), StatusCode::ACCEPTED);
    let _ = agent.preempt_session("s-cancel-steer");
    let idle_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while agent.has_active_turn("s-cancel-steer") && tokio::time::Instant::now() < idle_deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let remaining_c = list_queued_prompts(db.pool(), Some("s-cancel-steer"))
        .await
        .expect("list C");
    assert!(
        remaining_c.is_empty(),
        "steer preempted by explicit Cancel must not be requeued"
    );
    let final_log = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(
        !final_log.contains("steer-C-cancel"),
        "cancelled steer must not be dispatched to agent: {final_log}"
    );
    agent.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
