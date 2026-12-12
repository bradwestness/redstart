use super::*;
use sqlx::sqlite::SqlitePoolOptions;

async fn test_pool() -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite");
    sqlx::query(
        "CREATE TABLE fleet_sync_prefs (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            source_host_id TEXT NOT NULL
        )",
    )
    .execute(&pool)
    .await
    .expect("create table");
    pool
}

#[test]
fn all_synced_pref_keys_and_values_strictly_validated() {
    let valid_cases: &[(&str, &[&str], &[&str])] = &[
        (
            "theme",
            &["system", "light", "dark"],
            &["bogus", "DARK", ""],
        ),
        (
            "busy_send_mode",
            &["queue", "interrupt"],
            &["invalid", "steer", ""],
        ),
        (
            "tts_rate",
            &["0.5", "1", "1.25", "2.0"],
            &["NaN", "inf", "-inf", "0.49", "2.01", "", "abc"],
        ),
        ("tts_voice", &["", "Google US English"], &["bad\nvoice"]),
    ];
    for &(key, good, bad) in valid_cases {
        assert!(is_syncable_pref_key(key), "expected {key} to be syncable");
        for v in good {
            assert!(
                is_valid_synced_pref_value(key, v),
                "expected {key}={v:?} to be valid"
            );
        }
        for v in bad {
            assert!(
                !is_valid_synced_pref_value(key, v),
                "expected {key}={v:?} to be rejected"
            );
        }
    }
    assert!(!is_valid_synced_pref_value(
        "tts_voice",
        &"a".repeat(MAX_SYNCED_PREF_VAL_LEN + 1)
    ));

    for key in [
        "concise_mode",
        "enter_to_send",
        "browser_notifications",
        "voice_replies",
        "ptt_auto_send",
        "ptt_raw_audio",
        "tts_auto_speak",
        "tips_enabled",
    ] {
        assert!(is_syncable_pref_key(key), "expected {key} to be syncable");
        assert!(is_valid_synced_pref_value(key, "true"));
        assert!(is_valid_synced_pref_value(key, "false"));
        assert!(!is_valid_synced_pref_value(key, "1"));
        assert!(!is_valid_synced_pref_value(key, "yes"));
        assert!(!is_valid_synced_pref_value(key, ""));
    }

    for key in [
        "tip_hands_free_mode",
        "tip_host_switcher",
        "tip_file_mentions",
        "tip_slash_commands",
        "tip_prompt_queue",
        "tip_diagram_export",
        "tip_git_actions",
    ] {
        assert!(is_syncable_pref_key(key), "expected {key} to be syncable");
        assert!(is_valid_synced_pref_value(key, "active"));
        assert!(is_valid_synced_pref_value(key, "dismissed"));
        assert!(is_valid_synced_pref_value(key, "used"));
        assert!(!is_valid_synced_pref_value(key, "hidden"));
        assert!(!is_valid_synced_pref_value(key, "dismissed\n"));
        assert!(!is_valid_synced_pref_value(key, ""));
    }

    assert!(!is_syncable_pref_key("tip_unknown_feature"));
    assert!(!is_valid_synced_pref_value("tip_unknown_feature", "active"));
}

#[tokio::test]
async fn invalid_non_tip_prefs_rejected_by_upsert_and_lww() {
    let pool = test_pool().await;
    assert!(
        upsert_synced_pref_lww(&pool, "theme", "dark", 100, "host-a")
            .await
            .expect("seed valid theme")
    );
    for (k, v) in [
        ("theme", "bogus"),
        ("busy_send_mode", "invalid"),
        ("voice_replies", "1"),
        ("tts_rate", "NaN"),
        ("tts_voice", "bad\x07voice"),
    ] {
        assert!(
            !upsert_synced_pref_lww(&pool, k, v, 999, "host-z")
                .await
                .expect("lww reject invalid"),
            "expected upsert_synced_pref_lww to reject {k}={v:?}"
        );
        let updates = BTreeMap::from([(k.to_owned(), v.to_owned())]);
        assert!(
            upsert_synced_prefs(&pool, &updates, "host-a")
                .await
                .is_err(),
            "expected upsert_synced_prefs to reject {k}={v:?}"
        );
    }
    let all = list_synced_prefs(&pool).await.expect("list prefs");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].key, "theme");
    assert_eq!(all[0].value, "dark");
}

#[tokio::test]
async fn per_tip_lww_sync_merges_independent_dismissals_and_resets() {
    let pool = test_pool().await;

    assert!(
        upsert_synced_pref_lww(&pool, "tip_hands_free_mode", "used", 100, "host-a")
            .await
            .expect("upsert hands_free_mode")
    );
    assert!(
        upsert_synced_pref_lww(&pool, "tip_host_switcher", "dismissed", 100, "host-b")
            .await
            .expect("upsert host_switcher")
    );
    // Invalid value is rejected without overwriting valid state.
    assert!(
        !upsert_synced_pref_lww(&pool, "tip_hands_free_mode", "bogus", 999, "host-c")
            .await
            .expect("reject bogus")
    );
    // Older timestamp does not overwrite newer state.
    assert!(
        !upsert_synced_pref_lww(&pool, "tip_hands_free_mode", "active", 50, "host-b")
            .await
            .expect("ignore stale reset")
    );
    // Newer Reset Tips timestamp restores "active" across peers.
    assert!(
        upsert_synced_pref_lww(&pool, "tip_hands_free_mode", "active", 200, "host-b")
            .await
            .expect("apply newer reset")
    );
    assert!(
        upsert_synced_pref_lww(&pool, "tips_enabled", "true", 200, "host-b")
            .await
            .expect("apply tips_enabled")
    );

    let all = list_synced_prefs(&pool).await.expect("list prefs");
    let map: std::collections::HashMap<_, _> = all
        .into_iter()
        .map(|p| (p.key, (p.value, p.updated_at)))
        .collect();
    assert_eq!(
        map.get("tip_hands_free_mode"),
        Some(&("active".to_string(), 200))
    );
    assert_eq!(
        map.get("tip_host_switcher"),
        Some(&("dismissed".to_string(), 100))
    );
    assert_eq!(map.get("tips_enabled"), Some(&("true".to_string(), 200)));
}

#[test]
fn dismissed_update_version_strictly_validated() {
    assert!(is_syncable_pref_key("dismissed_update_version"));
    assert!(is_valid_synced_pref_value("dismissed_update_version", ""));
    assert!(is_valid_synced_pref_value(
        "dismissed_update_version",
        "0.3.1"
    ));
    assert!(is_valid_synced_pref_value(
        "dismissed_update_version",
        "0.4.0-beta.1+build.2"
    ));
    assert!(!is_valid_synced_pref_value(
        "dismissed_update_version",
        "v0.3.1"
    ));
    assert!(!is_valid_synced_pref_value(
        "dismissed_update_version",
        "../0.3.1"
    ));
    assert!(!is_valid_synced_pref_value(
        "dismissed_update_version",
        "<script>"
    ));
    assert!(!is_valid_synced_pref_value(
        "dismissed_update_version",
        &"1".repeat(65)
    ));
}
