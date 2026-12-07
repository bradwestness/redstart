use super::*;

#[tokio::test]
async fn turn_completed_and_mark_read_lifecycle() {
    let db = ServerDb::open_in_memory().await.expect("open db");
    db.upsert_meta("sess-1", None, None, Some("Fix login"), Some("/repo/app"))
        .await
        .expect("meta");
    db.record_turn_completed(
        "sess-1",
        Some("agy"),
        "end_turn",
        Some("Fixed the OAuth\n\tcallback handling."),
        10_000,
    )
    .await
    .expect("record turn");

    let unread = db.list_unread_attention_sessions(50).await.expect("list");
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].agent_id.as_deref(), Some("agy"));
    assert_eq!(
        unread[0].last_turn_preview.as_deref(),
        Some("Fixed the OAuth callback handling.")
    );

    assert!(db.mark_session_read("sess-1", 10_500).await.expect("read"));
    assert_eq!(
        db.list_unread_attention_sessions(50).await.unwrap().len(),
        0
    );
    assert!(!db.mark_session_read("sess-1", 11_000).await.expect("read2"));

    db.record_turn_completed("sess-1", Some("agy"), "cancelled", None, 12_000)
        .await
        .expect("cancelled");
    assert_eq!(
        db.list_unread_attention_sessions(50).await.unwrap().len(),
        0
    );

    db.record_turn_completed("sess-1", Some("agy"), "error", Some("Tests failed"), 13_000)
        .await
        .expect("error turn");
    assert_eq!(
        db.list_unread_attention_sessions(50).await.unwrap().len(),
        1
    );
    assert_eq!(
        db.mark_all_sessions_read(14_000).await.expect("mark all"),
        1
    );
    assert_eq!(
        db.list_unread_attention_sessions(50).await.unwrap().len(),
        0
    );
}

#[tokio::test]
async fn latest_assistant_preview_reads_agent_events_after_latest_user_turn() {
    let db = ServerDb::open_in_memory().await.expect("open db");
    db.append_session_message("sess-p", "user", "", "Check tests", true)
        .await
        .expect("user1");
    db.append_session_message(
        "sess-p",
        "agent",
        "Thinking",
        "All 42 unit tests passed.",
        false,
    )
    .await
    .expect("agent1");

    let preview = db
        .latest_assistant_preview("sess-p")
        .await
        .expect("preview1");
    assert_eq!(preview.as_deref(), Some("All 42 unit tests passed."));

    db.record_turn_completed(
        "sess-p",
        Some("agy"),
        "end_turn",
        preview.as_deref(),
        20_000,
    )
    .await
    .expect("record1");

    // A follow-up user turn that errors without emitting an agent message must not reuse the
    // previous turn's assistant preview.
    db.append_session_message("sess-p", "user", "", "Deploy to staging", true)
        .await
        .expect("user2");
    let after_user = db
        .latest_assistant_preview("sess-p")
        .await
        .expect("preview2");
    assert_eq!(after_user, None);

    db.record_turn_completed(
        "sess-p",
        Some("agy"),
        "error",
        after_user.as_deref(),
        21_000,
    )
    .await
    .expect("record2");
    let unread = db.list_unread_attention_sessions(50).await.expect("list");
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].last_turn_preview, None);
    assert_eq!(unread[0].last_turn_status.as_deref(), Some("error"));
}

#[tokio::test]
async fn mark_session_read_is_atomic_and_resilient_to_clock_skew_and_same_ms_turns() {
    let db = ServerDb::open_in_memory().await.expect("open db");

    // Marking an unseen/already-read session read must not insert a future last_read_at that
    // would swallow a same-millisecond turn completion.
    assert!(
        !db.mark_session_read("sess-fast", 50_000)
            .await
            .expect("noop")
    );
    db.record_turn_completed("sess-fast", Some("agy"), "end_turn", Some("Done"), 50_000)
        .await
        .expect("same-ms turn");
    assert_eq!(
        db.list_unread_attention_sessions(50).await.unwrap().len(),
        1
    );

    // Backward NTP clock skew (read_at_ms < last_turn_completed_at) must still mark read.
    assert!(
        db.mark_session_read("sess-fast", 40_000)
            .await
            .expect("backward clock read")
    );
    assert_eq!(
        db.list_unread_attention_sessions(50).await.unwrap().len(),
        0
    );

    // A subsequent turn completing in the exact same millisecond (or earlier clock) must still
    // surface as unread.
    db.record_turn_completed("sess-fast", Some("agy"), "error", Some("Boom"), 50_000)
        .await
        .expect("second same-ms turn");
    let unread = db.list_unread_attention_sessions(50).await.expect("list2");
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].last_turn_preview.as_deref(), Some("Boom"));
}
