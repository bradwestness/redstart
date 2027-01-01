use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redstart_server::db::ServerDb;
use redstart_server::db_maintenance::{
    RetentionPolicy, prune_expired_uploads, run_db_maintenance, run_db_maintenance_with_live_check,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

#[tokio::test]
async fn compacts_old_completed_tool_raw_json_while_preserving_pinned_and_recent() {
    let db = ServerDb::open_in_memory().await.expect("open in-memory db");
    let now = 2_000_000_000i64;
    let old_ts = now - 45 * 86_400;
    let recent_ts = now - 5 * 86_400;

    db.upsert_meta("s-pinned", Some(true), Some(false), Some("Pinned"), None)
        .await
        .expect("pin meta");
    sqlx::query(
        "INSERT INTO session_events (session_id, item_key, kind, tool_call_id, title, status, body, raw_json, created_at, updated_at)
         VALUES
           ('s-pinned',   'tool:1', 'tool', '1', 'Build', 'completed', 'ok', '{\"big\":1}', ?, ?),
           ('s-unpinned', 'tool:2', 'tool', '2', 'Build', 'completed', 'ok', '{\"big\":2}', ?, ?),
           ('s-unpinned', 'tool:3', 'tool', '3', 'Run',   'in_progress', '', '{\"live\":3}', ?, ?),
           ('s-unpinned', 'tool:4', 'tool', '4', 'Test',  'completed', 'ok', '{\"new\":4}', ?, ?),
           ('s-unpinned', 'elic:1', 'elicitation', NULL, 'Ask', 'completed', '', '{\"form\":1}', ?, ?)",
    )
    .bind(old_ts)
    .bind(old_ts)
    .bind(old_ts)
    .bind(old_ts)
    .bind(old_ts)
    .bind(old_ts)
    .bind(recent_ts)
    .bind(recent_ts)
    .bind(old_ts)
    .bind(old_ts)
    .execute(db.pool())
    .await
    .expect("seed events");

    let policy = RetentionPolicy {
        raw_json_retention_days: 30,
        session_retention_days: 0,
        upload_retention_days: 0,
        sweep_interval_secs: 86_400,
    };
    let report = run_db_maintenance(&db, &policy, &HashSet::new(), now)
        .await
        .expect("maintenance");
    assert_eq!(report.compacted_tool_rows, 1);

    let compacted_raw: Option<String> = sqlx::query_scalar(
        "SELECT raw_json FROM session_events WHERE session_id = 's-unpinned' AND item_key = 'tool:2'",
    )
    .fetch_one(db.pool())
    .await
    .expect("read tool:2");
    assert!(compacted_raw.is_none());

    for (sid, key) in [
        ("s-pinned", "tool:1"),
        ("s-unpinned", "tool:3"),
        ("s-unpinned", "tool:4"),
        ("s-unpinned", "elic:1"),
    ] {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT raw_json FROM session_events WHERE session_id = ? AND item_key = ?",
        )
        .bind(sid)
        .bind(key)
        .fetch_one(db.pool())
        .await
        .expect("read preserved row");
        assert!(raw.is_some(), "expected {sid}/{key} raw_json preserved");
    }
}

#[tokio::test]
async fn prunes_expired_unpinned_sessions_but_protects_pinned_active_and_mixed() {
    let db = ServerDb::open_in_memory().await.expect("open in-memory db");
    let now = 2_000_000_000i64;
    let old_ts = now - 120 * 86_400;
    let recent_ts = now - 2 * 86_400;

    for sid in ["s-expire", "s-pinned", "s-active", "s-mixed", "s-client"] {
        sqlx::query(
            "INSERT INTO session_events (session_id, item_key, kind, body, created_at, updated_at)
             VALUES (?, 'msg:old', 'user', 'hello world', ?, ?)",
        )
        .bind(sid)
        .bind(old_ts)
        .bind(old_ts)
        .execute(db.pool())
        .await
        .expect("seed old event");
        db.index_turn(sid, "user", "hello world")
            .await
            .expect("fts");
    }
    sqlx::query(
        "INSERT INTO session_events (session_id, item_key, kind, body, created_at, updated_at)
         VALUES ('s-mixed', 'msg:new', 'agent', 'fresh reply', ?, ?)",
    )
    .bind(recent_ts)
    .bind(recent_ts)
    .execute(db.pool())
    .await
    .expect("seed recent event");

    sqlx::query(
        "INSERT INTO session_meta (session_id, pinned, archived, title, updated_at)
         VALUES ('s-expire', 0, 1, 'Old', ?), ('s-pinned', 1, 0, 'Keep', ?)",
    )
    .bind(old_ts)
    .bind(old_ts)
    .execute(db.pool())
    .await
    .expect("seed meta");

    sqlx::query(
        "INSERT INTO client_state (key, value, updated_at) VALUES ('active_session_id', 's-client', ?)",
    )
    .bind(old_ts)
    .execute(db.pool())
    .await
    .expect("seed client_state");

    let mut active = HashSet::new();
    active.insert("s-active".to_owned());
    let policy = RetentionPolicy {
        raw_json_retention_days: 0,
        session_retention_days: 90,
        upload_retention_days: 0,
        sweep_interval_secs: 86_400,
    };
    let report = run_db_maintenance(&db, &policy, &active, now)
        .await
        .expect("prune");
    assert_eq!(report.pruned_sessions, 1);
    assert_eq!(report.pruned_events, 1);

    let remaining_expire: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_events WHERE session_id = 's-expire'")
            .fetch_one(db.pool())
            .await
            .expect("count expire");
    assert_eq!(remaining_expire, 0);

    let fts_expire: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_turns_fts WHERE session_id = 's-expire'")
            .fetch_one(db.pool())
            .await
            .expect("count fts");
    assert_eq!(fts_expire, 0);

    for sid in ["s-pinned", "s-active", "s-mixed", "s-client"] {
        let cnt: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM session_events WHERE session_id = ?")
                .bind(sid)
                .fetch_one(db.pool())
                .await
                .expect("count survived");
        assert!(cnt >= 1, "expected {sid} to survive pruning");
    }
}

#[tokio::test]
async fn prune_expired_uploads_removes_old_files_and_skips_directories_and_symlinks() {
    let dir = std::env::temp_dir().join(format!(
        "redstart-upload-prune-test-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    ));
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");

    let file_a = dir.join("old.png");
    tokio::fs::write(&file_a, b"data").await.expect("write");

    let sub = dir.join("nested");
    tokio::fs::create_dir_all(&sub).await.expect("mkdir sub");

    #[cfg(unix)]
    let link_target = dir.join("nested").join("keep-target.txt");
    #[cfg(unix)]
    let symlink_path = dir.join("old-link.txt");
    #[cfg(unix)]
    {
        tokio::fs::write(&link_target, b"target")
            .await
            .expect("write target");
        std::os::unix::fs::symlink(&link_target, &symlink_path).expect("symlink");
    }

    let future_now = SystemTime::now() + Duration::from_hours(45 * 24);
    let removed = prune_expired_uploads(&dir, 30, future_now).await;
    assert_eq!(removed, 1);
    assert!(!file_a.exists());
    assert!(sub.exists());
    #[cfg(unix)]
    {
        assert!(symlink_path.symlink_metadata().is_ok());
        assert!(link_target.exists());
    }

    let file_b = dir.join("keep.png");
    tokio::fs::write(&file_b, b"data").await.expect("write b");
    assert_eq!(prune_expired_uploads(&dir, 0, future_now).await, 0);
    assert!(file_b.exists());

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[tokio::test]
async fn live_check_protects_newly_active_session_from_compaction_and_pruning() {
    let db = ServerDb::open_in_memory().await.expect("open in-memory db");
    let now = 2_000_000_000i64;
    let old_ts = now - 120 * 86_400;

    for sid in [
        "s-live-race",
        "s-expired",
        "s-reused-sched",
        "s-client-last",
    ] {
        sqlx::query(
            "INSERT INTO session_events (session_id, item_key, kind, tool_call_id, title, status, body, raw_json, created_at, updated_at)
             VALUES (?, 'tool:1', 'tool', '1', 'Run', 'completed', 'ok', '{\"k\":1}', ?, ?)",
        )
        .bind(sid)
        .bind(old_ts)
        .bind(old_ts)
        .execute(db.pool())
        .await
        .expect("seed event");
    }
    sqlx::query(
        "INSERT INTO scheduled_tasks (id, name, cron_expr, prompt, cwd, reuse_session, last_session_id, enabled, created_at, updated_at)
         VALUES ('t-1', 'Nightly', '0 3 * * *', 'check', '/tmp', 1, 's-reused-sched', 1, ?, ?)",
    )
    .bind(old_ts)
    .bind(old_ts)
    .execute(db.pool())
    .await
    .expect("seed reusable schedule");
    sqlx::query(
        "INSERT INTO client_state (key, value, updated_at) VALUES ('last_session:agy', 's-client-last', ?)",
    )
    .bind(old_ts)
    .execute(db.pool())
    .await
    .expect("seed last_session");

    let policy = RetentionPolicy {
        raw_json_retention_days: 30,
        session_retention_days: 90,
        upload_retention_days: 0,
        sweep_interval_secs: 86_400,
    };

    // Empty initial active_session_ids snapshot, but live callback reports `s-live-race` active.
    let report = run_db_maintenance_with_live_check(&db, &policy, &HashSet::new(), now, |sid| {
        sid == "s-live-race"
    })
    .await
    .expect("maintenance with live check");

    assert_eq!(report.compacted_tool_rows, 1);
    assert_eq!(report.pruned_sessions, 1);

    for protected_sid in ["s-live-race", "s-reused-sched", "s-client-last"] {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT raw_json FROM session_events WHERE session_id = ? AND item_key = 'tool:1'",
        )
        .bind(protected_sid)
        .fetch_one(db.pool())
        .await
        .expect("protected session survived");
        assert!(
            raw.is_some(),
            "expected {protected_sid} raw_json to be preserved"
        );
    }

    let expired_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_events WHERE session_id = 's-expired'")
            .fetch_one(db.pool())
            .await
            .expect("count expired");
    assert_eq!(expired_count, 0);
}

#[tokio::test]
async fn legacy_auto_vacuum_migration_persists_incremental_mode_across_pooled_connections() {
    let db_path = std::env::temp_dir().join(format!(
        "redstart-legacy-vacuum-{}-{}.db",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = tokio::fs::remove_file(&db_path).await;

    // Create a legacy DB explicitly with auto_vacuum = NONE and populate > 512 freelist pages.
    {
        let opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let setup_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("create legacy db");
        sqlx::query("PRAGMA auto_vacuum = NONE")
            .execute(&setup_pool)
            .await
            .expect("disable auto_vacuum");
        sqlx::query("CREATE TABLE legacy_junk (id INTEGER PRIMARY KEY, blob TEXT)")
            .execute(&setup_pool)
            .await
            .expect("create junk table");
        let payload = "x".repeat(4000);
        let mut tx = setup_pool.begin().await.expect("begin seed");
        for _ in 0..700 {
            sqlx::query("INSERT INTO legacy_junk (blob) VALUES (?)")
                .bind(&payload)
                .execute(&mut *tx)
                .await
                .expect("insert junk");
        }
        tx.commit().await.expect("commit seed");
        sqlx::query("DELETE FROM legacy_junk")
            .execute(&setup_pool)
            .await
            .expect("delete junk to build freelist");
        sqlx::query("DROP TABLE legacy_junk")
            .execute(&setup_pool)
            .await
            .expect("drop junk");
        setup_pool.close().await;
    }

    // Open with multi-connection ServerDb::open (4 connections).
    let db = ServerDb::open(&db_path).await.expect("open server db");
    let freelist_before: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(db.pool())
        .await
        .expect("freelist before");
    assert!(
        freelist_before >= 512,
        "expected >= 512 freelist pages, got {freelist_before}"
    );

    // Warm up other pooled connections concurrently to exercise the 4-connection pool.
    let policy = RetentionPolicy {
        raw_json_retention_days: 0,
        session_retention_days: 0,
        upload_retention_days: 0,
        sweep_interval_secs: 86_400,
    };
    let report = run_db_maintenance(&db, &policy, &HashSet::new(), 2_000_000_000)
        .await
        .expect("run maintenance");
    assert!(report.reclaimed_pages);
    drop(db);

    // Verify from a brand-new connection that auto_vacuum = 2 (INCREMENTAL) persisted in the header.
    let verify_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(&db_path))
        .await
        .expect("reopen db");
    let persisted_mode: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&verify_pool)
        .await
        .expect("read auto_vacuum");
    verify_pool.close().await;
    assert_eq!(
        persisted_mode, 2,
        "legacy DB must migrate on-disk header to auto_vacuum = INCREMENTAL (2)"
    );

    let _ = tokio::fs::remove_file(&db_path).await;
    let _ = tokio::fs::remove_file(db_path.with_extension("db-wal")).await;
    let _ = tokio::fs::remove_file(db_path.with_extension("db-shm")).await;
}

#[tokio::test]
async fn legacy_0_12_sqlite_schema_migrates_without_data_loss() {
    let db_path = std::env::temp_dir().join(format!(
        "redstart-legacy-schema-{}-{}.db",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = tokio::fs::remove_file(&db_path).await;

    // Seed a minimal legacy pre-1.0 SQLite schema (before newer tables/columns existed).
    {
        let opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("create legacy db");
        sqlx::query(
            "CREATE TABLE session_meta (
                session_id TEXT PRIMARY KEY,
                pinned INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0,
                title TEXT,
                cwd TEXT,
                updated_at INTEGER NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .expect("create legacy session_meta");
        sqlx::query(
            "INSERT INTO session_meta (session_id, pinned, archived, title, cwd, updated_at)
             VALUES ('s-legacy', 1, 0, 'Pre-1.0 Session', '/tmp/repo', 1700000000)",
        )
        .execute(&pool)
        .await
        .expect("seed legacy session_meta");
        sqlx::query(
            "CREATE TABLE client_state (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .expect("create legacy client_state");
        sqlx::query(
            "INSERT INTO client_state (key, value, updated_at)
             VALUES ('theme', 'dark', 1700000000)",
        )
        .execute(&pool)
        .await
        .expect("seed legacy client_state");
        pool.close().await;
    }

    let db = ServerDb::open(&db_path).await.expect("migrate legacy db");
    let title: Option<String> =
        sqlx::query_scalar("SELECT title FROM session_meta WHERE session_id = 's-legacy'")
            .fetch_one(db.pool())
            .await
            .expect("read migrated session_meta");
    assert_eq!(title.as_deref(), Some("Pre-1.0 Session"));

    let pinned: i64 =
        sqlx::query_scalar("SELECT pinned FROM session_meta WHERE session_id = 's-legacy'")
            .fetch_one(db.pool())
            .await
            .expect("read migrated pinned");
    assert_eq!(pinned, 1);

    let theme: String = sqlx::query_scalar("SELECT value FROM client_state WHERE key = 'theme'")
        .fetch_one(db.pool())
        .await
        .expect("read migrated client_state");
    assert_eq!(theme, "dark");

    // Verify post-migration tables exist and are queryable.
    let events_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_events")
        .fetch_one(db.pool())
        .await
        .expect("session_events table migrated");
    assert_eq!(events_count, 0);

    drop(db);
    let _ = tokio::fs::remove_file(&db_path).await;
    let _ = tokio::fs::remove_file(db_path.with_extension("db-wal")).await;
    let _ = tokio::fs::remove_file(db_path.with_extension("db-shm")).await;
}
