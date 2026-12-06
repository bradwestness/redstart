use std::time::Duration;

use super::*;

#[test]
fn append_bounded_chars_respects_limit_utf8_and_truncation_flag() {
    let mut buf = String::new();
    let mut count = 0;
    let mut truncated = false;
    append_bounded_chars(&mut buf, "héllo", 5, &mut count, &mut truncated);
    assert_eq!(buf, "héllo");
    assert_eq!(count, 5);
    assert!(!truncated);

    // Oversized single delta past the limit sets truncated without exceeding max_chars.
    append_bounded_chars(&mut buf, " world", 5, &mut count, &mut truncated);
    assert_eq!(buf, "héllo");
    assert_eq!(count, 5);
    assert!(truncated);

    // Single chunk larger than max_chars is capped cleanly at UTF-8 char boundary.
    let mut buf2 = String::new();
    let mut count2 = 0;
    let mut trunc2 = false;
    append_bounded_chars(&mut buf2, "αβγδεζη", 4, &mut count2, &mut trunc2);
    assert_eq!(buf2, "αβγδ");
    assert_eq!(count2, 4);
    assert!(trunc2);
}

#[cfg(unix)]
#[tokio::test]
async fn prepare_rejects_busy_session_and_timeout_cleans_up_active_turn_and_cancels() {
    // Fake ACP script: responds to initialize & session/new, records cancels, hangs on session/prompt.
    let cancel_file = std::env::temp_dir().join(format!(
        "redstart-sched-rpc-cancel-{}.log",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let script = format!(
        r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-timeout"}}}}\n' "$id"
      ;;
    *'"method":"session/cancel"'*)
      printf '%s\n' "$line" >> "{}"
      ;;
  esac
done"#,
        cancel_file.display()
    );
    let agent = AgentHandle::spawn("sh".to_owned(), vec!["-c".to_owned(), script], None);

    // 1. Busy session is rejected immediately without injecting a second turn.
    let active_guard = agent
        .try_begin_dispatch_reservation("sess-busy")
        .expect("reserve");
    let busy_err = prepare_agent_session(
        &agent,
        Some("sess-busy"),
        "/tmp",
        "delegate-busy",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .err()
    .expect("must reject busy session");
    assert!(busy_err.contains("busy"));
    drop(active_guard);

    // 2. Prompt timeout cleans up ActiveTurnTracker and sends session/cancel.
    let prepared = prepare_agent_session(
        &agent,
        None,
        "/tmp",
        "delegate-to",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .expect("prepare");
    assert_eq!(prepared.session_id, "sess-timeout");
    let err = send_and_collect_prompt(
        &agent,
        prepared,
        "hang forever",
        "delegate-to",
        Duration::from_millis(120),
        16_000,
    )
    .await
    .expect_err("must time out");
    assert!(err.contains("timed out"));
    assert!(
        !agent.has_active_turn("sess-timeout"),
        "ActiveTurnTracker must be cleared on prompt timeout"
    );

    let mut cancel_log = String::new();
    for _ in 0..80 {
        cancel_log = std::fs::read_to_string(&cancel_file).unwrap_or_default();
        if cancel_log.contains("session/cancel") && cancel_log.contains("sess-timeout") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        cancel_log.contains("session/cancel") && cancel_log.contains("sess-timeout"),
        "timeout must send session/cancel; got: {cancel_log}"
    );
    let _ = std::fs::remove_file(&cancel_file);
    agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn prompt_fails_fast_on_child_crash_and_captures_over_2000_chars() {
    // 1. Child crash mid-prompt wakes up immediately instead of hanging until timeout.
    let crash_script = r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"sessionId":"sess-crash"}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      exit 1
      ;;
  esac
done"#;
    let crashing = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), crash_script.to_owned()],
        None,
    );
    let prepared = prepare_agent_session(
        &crashing,
        None,
        "/tmp",
        "delegate-crash",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .expect("prepare");
    let started = std::time::Instant::now();
    let err = send_and_collect_prompt(
        &crashing,
        prepared,
        "trigger crash",
        "delegate-crash",
        Duration::from_secs(10),
        16_000,
    )
    .await
    .expect_err("must fail on child exit");
    assert!(err.contains("restarted"), "got: {err}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "must fail fast on child crash, took {:?}",
        started.elapsed()
    );
    crashing.shutdown();

    // 2. Long streamed reply > 2000 chars is captured in full when max_capture_chars is 16_000.
    let long_script = r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"sessionId":"sess-long"}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      chunk=$(printf 'A%.0s' $(seq 1 1000))
      for i in 1 2 3 4; do
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-long","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"%s"}}}}\n' "$chunk"
      done
      printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn"}}\n' "$id"
      ;;
  esac
done"#;
    let long_agent = AgentHandle::spawn(
        "sh".to_owned(),
        vec!["-c".to_owned(), long_script.to_owned()],
        None,
    );
    let prepared = prepare_agent_session(
        &long_agent,
        None,
        "/tmp",
        "delegate-long",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .expect("prepare");
    let reply = send_and_collect_prompt(
        &long_agent,
        prepared,
        "write 4000 chars",
        "delegate-long",
        Duration::from_secs(5),
        16_000,
    )
    .await
    .expect("long reply");
    assert_eq!(
        reply.chars().count(),
        4000,
        "delegate replies >2000 chars must not be silently chopped"
    );
    long_agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn load_timeout_preserves_loading_tracker_until_response_and_enforces_load_policy() {
    // Fake ACP script:
    // - session/load for "sess-slow": streams a delayed response after 200ms
    // - session/load for "sess-missing": returns JSON-RPC error -32001
    // - session/load for "sess-crash": exits child process immediately
    // - session/new: returns "sess-fresh-1"
    let log_file = std::env::temp_dir().join(format!(
        "redstart-sched-rpc-load-{}.log",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let script = format!(
        r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "{}"
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-fresh-1"}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*'"sessionId":"sess-slow"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      sleep 0.25
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*'"sessionId":"sess-missing"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","error":{{"code":-32001,"message":"not found"}}}}\n' "$id"
      ;;
    *'"method":"session/load"'*'"sessionId":"sess-crash"'*)
      exit 1
      ;;
  esac
done"#,
        log_file.display()
    );
    let agent = AgentHandle::spawn("sh".to_owned(), vec!["-c".to_owned(), script], None);

    // 1. Timeout during session/load MUST NOT clear SessionLoadTracker while replay is streaming.
    let err = prepare_agent_session_with_timeout(
        &agent,
        Some("sess-slow"),
        "/tmp",
        "delegate-slow",
        SessionLoadPolicy::RequireExisting,
        Duration::from_millis(80),
    )
    .await
    .err()
    .expect("slow load must time out");
    assert!(err.contains("timed out"), "got: {err}");
    assert!(
        agent.is_loading_session("sess-slow"),
        "SessionLoadTracker must remain active while session/load replay is still in flight"
    );
    let mut cleared = false;
    for _ in 0..120 {
        if !agent.is_loading_session("sess-slow") {
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        cleared,
        "SessionLoadTracker must clear once the delayed session/load response arrives"
    );

    // 2. RequireExisting propagates JSON-RPC error without calling session/new.
    let missing_err = prepare_agent_session(
        &agent,
        Some("sess-missing"),
        "/tmp",
        "delegate-miss",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .err()
    .expect("RequireExisting must propagate error");
    assert!(missing_err.contains("not found"), "got: {missing_err}");

    // 3. FallbackToNew creates a fresh session on clean JSON-RPC error.
    let fallback = prepare_agent_session(
        &agent,
        Some("sess-missing"),
        "/tmp",
        "sched-fb",
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    .expect("FallbackToNew must create new session on RPC error");
    assert_eq!(fallback.session_id, "sess-fresh-1");
    drop(fallback);

    // 4. Live empty session short-circuits session/load without hitting child (Qwen -32023 fix).
    let live_empty = prepare_agent_session(
        &agent,
        Some("sess-fresh-1"),
        "/tmp",
        "delegate-empty",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .expect("live empty session should short-circuit load");
    assert_eq!(live_empty.session_id, "sess-fresh-1");
    drop(live_empty);

    // 5. FallbackToNew MUST NOT fall through to session/new when child crashes during load.
    let before_crash_lines = std::fs::read_to_string(&log_file)
        .unwrap_or_default()
        .lines()
        .count();
    let crash_err = prepare_agent_session(
        &agent,
        Some("sess-crash"),
        "/tmp",
        "sched-crash",
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    .err()
    .expect("child crash during load must fail instead of falling through");
    assert!(crash_err.contains("restarted"), "got: {crash_err}");
    let after_log = std::fs::read_to_string(&log_file).unwrap_or_default();
    let post_crash: String = after_log
        .lines()
        .skip(before_crash_lines)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !post_crash.contains("sched-crash-new"),
        "must not send uninitialized session/new after child crash; log:\n{post_crash}"
    );

    let _ = std::fs::remove_file(&log_file);
    agent.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn start_agent_prompt_rejects_stale_child_generation_without_sending_prompt() {
    let log_file = std::env::temp_dir().join(format!(
        "redstart-sched-rpc-gen-{}.log",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let script = format!(
        r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "{}"
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":"%s","result":{{"sessionId":"sess-gen-1"}}}}\n' "$id"
      sleep 0.1
      exit 1
      ;;
  esac
done"#,
        log_file.display()
    );
    let agent = AgentHandle::spawn("sh".to_owned(), vec!["-c".to_owned(), script], None);
    let mut gen_watch = agent.child_generation();
    let initial_gen = *gen_watch.borrow();

    let prepared = prepare_agent_session(
        &agent,
        None,
        "/tmp",
        "delegate-gen",
        SessionLoadPolicy::RequireExisting,
    )
    .await
    .expect("prepare");
    assert_eq!(prepared.session_id, "sess-gen-1");

    // Wait for child to crash and bump generation before start_agent_prompt runs.
    tokio::time::timeout(Duration::from_secs(3), async {
        while *gen_watch.borrow() == initial_gen {
            if gen_watch.changed().await.is_err() {
                break;
            }
        }
    })
    .await
    .expect("child generation must bump after exit");

    let err = start_agent_prompt(&agent, prepared, "stale prompt", "delegate-gen")
        .await
        .err()
        .expect("must reject stale generation");
    assert!(err.contains("restarted"), "got: {err}");

    tokio::time::sleep(Duration::from_millis(80)).await;
    let log = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(
        !log.contains("delegate-gen-prompt"),
        "stale prompt must never be written to restarted child; log:\n{log}"
    );
    let _ = std::fs::remove_file(&log_file);
    agent.shutdown();
}
