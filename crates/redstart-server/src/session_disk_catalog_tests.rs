use super::*;
use sqlx::Executor;

#[test]
fn collects_gemini_disk_sessions_handles_multipart_content_and_mtime_freshness() {
    let root =
        std::env::temp_dir().join(format!("redstart-gemini-disk-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let chats = root.join("tmp").join("my-repo").join("chats");
    fs::create_dir_all(&chats).unwrap();
    fs::write(
        root.join("projects.json"),
        r#"{"projects":{"/work/my-repo":"my-repo"}}"#,
    )
    .unwrap();

    // Multi-part content array: element 0 is <session_context>, element 1 is real prompt.
    // Also header startTime is old, so updatedAt must advance at least to file mtime.
    fs::write(
        chats.join("session-2026-12-10T23-00-aaaa.jsonl"),
        concat!(
            r#"{"sessionId":"gem-1","startTime":"2020-01-01T00:00:00Z","lastUpdated":"2020-01-01T00:00:00Z","kind":"main"}"#,
            "\n",
            r#"{"type":"user","content":[{"text":"<session_context>\nGemini CLI\n</session_context>"},{"text":"Refactor parser\nsecond line"}]}"#,
            "\n"
        ),
    )
    .unwrap();

    // Empty session (only <session_context>, no real prompt) -> skipped
    fs::write(
        chats.join("session-2026-12-10T23-01-bbbb.jsonl"),
        concat!(
            r#"{"sessionId":"gem-empty","startTime":"2026-12-10T23:01:00Z","kind":"main"}"#,
            "\n",
            r#"{"type":"user","content":[{"text":"<session_context>\nOnly context\n</session_context>"}]}"#,
            "\n"
        ),
    )
    .unwrap();

    // Subagent session -> skipped
    fs::write(
        chats.join("session-2026-12-10T23-02-cccc.jsonl"),
        concat!(
            r#"{"sessionId":"gem-sub","startTime":"2026-12-10T23:02:00Z","kind":"subagent"}"#,
            "\n",
            r#"{"type":"user","content":[{"text":"Subagent task"}]}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = collect_gemini_disk_sessions_from(&root);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["sessionId"], "gem-1");
    assert_eq!(sessions[0]["cwd"], "/work/my-repo");
    assert_eq!(sessions[0]["title"], "Refactor parser");
    let ts = sessions[0]["updatedAt"].as_i64().expect("epoch secs");
    assert!(
        ts > 1_700_000_000,
        "updatedAt should reflect current mtime rather than frozen 2020 startTime, got {ts}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn collects_opencode_disk_cwd_hints_excluding_child_sessions() {
    let root = std::env::temp_dir().join(format!(
        "redstart-opencode-disk-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let repo_a = root.join("repo-a");
    let repo_b = root.join("repo-b");
    fs::create_dir_all(&repo_a).unwrap();
    fs::create_dir_all(&repo_b).unwrap();
    let db_path = root.join("opencode.db");

    let opts = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true);
    let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
    conn.execute(
        "CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, time_updated INTEGER)",
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO session VALUES ('s1', NULL, ?, 100)")
        .bind(repo_a.to_str().unwrap())
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session VALUES ('s2', 's1', ?, 200)")
        .bind(repo_b.to_str().unwrap())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let hints = collect_opencode_cwd_hints_from(&db_path).await;
    assert_eq!(hints, vec![repo_a.to_string_lossy().into_owned()]);
    let _ = fs::remove_dir_all(&root);
}
