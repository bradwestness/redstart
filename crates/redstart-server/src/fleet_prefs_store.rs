use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::fleet_store::now_epoch_secs;

pub const MAX_SYNCED_PREFS: usize = 32;
pub const MAX_SYNCED_PREF_VAL_LEN: usize = 256;
pub const MAX_TOMBSTONES: usize = 512;

/// Allowlisted UI, voice, and feature-discovery nudge preference keys eligible for peer-to-peer LWW sync.
pub const SYNCABLE_PREF_KEYS: &[&str] = &[
    "theme",
    "busy_send_mode",
    "concise_mode",
    "enter_to_send",
    "browser_notifications",
    "voice_replies",
    "ptt_auto_send",
    "ptt_raw_audio",
    "tts_voice",
    "tts_rate",
    "tts_auto_speak",
    "tips_enabled",
    "tip_hands_free_mode",
    "tip_host_switcher",
    "tip_file_mentions",
    "tip_slash_commands",
    "tip_prompt_queue",
    "tip_diagram_export",
    "tip_git_actions",
    "dismissed_update_version",
    "auto_archive_days",
];

/// A single timestamped LWW preference entry synced across hosts and clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedPrefEntry {
    pub key: String,
    pub value: String,
    pub updated_at: i64,
    pub source_host_id: String,
}

/// A deletion tombstone for LWW peer sync (`kind`: `"memory"` or `"bookmark"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTombstone {
    pub kind: String,
    pub item_key: String,
    pub deleted_at: i64,
    pub source_host_id: String,
}

/// Creates `fleet_sync_prefs` and `fleet_sync_tombstones` tables.
pub async fn migrate_fleet_sync_tables(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS fleet_sync_prefs (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            source_host_id TEXT NOT NULL
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS fleet_sync_tombstones (
            kind TEXT NOT NULL,
            item_key TEXT NOT NULL,
            deleted_at INTEGER NOT NULL,
            source_host_id TEXT NOT NULL,
            PRIMARY KEY (kind, item_key)
        )",
    )
    .execute(pool)
    .await?;
    crate::mcp_watch::migrate_threshold_watches_table(pool).await?;
    crate::mcp_team::migrate_blackboard_table(pool).await?;
    crate::mcp_hub_store::migrate_mcp_hub_tables(pool).await?;
    let _ = crate::mcp_hub_store::refresh_hub_attach_cache(pool).await;
    Ok(())
}

/// Returns whether a preference key is allowlisted for cross-host LWW sync.
#[must_use]
pub fn is_syncable_pref_key(key: &str) -> bool {
    SYNCABLE_PREF_KEYS.contains(&key)
}

/// Validates a synced preference value for its key.
#[must_use]
pub fn is_valid_synced_pref_value(key: &str, value: &str) -> bool {
    if !is_syncable_pref_key(key)
        || value.len() > MAX_SYNCED_PREF_VAL_LEN
        || value.chars().any(char::is_control)
    {
        return false;
    }
    match key {
        "theme" => matches!(value, "system" | "light" | "dark"),
        "busy_send_mode" => matches!(value, "queue" | "interrupt"),
        "concise_mode"
        | "enter_to_send"
        | "browser_notifications"
        | "voice_replies"
        | "ptt_auto_send"
        | "ptt_raw_audio"
        | "tts_auto_speak"
        | "tips_enabled" => matches!(value, "true" | "false"),
        "tts_rate" => value
            .parse::<f64>()
            .is_ok_and(|r| r.is_finite() && (0.5..=2.0).contains(&r)),
        "tts_voice" => true,
        "dismissed_update_version" => {
            value.is_empty()
                || (value.len() <= 64
                    && value.as_bytes().first().is_some_and(u8::is_ascii_digit)
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')))
        }
        "auto_archive_days" => matches!(value, "0" | "7" | "14" | "30"),
        k if k.starts_with("tip_") => matches!(value, "active" | "dismissed" | "used"),
        _ => false,
    }
}

/// Returns whether at least one trusted fleet peer or non-self saved host bookmark exists.
pub async fn has_multiple_hosts(pool: &SqlitePool, self_host_id: &str) -> bool {
    let has_peers = crate::fleet_store::list_fleet_peers(pool)
        .await
        .is_ok_and(|p| !p.is_empty());
    if has_peers {
        return true;
    }
    crate::host_bookmarks::list_saved_hosts(pool)
        .await
        .is_ok_and(|hosts| {
            hosts
                .iter()
                .any(|h| h.host_id.as_deref().is_none_or(|id| id != self_host_id))
        })
}

/// Lists all synced UI/voice preferences ordered by key.
pub async fn list_synced_prefs(pool: &SqlitePool) -> Result<Vec<SyncedPrefEntry>> {
    let mut conn = pool.acquire().await?;
    list_synced_prefs_on(&mut conn).await
}

pub(crate) async fn list_synced_prefs_on(
    conn: &mut SqliteConnection,
) -> Result<Vec<SyncedPrefEntry>> {
    let rows = sqlx::query(
        "SELECT key, value, updated_at, source_host_id
         FROM fleet_sync_prefs
         ORDER BY key ASC
         LIMIT ?",
    )
    .bind(i64::try_from(MAX_SYNCED_PREFS).unwrap_or(32))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| SyncedPrefEntry {
            key: row.get("key"),
            value: row.get("value"),
            updated_at: row.get("updated_at"),
            source_host_id: row.get("source_host_id"),
        })
        .collect())
}

/// Writes allowlisted UI/voice preferences with current timestamp and `source_host_id`.
pub async fn upsert_synced_prefs(
    pool: &SqlitePool,
    updates: &BTreeMap<String, String>,
    source_host_id: &str,
) -> Result<Vec<SyncedPrefEntry>> {
    let now = now_epoch_secs();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (key, value) in updates {
        let k = key.trim();
        if !is_syncable_pref_key(k) {
            bail!("unsupported synced preference key: {k}");
        }
        let v = value.trim();
        if !is_valid_synced_pref_value(k, v) {
            bail!("invalid synced preference value for {k}");
        }
        let existing_updated: Option<i64> =
            sqlx::query_scalar("SELECT updated_at FROM fleet_sync_prefs WHERE key = ?")
                .bind(k)
                .fetch_optional(&mut *tx)
                .await?;
        let effective_now = existing_updated.map_or(now, |u| now.max(u.saturating_add(1)));
        upsert_synced_pref_lww_on(&mut tx, k, v, effective_now, source_host_id).await?;
    }
    let out = list_synced_prefs_on(&mut tx).await?;
    tx.commit().await?;
    Ok(out)
}

/// Applies a single LWW preference update if `(updated_at, source_host_id)` wins.
pub async fn upsert_synced_pref_lww(
    pool: &SqlitePool,
    key: &str,
    value: &str,
    updated_at: i64,
    source_host_id: &str,
) -> Result<bool> {
    let mut conn = pool.acquire().await?;
    upsert_synced_pref_lww_on(&mut conn, key, value, updated_at, source_host_id).await
}

pub(crate) async fn upsert_synced_pref_lww_on(
    conn: &mut SqliteConnection,
    key: &str,
    value: &str,
    updated_at: i64,
    source_host_id: &str,
) -> Result<bool> {
    if !is_syncable_pref_key(key) || !is_valid_synced_pref_value(key, value) {
        return Ok(false);
    }
    let res = sqlx::query(
        "INSERT INTO fleet_sync_prefs (key, value, updated_at, source_host_id)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET
            value = excluded.value,
            updated_at = excluded.updated_at,
            source_host_id = excluded.source_host_id
         WHERE excluded.updated_at > fleet_sync_prefs.updated_at
            OR (excluded.updated_at = fleet_sync_prefs.updated_at
                AND excluded.source_host_id > fleet_sync_prefs.source_host_id)",
    )
    .bind(key)
    .bind(value)
    .bind(updated_at)
    .bind(source_host_id)
    .execute(&mut *conn)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Records a deletion tombstone for LWW peer sync (`kind`: `"memory"` or `"bookmark"`).
pub async fn record_sync_tombstone(
    pool: &SqlitePool,
    kind: &str,
    item_key: &str,
    deleted_at: i64,
    source_host_id: &str,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    record_sync_tombstone_on(&mut tx, kind, item_key, deleted_at, source_host_id).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn record_sync_tombstone_on(
    conn: &mut SqliteConnection,
    kind: &str,
    item_key: &str,
    deleted_at: i64,
    source_host_id: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO fleet_sync_tombstones (kind, item_key, deleted_at, source_host_id)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(kind, item_key) DO UPDATE SET
            deleted_at = excluded.deleted_at,
            source_host_id = excluded.source_host_id
         WHERE excluded.deleted_at > fleet_sync_tombstones.deleted_at
            OR (excluded.deleted_at = fleet_sync_tombstones.deleted_at
                AND excluded.source_host_id > fleet_sync_tombstones.source_host_id)",
    )
    .bind(kind)
    .bind(item_key)
    .bind(deleted_at)
    .bind(source_host_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM fleet_sync_tombstones
         WHERE rowid NOT IN (
            SELECT rowid FROM fleet_sync_tombstones
            ORDER BY deleted_at DESC
            LIMIT ?
         )",
    )
    .bind(i64::try_from(MAX_TOMBSTONES).unwrap_or(512))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Clears any matching local tombstones for a recreated item and returns an effective `updated_at`
/// strictly newer than any cleared tombstone so same-second recreates survive peer LWW sync.
pub(crate) async fn bump_and_clear_tombstone_on(
    conn: &mut SqliteConnection,
    kind: &str,
    exact_key: &str,
    case_insensitive_key: Option<&str>,
    now: i64,
) -> Result<i64> {
    let max_deleted: Option<i64> = if let Some(ci_key) = case_insensitive_key {
        let deleted: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(deleted_at) FROM fleet_sync_tombstones
             WHERE kind = ? AND (item_key = ? OR LOWER(item_key) = LOWER(?))",
        )
        .bind(kind)
        .bind(exact_key)
        .bind(ci_key)
        .fetch_optional(&mut *conn)
        .await?
        .flatten();
        sqlx::query(
            "DELETE FROM fleet_sync_tombstones
             WHERE kind = ? AND (item_key = ? OR LOWER(item_key) = LOWER(?))",
        )
        .bind(kind)
        .bind(exact_key)
        .bind(ci_key)
        .execute(&mut *conn)
        .await?;
        deleted
    } else {
        let deleted: Option<i64> = sqlx::query_scalar(
            "SELECT deleted_at FROM fleet_sync_tombstones WHERE kind = ? AND item_key = ?",
        )
        .bind(kind)
        .bind(exact_key)
        .fetch_optional(&mut *conn)
        .await?;
        sqlx::query("DELETE FROM fleet_sync_tombstones WHERE kind = ? AND item_key = ?")
            .bind(kind)
            .bind(exact_key)
            .execute(&mut *conn)
            .await?;
        deleted
    };
    Ok(max_deleted.map_or(now, |d| now.max(d.saturating_add(1))))
}

/// Lists recent deletion tombstones for LWW peer sync.
pub async fn list_sync_tombstones(pool: &SqlitePool) -> Result<Vec<SyncTombstone>> {
    let mut conn = pool.acquire().await?;
    list_sync_tombstones_on(&mut conn).await
}

pub(crate) async fn list_sync_tombstones_on(
    conn: &mut SqliteConnection,
) -> Result<Vec<SyncTombstone>> {
    let rows = sqlx::query(
        "SELECT kind, item_key, deleted_at, source_host_id
         FROM fleet_sync_tombstones
         ORDER BY deleted_at DESC
         LIMIT ?",
    )
    .bind(i64::try_from(MAX_TOMBSTONES).unwrap_or(512))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| SyncTombstone {
            kind: row.get("kind"),
            item_key: row.get("item_key"),
            deleted_at: row.get("deleted_at"),
            source_host_id: row.get("source_host_id"),
        })
        .collect())
}

#[cfg(test)]
#[path = "fleet_prefs_store_tests.rs"]
mod tests;
