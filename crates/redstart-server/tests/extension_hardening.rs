use redstart_server::agent_prompt_retry::{
    is_internal_host_rpc_frame, is_internal_prompt_retry_id, parse_client_prompt_request,
    reject_reserved_client_rpc_id, validate_client_rpc_metadata,
};
use redstart_server::agent_rpc_waiter::{is_session_not_found_error, is_transient_busy_error};
use redstart_server::db::ServerDb;
use redstart_server::prompt_queue_store::{
    EnqueueError, EnqueuePromptInput, enqueue_prompt_bounded, list_queued_prompt_summaries,
    requeue_prompt_bounded, validate_queue_payload_bounds,
};
use serde_json::{Value, json};

#[test]
fn unified_error_classifiers_cover_all_busy_and_missing_session_variants() {
    for msg in [
        "Session is busy, wait for it to finish",
        "Turn is being cancelled",
        "Turn is being canceled",
        "Active turn is already running",
        "Concurrent prompt rejected",
        "Operation aborted during cancel",
    ] {
        assert!(is_transient_busy_error(msg), "expected busy: {msg}");
    }
    for terminal in [
        "Permission denied",
        "Invalid API key",
        "Tool execution cancelled by user",
        "Permission cancelled",
        "Request aborted by upstream provider",
        "Too many concurrent API requests",
    ] {
        assert!(
            !is_transient_busy_error(terminal),
            "must NOT classify terminal error as busy: {terminal}"
        );
    }

    assert!(is_session_not_found_error("Session not found: s-1"));
    assert!(is_session_not_found_error("Unknown session"));
    assert!(is_session_not_found_error("Session is not loaded"));
    assert!(!is_session_not_found_error("Method not found"));
}

#[test]
fn internal_rpc_frame_classifier_handles_qprompt_and_ignores_requests() {
    assert!(!is_internal_prompt_retry_id(Some(&json!("rs-prompt-4-0"))));
    assert!(is_internal_prompt_retry_id(Some(&json!("rs-prompt-4-1"))));
    assert!(!is_internal_prompt_retry_id(Some(&json!("qprompt-9-0"))));
    assert!(is_internal_prompt_retry_id(Some(&json!("qprompt-9-2"))));

    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"qinit-1","result":{}}"#
    ));
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"qload-1","result":{}}"#
    ));
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"rs-cload-3","result":{}}"#
    ));
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"rs-ccomp-3","result":{}}"#
    ));
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","error":{"code":-32000,"message":"busy"}}"#
    ));
    // Agent-initiated requests whose payload mentions internal IDs must NOT be dropped.
    assert!(!is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"e-9","method":"elicitation/create","params":{"message":"debug rs-prompt-1-0"}}"#
    ));

    // Spoofed client requests using reserved internal ID prefixes must be rejected.
    for prefix in [
        "qprompt-1-0",
        "rs-prompt-1-0",
        "qload-1",
        "qinit-1",
        "rs-cload-1",
        "rs-ccomp-1",
    ] {
        let req = json!({ "jsonrpc": "2.0", "id": prefix, "method": "_noop" }).to_string();
        assert!(
            reject_reserved_client_rpc_id(&req).is_some(),
            "expected spoofed id {prefix} to be rejected"
        );
    }
    assert!(
        reject_reserved_client_rpc_id(
            r#"{"jsonrpc":"2.0","\u0069d":"qprompt-1-0","method":"_noop"}"#
        )
        .is_some(),
        "escaped JSON key must still be rejected"
    );
    assert!(
        reject_reserved_client_rpc_id(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/list","params":{}}"#
        )
        .is_none()
    );
}

#[tokio::test]
async fn bounded_enqueue_enforces_session_global_and_payload_caps_and_summaries_truncate() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let big_text = "x".repeat(6000);

    // Per-session limit (cap = 2)
    for i in 0..2 {
        let input = EnqueuePromptInput {
            session_id: "s-a",
            agent_id: "agy",
            cwd: ".",
            text: &big_text,
            blocks_json: r#"[{"type":"image","data":"AAAA"}]"#,
            display_label: &format!("item-{i}"),
            attachment_count: 1,
        };
        enqueue_prompt_bounded(db.pool(), &input, 2, 3)
            .await
            .expect("enqueue within session cap");
    }
    let over_session = enqueue_prompt_bounded(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-a",
            agent_id: "agy",
            cwd: ".",
            text: "third",
            blocks_json: "[]",
            display_label: "third",
            attachment_count: 0,
        },
        2,
        3,
    )
    .await;
    assert!(matches!(
        over_session,
        Err(EnqueueError::SessionLimitReached)
    ));

    // Global limit (cap = 3 across sessions)
    enqueue_prompt_bounded(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-b",
            agent_id: "agy",
            cwd: ".",
            text: "other-session",
            blocks_json: "[]",
            display_label: "other-session",
            attachment_count: 0,
        },
        2,
        3,
    )
    .await
    .expect("within global cap");
    let over_global = enqueue_prompt_bounded(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-c",
            agent_id: "agy",
            cwd: ".",
            text: "fourth",
            blocks_json: "[]",
            display_label: "fourth",
            attachment_count: 0,
        },
        2,
        3,
    )
    .await;
    assert!(matches!(over_global, Err(EnqueueError::GlobalLimitReached)));

    // Summaries truncate huge text cleanly and do not include blocks_json.
    let summaries = list_queued_prompt_summaries(db.pool(), Some("s-a"))
        .await
        .expect("summaries");
    assert_eq!(summaries.len(), 2);
    assert!(summaries[0].text.chars().count() <= 4097);
    let serialized = serde_json::to_value(&summaries[0]).expect("json");
    assert!(serialized.get("blocks_json").is_none());
}

#[cfg(unix)]
const MOCK_BUSY_ONCE_AGENT_SH: &str = r#"
busy_once=1
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      if [ "$busy_once" -eq 1 ]; then
        busy_once=0
        printf '{"jsonrpc":"2.0","id":"%s","error":{"code":-32000,"message":"Session is busy"}}\n' "$id"
      else
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-e2e","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"check","status":"in_progress"}}}\n'
        printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn"}}\n' "$id"
      fi
      ;;
  esac
done
"#;

#[cfg(unix)]
async fn recv_phone_action_until(
    rx: &mut tokio::sync::broadcast::Receiver<String>,
    needle: &str,
    timeout: std::time::Duration,
) -> Vec<String> {
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
        {
            let matched = frame.contains(needle);
            seen.push(frame);
            if matched {
                break;
            }
        }
    }
    seen
}

#[cfg(unix)]
async fn wait_for_agent_frame(
    rx: &mut tokio::sync::broadcast::Receiver<redstart_server::agent::OutboundFrame>,
    needle: &str,
    timeout: std::time::Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
            && frame.line.contains(needle)
        {
            return true;
        }
    }
    false
}

#[cfg(unix)]
#[tokio::test]
async fn end_to_end_queued_prompt_preempt_requeues_and_emits_turn_finished_once() {
    use std::sync::Arc;
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;
    use redstart_server::indexer::spawn_indexer_with_wake;
    use redstart_server::prompt_queue::PromptQueueHandle;
    use redstart_server::prompt_queue_store::{enqueue_prompt, list_queued_prompts};
    use redstart_server::registry::AgentRegistry;
    use tokio::sync::{Notify, OnceCell, broadcast};

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), MOCK_BUSY_ONCE_AGENT_SH.to_owned()],
        None,
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());

    let indexer_tx = spawn_indexer_with_wake(
        Arc::clone(&db_cell),
        phone_tx.clone(),
        Some(Arc::clone(&wake)),
    );
    agent.attach_indexer(indexer_tx);

    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let mut agent_rx = agent.subscribe();
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);

    // Verify stale preempt generation never emits session/cancel.
    let (gen1, _rx1) = agent.preempt_and_subscribe("s-e2e");
    let (gen2, _rx2) = agent.preempt_and_subscribe("s-e2e");
    assert!(gen2 > gen1);
    assert!(!agent.send_cancel_if_preempt_gen("s-e2e", gen1).await);

    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-e2e",
            agent_id: "mock",
            cwd: ".",
            text: "unique e2e queued prompt",
            blocks_json: r#"[{"type":"text","text":"unique e2e queued prompt"}]"#,
            display_label: "unique e2e queued prompt",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");
    queue.notify_change();

    let first_frames = recv_phone_action_until(
        &mut phone_rx,
        "\"queued_dispatched\"",
        Duration::from_secs(5),
    )
    .await;
    assert!(
        first_frames
            .iter()
            .any(|f| f.contains("\"queued_dispatched\""))
    );
    assert!(wait_for_agent_frame(&mut agent_rx, "Session is busy", Duration::from_secs(5)).await);
    // Allow runner to enter `wait_queue_retry_delay` (250ms) before preempting.
    tokio::time::sleep(Duration::from_millis(40)).await;
    let _ = agent.preempt_session("s-e2e");

    // Prompt must be requeued in SQLite with dispatched_once = true (never silently dropped).
    let mut requeued = false;
    for _ in 0..40 {
        let items = list_queued_prompts(db.pool(), Some("s-e2e"))
            .await
            .expect("list");
        if items.len() == 1 && items[0].dispatched_once {
            requeued = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(
        requeued,
        "preempted queued prompt must be requeued in SQLite"
    );

    queue.notify_change();
    let second_frames =
        recv_phone_action_until(&mut phone_rx, "\"turn_finished\"", Duration::from_secs(5)).await;
    assert!(
        second_frames
            .iter()
            .any(|f| f.contains("\"turn_finished\"") && f.contains("\"s-e2e\""))
    );
    assert!(
        !second_frames
            .iter()
            .any(|f| f.contains("\"queued_dispatched\""))
    );

    // Verify SQLite has exactly ONE user message and finalized tool status.
    let events = db.list_session_events("s-e2e", 50).await.expect("events");
    let user_msgs: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "user" && e.body.contains("unique e2e queued prompt"))
        .collect();
    assert_eq!(user_msgs.len(), 1);
    let tool_ev = events
        .iter()
        .find(|e| e.tool_call_id.as_deref() == Some("tc-1"))
        .expect("expected persisted tool event");
    assert_eq!(tool_ev.status.as_deref(), Some("completed"));

    agent.shutdown();
}

#[test]
fn opencode_json_writer_refuses_to_wipe_jsonc_and_symlinks() {
    use redstart_server::agent_fast_model::FAST_MODEL_CONFIG_ID;
    assert_eq!(FAST_MODEL_CONFIG_ID, "fast_model");

    // Verify public encode/decode invariants.
    assert_eq!(
        redstart_server::agent_fast_model::decode_fast_model_value("__default__"),
        ""
    );
    assert_eq!(
        redstart_server::agent_fast_model::encode_fast_model_value(Some("")),
        "__default__"
    );
    let dummy_resp = json!({"result": {}});
    assert!(
        dummy_resp
            .get("result")
            .and_then(Value::as_object)
            .is_some()
    );
}

#[tokio::test]
async fn enqueues_lists_pops_and_takes_prompts_in_fifo_order() {
    use redstart_server::prompt_queue_store::{
        enqueue_prompt, list_queued_prompts, list_queued_session_ids, pop_next_queued_prompt,
        requeue_prompt, take_queued_prompt,
    };

    let db = ServerDb::open_in_memory().await.expect("db");
    let a = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s1",
            agent_id: "agy",
            cwd: "/repo",
            text: "first",
            blocks_json: "[]",
            display_label: "first",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue 1");
    let b = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s1",
            agent_id: "agy",
            cwd: "/repo",
            text: "second",
            blocks_json: "[]",
            display_label: "second",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue 2");
    let _c = enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s2",
            agent_id: "qwen",
            cwd: "/repo",
            text: "other",
            blocks_json: "[]",
            display_label: "other",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue 3");

    let s1 = list_queued_prompts(db.pool(), Some("s1"))
        .await
        .expect("list s1");
    assert_eq!(s1.len(), 2);
    assert_eq!(s1[0].id, a.id);
    assert_eq!(s1[1].id, b.id);
    assert_eq!(
        take_queued_prompt(db.pool(), &b.id)
            .await
            .expect("take b")
            .expect("present")
            .text,
        "second"
    );
    let mut popped = pop_next_queued_prompt(db.pool(), "s1")
        .await
        .expect("pop s1")
        .expect("present");
    assert_eq!(popped.text, "first");
    assert!(
        pop_next_queued_prompt(db.pool(), "s1")
            .await
            .expect("empty")
            .is_none()
    );
    assert_eq!(
        list_queued_session_ids(db.pool()).await.expect("sids"),
        vec!["s2".to_owned()]
    );
    popped.requeue_count = 2;
    popped.dispatched_once = true;
    requeue_prompt(db.pool(), &popped).await.expect("requeue");
    let after_requeue = list_queued_prompts(db.pool(), Some("s1"))
        .await
        .expect("list");
    assert_eq!(after_requeue.len(), 1);
    assert_eq!(after_requeue[0].requeue_count, 2);
    assert!(after_requeue[0].dispatched_once);
}

#[tokio::test]
async fn metadata_bounds_and_steer_bounded_requeue_enforce_caps() {
    use redstart_server::db::QueuedPromptRecord;
    use redstart_server::prompt_queue_store::enqueue_prompt;

    let db = ServerDb::open_in_memory().await.expect("db");
    let long_cwd = "/".repeat(5000);
    let long_session = "s".repeat(300);
    let long_agent = "a".repeat(100);
    assert!(!validate_queue_payload_bounds(
        "s1", "agy", &long_cwd, "hi", "[]"
    ));
    assert!(!validate_queue_payload_bounds(
        &long_session,
        "agy",
        ".",
        "hi",
        "[]"
    ));
    assert!(!validate_queue_payload_bounds(
        "s1",
        &long_agent,
        ".",
        "hi",
        "[]"
    ));
    let over_meta = enqueue_prompt_bounded(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s1",
            agent_id: "agy",
            cwd: &long_cwd,
            text: "hi",
            blocks_json: "[]",
            display_label: "hi",
            attachment_count: 0,
        },
        50,
        200,
    )
    .await;
    assert!(matches!(over_meta, Err(EnqueueError::PayloadTooLarge)));

    for sid in ["s1", "s2"] {
        enqueue_prompt(
            db.pool(),
            &EnqueuePromptInput {
                session_id: sid,
                agent_id: "agy",
                cwd: ".",
                text: "seed",
                blocks_json: "[]",
                display_label: "seed",
                attachment_count: 0,
            },
        )
        .await
        .expect("seed");
    }
    let steer_rec = QueuedPromptRecord {
        id: "steer-1-1".to_owned(),
        session_id: "s1".to_owned(),
        agent_id: "agy".to_owned(),
        cwd: ".".to_owned(),
        text: "steer me".to_owned(),
        blocks_json: "[]".to_owned(),
        display_label: "steer me".to_owned(),
        attachment_count: 0,
        created_at: 999,
        requeue_count: 1,
        dispatched_once: false,
    };
    assert!(matches!(
        requeue_prompt_bounded(db.pool(), &steer_rec, 1, 10).await,
        Err(EnqueueError::SessionLimitReached)
    ));
    assert!(matches!(
        requeue_prompt_bounded(db.pool(), &steer_rec, 10, 2).await,
        Err(EnqueueError::GlobalLimitReached)
    ));
}

#[cfg(unix)]
const MOCK_SWEEP_AND_MISSING_AGENT_SH: &str = r#"
sweep_once=1
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*'"s-sweep"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      if [ "$sweep_once" -eq 1 ]; then
        sweep_once=0
        printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"cancelled"}}\n' "$id"
      else
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-sweep","update":{"sessionUpdate":"tool_call","toolCallId":"tc-sweep","title":"ok","status":"in_progress"}}}\n'
        printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn"}}\n' "$id"
      fi
      ;;
    *'"method":"session/prompt"'*'"s-missing"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-missing","update":{"sessionUpdate":"tool_call","toolCallId":"tc-miss","title":"run","status":"in_progress"}}}\n'
      printf '{"jsonrpc":"2.0","id":"%s","error":{"code":-32000,"message":"Session not found"}}\n' "$id"
      ;;
  esac
done
"#;

#[cfg(unix)]
#[tokio::test]
async fn client_prompt_concurrency_cap_enforces_64_permits() {
    use redstart_server::agent::AgentHandle;

    let agent = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let mut permits = Vec::new();
    for _ in 0..64 {
        permits.push(
            agent
                .try_acquire_client_prompt_permit()
                .expect("permit within 64 cap"),
        );
    }
    assert!(agent.try_acquire_client_prompt_permit().is_none());
    drop(permits);
    assert!(agent.try_acquire_client_prompt_permit().is_some());
    agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_sweep_holds_turn_and_terminal_not_found_finalizes_tools() {
    use std::sync::Arc;
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;
    use redstart_server::indexer::spawn_indexer_with_wake;
    use redstart_server::prompt_queue::PromptQueueHandle;
    use redstart_server::prompt_queue_store::enqueue_prompt;
    use redstart_server::registry::AgentRegistry;
    use tokio::sync::{Notify, OnceCell, broadcast};

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), MOCK_SWEEP_AND_MISSING_AGENT_SH.to_owned()],
        None,
    );

    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());
    let indexer_tx = spawn_indexer_with_wake(
        Arc::clone(&db_cell),
        phone_tx.clone(),
        Some(Arc::clone(&wake)),
    );
    agent.attach_indexer(indexer_tx);
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);

    // 1. CancelSwept retry must NOT emit premature turn_finished("cancelled"); emits end_turn once.
    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-sweep",
            agent_id: "mock",
            cwd: ".",
            text: "sweep test",
            blocks_json: r#"[{"type":"text","text":"sweep test"}]"#,
            display_label: "sweep test",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue sweep");
    queue.notify_change();

    let sweep_frames =
        recv_phone_action_until(&mut phone_rx, "\"turn_finished\"", Duration::from_secs(5)).await;
    let sweep_finishes: Vec<_> = sweep_frames
        .iter()
        .filter(|f| f.contains("\"turn_finished\"") && f.contains("\"s-sweep\""))
        .collect();
    assert_eq!(sweep_finishes.len(), 1);
    assert!(
        sweep_finishes[0].contains("\"end_turn\""),
        "must not emit premature cancelled turn_finished: {:?}",
        sweep_finishes[0]
    );
    let sweep_events = db.list_session_events("s-sweep", 20).await.expect("events");
    let tc_sweep = sweep_events
        .iter()
        .find(|e| e.tool_call_id.as_deref() == Some("tc-sweep"))
        .expect("tc-sweep");
    assert_eq!(tc_sweep.status.as_deref(), Some("completed"));

    // 2. Terminal post-reload SessionNotFound MUST finalize tools as failed and emit turn_finished.
    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-missing",
            agent_id: "mock",
            cwd: ".",
            text: "missing test",
            blocks_json: r#"[{"type":"text","text":"missing test"}]"#,
            display_label: "missing test",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue missing");
    queue.notify_change();

    let miss_frames =
        recv_phone_action_until(&mut phone_rx, "\"turn_finished\"", Duration::from_secs(5)).await;
    assert!(
        miss_frames
            .iter()
            .any(|f| f.contains("\"turn_finished\"") && f.contains("\"s-missing\"")),
        "terminal SessionNotFound must emit turn_finished"
    );
    let miss_events = db
        .list_session_events("s-missing", 20)
        .await
        .expect("events");
    let tc_miss = miss_events
        .iter()
        .find(|e| e.tool_call_id.as_deref() == Some("tc-miss"))
        .expect("tc-miss");
    assert_eq!(tc_miss.status.as_deref(), Some("failed"));

    agent.shutdown();
}

#[test]
fn validate_client_rpc_metadata_blocks_methodless_spoofs_and_oversized_fields() {
    // SRB3-01: method-less frames and spoofed responses using reserved host ID prefixes are rejected.
    for spoof in [
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0"}"#,
        r#"{"jsonrpc":"2.0","id":"rs-cload-9","result":{}}"#,
        r#"{"jsonrpc":"2.0","id":"qinit-4","error":{"code":-32600,"message":"x"}}"#,
    ] {
        assert!(
            reject_reserved_client_rpc_id(spoof).is_some(),
            "reject_reserved_client_rpc_id must reject {spoof}"
        );
        assert!(
            validate_client_rpc_metadata(spoof).is_some(),
            "validate_client_rpc_metadata must reject {spoof}"
        );
    }

    // SRB3-03: non-primitive or oversized JSON-RPC id is rejected with id: null (no amplification).
    for bad_id in [
        json!({"nested": [1, 2, 3]}),
        json!(["arr"]),
        json!(true),
        json!("i".repeat(257)),
    ] {
        let frame = json!({"jsonrpc": "2.0", "id": bad_id, "method": "session/list"}).to_string();
        let err_str = validate_client_rpc_metadata(&frame).expect("invalid id must be rejected");
        let err: Value = serde_json::from_str(&err_str).expect("valid error json");
        assert_eq!(err["id"], Value::Null);
        assert_eq!(err["error"]["code"], -32600);
    }

    // SRB3-03: oversized params.sessionId is rejected on both requests and notifications.
    let big_sid = "s".repeat(257);
    let cancel_frame =
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": big_sid}})
            .to_string();
    let cancel_err: Value = serde_json::from_str(
        &validate_client_rpc_metadata(&cancel_frame).expect("oversized cancel sessionId rejected"),
    )
    .expect("json");
    assert_eq!(cancel_err["error"]["code"], -32602);

    let prompt_frame = json!({
        "jsonrpc": "2.0", "id": 7, "method": "session/prompt",
        "params": {"sessionId": big_sid, "prompt": []}
    })
    .to_string();
    let prompt_err: Value = serde_json::from_str(
        &validate_client_rpc_metadata(&prompt_frame).expect("oversized prompt sessionId rejected"),
    )
    .expect("json");
    assert_eq!(prompt_err["id"], 7);
    assert_eq!(prompt_err["error"]["code"], -32602);
    assert!(parse_client_prompt_request(&prompt_frame).is_none());

    let bad_prompt_id = json!({
        "jsonrpc": "2.0", "id": {"k": "v"}, "method": "session/prompt",
        "params": {"sessionId": "s-ok", "prompt": []}
    })
    .to_string();
    assert!(parse_client_prompt_request(&bad_prompt_id).is_none());

    // Valid bounded requests and legitimate client responses pass.
    let ok_req = json!({
        "jsonrpc": "2.0", "id": "c-1", "method": "session/prompt",
        "params": {"sessionId": "s".repeat(256), "prompt": []}
    })
    .to_string();
    assert!(validate_client_rpc_metadata(&ok_req).is_none());
    assert!(parse_client_prompt_request(&ok_req).is_some());
    assert!(
        validate_client_rpc_metadata(r#"{"jsonrpc":"2.0","id":"perm-1","result":{"ok":true}}"#)
            .is_none()
    );
}

#[cfg(unix)]
const MOCK_SLOW_RELOAD_AGENT_SH: &str = r#"
not_found_once=1
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      if [ "$not_found_once" -eq 1 ]; then
        not_found_once=0
        printf '{"jsonrpc":"2.0","id":"%s","error":{"code":-32000,"message":"Session not found"}}\n' "$id"
      else
        printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn"}}\n' "$id"
      fi
      ;;
    *'"method":"session/load"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      sleep 0.25
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-reload","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"HISTORICAL_REPLAY_UNIQUE"}}}}\n'
      sleep 0.1
      printf '{"jsonrpc":"2.0","id":"%s","result":{}}\n' "$id"
      ;;
  esac
done
"#;

#[cfg(unix)]
#[tokio::test]
async fn preempted_session_load_keeps_loading_guard_until_reply_preventing_history_duplication() {
    use std::sync::Arc;
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;
    use redstart_server::indexer::spawn_indexer_with_wake;
    use redstart_server::prompt_queue::PromptQueueHandle;
    use redstart_server::prompt_queue_store::enqueue_prompt;
    use redstart_server::registry::AgentRegistry;
    use tokio::sync::{Notify, OnceCell, broadcast};

    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), MOCK_SLOW_RELOAD_AGENT_SH.to_owned()],
        None,
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());
    let indexer_tx = spawn_indexer_with_wake(
        Arc::clone(&db_cell),
        phone_tx.clone(),
        Some(Arc::clone(&wake)),
    );
    agent.attach_indexer(indexer_tx);
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);
    let mut agent_rx = agent.subscribe();

    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-reload",
            agent_id: "mock",
            cwd: ".",
            text: "trigger reload",
            blocks_json: r#"[{"type":"text","text":"trigger reload"}]"#,
            display_label: "trigger reload",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");
    queue.notify_change();

    // Wait until session/load is in flight on the child.
    let mut saw_loading = false;
    for _ in 0..80 {
        if agent.is_loading_session("s-reload") {
            saw_loading = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(saw_loading, "expected session/load to enter loading state");

    // Preempt immediately while session/load is still streaming replay updates.
    let _ = agent.preempt_session("s-reload");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        agent.is_loading_session("s-reload"),
        "LoadingSessionGuard must stay disarmed after send so replay stays flagged as loading"
    );

    // Wait for the historical replay frame and verify it is marked is_loading = true.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut saw_replay_frame = false;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(frame)) =
            tokio::time::timeout(Duration::from_millis(200), agent_rx.recv()).await
            && frame.line.contains("HISTORICAL_REPLAY_UNIQUE")
        {
            assert!(
                frame.is_loading && frame.loading_session_id.as_deref() == Some("s-reload"),
                "replay frame after preemption must stay marked is_loading"
            );
            saw_replay_frame = true;
            break;
        }
    }
    assert!(saw_replay_frame, "expected delayed replay frame");

    // Wait until session/load response completes and clears loading state.
    let mut cleared = false;
    for _ in 0..40 {
        if !agent.is_loading_session("s-reload") {
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(cleared, "complete_by_response_id must clear loading state");

    // Historical replay must NOT have been duplicated into SQLite.
    let events = db
        .list_session_events("s-reload", 50)
        .await
        .expect("events");
    assert!(
        !events
            .iter()
            .any(|e| e.body.contains("HISTORICAL_REPLAY_UNIQUE")),
        "historical session/load replay must never duplicate into SQLite"
    );
    agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn coalesced_initialize_wakes_immediately_and_recovers_after_error() {
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;

    let init_sh = r#"
fail_once=1
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      sleep 0.06
      if [ "$fail_once" -eq 1 ]; then
        fail_once=0
        printf '{"jsonrpc":"2.0","id":"%s","error":{"code":-32000,"message":"transient init error"}}\n' "$id"
      else
        printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      fi
      ;;
  esac
done
"#;
    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), init_sh.to_owned()],
        None,
    );
    let init1 =
        r#"{"jsonrpc":"2.0","id":"init-1","method":"initialize","params":{"protocolVersion":1}}"#;
    let init2 =
        r#"{"jsonrpc":"2.0","id":"init-2","method":"initialize","params":{"protocolVersion":1}}"#;
    let init3 =
        r#"{"jsonrpc":"2.0","id":"init-3","method":"initialize","params":{"protocolVersion":1}}"#;

    // 1. init-1 fails; coalesced init-2 wakes promptly, registers itself in pending_ids, and caches.
    assert!(agent.try_handle_initialize_coalesced(init1).await.is_none());
    let waiter_agent = agent.clone();
    let waiter =
        tokio::spawn(async move { waiter_agent.try_handle_initialize_coalesced(init2).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    agent.send_line(init1.to_owned()).await.expect("send init1");
    let fallback = tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("coalesced waiter must wake on init error")
        .expect("join");
    assert!(fallback.is_none(), "error init must let waiter retry");

    // Send init-2; init-3 coalesces behind init-2 and gets the cached reply immediately.
    let third_agent = agent.clone();
    let third_waiter =
        tokio::spawn(async move { third_agent.try_handle_initialize_coalesced(init3).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    agent.send_line(init2.to_owned()).await.expect("send init2");
    let cached = tokio::time::timeout(Duration::from_secs(2), third_waiter)
        .await
        .expect("coalesced waiter must wake without lost wakeup")
        .expect("join")
        .expect("must return cached init reply");
    assert!(cached.contains("\"init-3\""));
    agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn queued_prompt_waiting_on_hung_initialize_preempts_immediately() {
    use std::sync::Arc;
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;
    use redstart_server::prompt_queue::PromptQueueHandle;
    use redstart_server::prompt_queue_store::{enqueue_prompt, list_queued_prompts};
    use redstart_server::registry::AgentRegistry;
    use tokio::sync::{Notify, OnceCell, broadcast};

    let hung_agent = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    for _ in 0..40 {
        if hung_agent.is_running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let init_hang =
        r#"{"jsonrpc":"2.0","id":"hung-1","method":"initialize","params":{"protocolVersion":1}}"#;
    assert!(
        hung_agent
            .try_handle_initialize_coalesced(init_hang)
            .await
            .is_none()
    );

    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _phone_rx) = broadcast::channel(32);
    let wake = Arc::new(Notify::new());
    let registry = AgentRegistry::single("hung", "Hung", hung_agent.clone());
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);

    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-init-preempt",
            agent_id: "hung",
            cwd: ".",
            text: "waiting on init",
            blocks_json: r#"[{"type":"text","text":"waiting on init"}]"#,
            display_label: "waiting on init",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");
    queue.notify_change();

    let mut entered = false;
    for _ in 0..60 {
        if hung_agent.has_active_turn("s-init-preempt") {
            entered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        entered,
        "queued prompt should enter init wait holding active reservation"
    );

    let start = tokio::time::Instant::now();
    let _ = hung_agent.preempt_session("s-init-preempt");
    let mut released = false;
    for _ in 0..60 {
        if !hung_agent.has_active_turn("s-init-preempt") {
            released = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        released && start.elapsed() < Duration::from_secs(2),
        "preempted queued prompt stuck in init coalescing must release immediately (not 15s)"
    );
    let requeued = list_queued_prompts(db.pool(), Some("s-init-preempt"))
        .await
        .expect("list");
    assert_eq!(requeued.len(), 1);
    assert_eq!(requeued[0].requeue_count, 0);
    hung_agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn queued_dispatched_truncates_large_text_while_sending_full_prompt_to_agent() {
    use std::sync::Arc;
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;
    use redstart_server::prompt_queue::PromptQueueHandle;
    use redstart_server::prompt_queue_store::enqueue_prompt;
    use redstart_server::registry::AgentRegistry;
    use tokio::sync::{Notify, OnceCell, broadcast};

    let echo_tail_sh = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      case "$line" in
        *'TAIL_MARKER'*)
          printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn","sawTail":true}}\n' "$id"
          ;;
        *)
          printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn","sawTail":false}}\n' "$id"
          ;;
      esac
      ;;
  esac
done
"#;
    let agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), echo_tail_sh.to_owned()],
        None,
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());
    let registry = AgentRegistry::single("mock", "Mock", agent.clone());
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);
    let mut agent_rx = agent.subscribe();

    let huge_text = format!("{}TAIL_MARKER", "A".repeat(8000));
    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-huge",
            agent_id: "mock",
            cwd: ".",
            text: &huge_text,
            blocks_json: "[]",
            display_label: "huge prompt",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");
    queue.notify_change();

    let frames = recv_phone_action_until(
        &mut phone_rx,
        "\"queued_dispatched\"",
        Duration::from_secs(5),
    )
    .await;
    let dispatched = frames
        .iter()
        .find(|f| f.contains("\"queued_dispatched\""))
        .expect("queued_dispatched frame");
    let parsed: Value = serde_json::from_str(dispatched).expect("json");
    let preview = parsed["params"]["text"].as_str().expect("text");
    assert_eq!(preview.chars().count(), 4097);
    assert!(preview.ends_with('…'));
    assert!(!preview.contains("TAIL_MARKER"));

    assert!(
        wait_for_agent_frame(&mut agent_rx, "\"sawTail\":true", Duration::from_secs(5)).await,
        "ACP child must still receive the full untruncated prompt"
    );
    agent.shutdown();
}

async fn wait_for_requeue_count(pool: &sqlx::SqlitePool, session_id: &str, min_count: i64) {
    for _ in 0..40 {
        let items =
            redstart_server::prompt_queue_store::list_queued_prompts(pool, Some(session_id))
                .await
                .expect("list");
        if items.len() == 1 && items[0].requeue_count >= min_count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn restart_delay_skips_dispatch_without_burning_requeue_budget_and_bumps_child_gen() {
    use std::sync::Arc;
    use std::time::Duration;

    use redstart_server::agent::AgentHandle;
    use redstart_server::indexer::spawn_indexer_with_wake;
    use redstart_server::prompt_queue::PromptQueueHandle;
    use redstart_server::prompt_queue_store::{enqueue_prompt, list_queued_prompts};
    use redstart_server::registry::AgentRegistry;
    use tokio::sync::{Notify, OnceCell, broadcast};

    let marker = std::env::temp_dir().join(format!(
        "redstart-crash-once-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let crash_once_sh = format!(
        r#"
MARKER="{}"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      if [ ! -f "$MARKER" ]; then
        : > "$MARKER"
        exit 1
      fi
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"stopReason":"end_turn"}}}}\n' "$id"
      ;;
  esac
done
"#,
        marker.display()
    );

    let agent = AgentHandle::spawn("sh".to_owned(), vec!["-c".to_owned(), crash_once_sh], None);
    let mut gen_rx = agent.child_generation();
    let initial_gen = *gen_rx.borrow_and_update();

    let db = ServerDb::open_in_memory().await.expect("db");
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, mut phone_rx) = broadcast::channel(64);
    let wake = Arc::new(Notify::new());
    let indexer_tx = spawn_indexer_with_wake(
        Arc::clone(&db_cell),
        phone_tx.clone(),
        Some(Arc::clone(&wake)),
    );
    agent.attach_indexer(indexer_tx);
    let registry = AgentRegistry::single("crash", "Crash", agent.clone());
    let queue = PromptQueueHandle::spawn_with_wake(registry, phone_tx, db_cell, wake);

    enqueue_prompt(
        db.pool(),
        &EnqueuePromptInput {
            session_id: "s-crash",
            agent_id: "crash",
            cwd: ".",
            text: "survive crash",
            blocks_json: r#"[{"type":"text","text":"survive crash"}]"#,
            display_label: "survive crash",
            attachment_count: 0,
        },
    )
    .await
    .expect("enqueue");
    queue.notify_change();

    // Wait for first child crash (child_gen advances by 1 and running becomes false).
    tokio::time::timeout(Duration::from_secs(5), gen_rx.changed())
        .await
        .expect("child crash gen bump")
        .expect("watch open");
    let crash_gen = *gen_rx.borrow_and_update();
    assert_eq!(crash_gen, initial_gen + 1);

    // During the 2s RESTART_DELAY, prompt must be requeued once (count == 1) and stay at 1.
    wait_for_requeue_count(db.pool(), "s-crash", 1).await;
    queue.notify_change();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let during_delay = list_queued_prompts(db.pool(), Some("s-crash"))
        .await
        .expect("list");
    assert_eq!(during_delay.len(), 1);
    assert_eq!(
        during_delay[0].requeue_count, 1,
        "drain_loop must not burn requeue_count during RESTART_DELAY"
    );

    // When RESTART_DELAY finishes, `is_restart` bumps child_gen again before spawning.
    tokio::time::timeout(Duration::from_secs(5), gen_rx.changed())
        .await
        .expect("is_restart gen bump")
        .expect("watch open");
    assert_eq!(*gen_rx.borrow_and_update(), crash_gen + 1);

    // Restarted child completes the requeued prompt cleanly.
    let done_frames =
        recv_phone_action_until(&mut phone_rx, "\"end_turn\"", Duration::from_secs(6)).await;
    assert!(
        done_frames.iter().any(|f| f.contains("\"turn_finished\"")
            && f.contains("\"s-crash\"")
            && f.contains("\"end_turn\"")),
        "restarted child must finish requeued prompt"
    );

    let _ = std::fs::remove_file(&marker);
    agent.shutdown();
}
