use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection};

use crate::db::ServerDb;
use crate::fleet_prefs_store::{
    MAX_SYNCED_PREFS, MAX_TOMBSTONES, SyncTombstone, SyncedPrefEntry, list_sync_tombstones_on,
    list_synced_prefs_on, record_sync_tombstone_on, upsert_synced_pref_lww_on,
};
use crate::fleet_store::now_epoch_secs;
use crate::host_bookmarks::{SavedHostBookmark, list_saved_hosts_on, normalize_host_bookmark_urls};

const MAX_SYNC_MEMORIES: usize = 500;
const MAX_SYNC_BOOKMARKS: usize = 64;
const MAX_MEMORY_CONTENT_BYTES: usize = 32 * 1024;
const MAX_MEMORY_KEY_LEN: usize = 128;

/// A `global`-scoped agent memory entry carried in a peer-to-peer LWW sync bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedGlobalMemory {
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Lightweight LWW peer-to-peer sync bundle (strictly token-free).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FleetSyncBundle {
    pub source_host_id: String,
    pub exported_at: i64,
    #[serde(default)]
    pub global_memories: Vec<SyncedGlobalMemory>,
    #[serde(default)]
    pub saved_hosts: Vec<SavedHostBookmark>,
    #[serde(default)]
    pub prefs: Vec<SyncedPrefEntry>,
    #[serde(default)]
    pub tombstones: Vec<SyncTombstone>,
}

/// Counts of items applied from a remote sync bundle.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FleetSyncMergeStats {
    pub memories_applied: usize,
    pub memories_deleted: usize,
    pub bookmarks_applied: usize,
    pub bookmarks_deleted: usize,
    pub prefs_applied: usize,
}

/// Response returned by `POST /api/fleet/sync/exchange`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetSyncExchangeResponse {
    pub merged: FleetSyncMergeStats,
    pub bundle: FleetSyncBundle,
}

/// Collects local global memories, token-free bookmarks, shared prefs, and tombstones
/// within a single SQLite read transaction for snapshot consistency.
pub async fn collect_local_sync_bundle(
    db: &ServerDb,
    self_host_id: &str,
) -> Result<FleetSyncBundle> {
    let mut tx = db.pool().begin().await?;
    let global_memories = list_global_memories_for_sync_on(&mut tx).await?;
    let saved_hosts = list_saved_hosts_on(&mut tx).await?;
    let prefs = list_synced_prefs_on(&mut tx).await?;
    let tombstones = list_sync_tombstones_on(&mut tx).await?;
    tx.commit().await?;
    Ok(FleetSyncBundle {
        source_host_id: self_host_id.to_owned(),
        exported_at: now_epoch_secs(),
        global_memories,
        saved_hosts,
        prefs,
        tombstones,
    })
}

async fn list_global_memories_for_sync_on(
    conn: &mut SqliteConnection,
) -> Result<Vec<SyncedGlobalMemory>> {
    let rows = sqlx::query(
        "SELECT key, content, tags, created_at, updated_at
         FROM agent_memories
         WHERE scope = 'global'
         ORDER BY updated_at DESC, key ASC
         LIMIT ?",
    )
    .bind(i64::try_from(MAX_SYNC_MEMORIES).unwrap_or(500))
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let tags_raw: String = row.get("tags");
            let tags = tags_raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            SyncedGlobalMemory {
                key: row.get("key"),
                content: row.get("content"),
                tags,
                created_at: row.get("created_at"),
                updated_at: row.get("updated_at"),
            }
        })
        .collect())
}

/// Deterministically merges a remote peer's `FleetSyncBundle` into local SQLite via LWW
/// inside a single `BEGIN IMMEDIATE` write transaction.
///
/// Equal-timestamp conflicts on global memories and bookmarks are broken deterministically
/// via lexicographical row-value ordering (a commutative, associative, idempotent join-semilattice)
/// so all peers converge identically across multi-hop topologies.
pub async fn merge_remote_sync_bundle(
    db: &ServerDb,
    remote: &FleetSyncBundle,
) -> Result<FleetSyncMergeStats> {
    let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
    let mut stats = FleetSyncMergeStats::default();

    // 1. Apply remote tombstones first so deletions beat stale older entries.
    for tomb in remote.tombstones.iter().take(MAX_TOMBSTONES) {
        apply_remote_tombstone(&mut tx, tomb, &mut stats).await?;
    }

    // 2. Merge global memories by `(updated_at, content, tags)` (skipping tombstoned keys).
    for mem in remote.global_memories.iter().take(MAX_SYNC_MEMORIES) {
        if merge_global_memory(&mut tx, mem).await? {
            stats.memories_applied += 1;
        }
    }

    // 3. Merge saved host bookmarks (re-validating every URL; zero tokens ever synced).
    for bm in remote.saved_hosts.iter().take(MAX_SYNC_BOOKMARKS) {
        if merge_saved_bookmark(&mut tx, bm).await? {
            stats.bookmarks_applied += 1;
        }
    }

    // 4. Merge allowlisted UI & voice preferences by `(updated_at, source_host_id)`.
    for pref in remote.prefs.iter().take(MAX_SYNCED_PREFS) {
        let key = pref.key.trim();
        let val = pref.value.trim();
        if upsert_synced_pref_lww_on(
            &mut tx,
            key,
            val,
            pref.updated_at,
            pref.source_host_id.trim(),
        )
        .await?
        {
            stats.prefs_applied += 1;
            if key == "busy_send_mode"
                && let Some(mode) = crate::db_types::normalize_busy_send_mode(val)
            {
                sqlx::query(
                    "INSERT INTO client_state (key, value, updated_at)
                     VALUES ('busy_send_mode', ?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET
                        value = excluded.value,
                        updated_at = excluded.updated_at",
                )
                .bind(mode)
                .bind(now_epoch_secs())
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    tx.commit().await?;
    Ok(stats)
}

async fn apply_remote_tombstone(
    conn: &mut SqliteConnection,
    tomb: &SyncTombstone,
    stats: &mut FleetSyncMergeStats,
) -> Result<()> {
    let key = tomb.item_key.trim();
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Ok(());
    }
    match tomb.kind.as_str() {
        "memory" => {
            record_sync_tombstone_on(
                &mut *conn,
                "memory",
                key,
                tomb.deleted_at,
                tomb.source_host_id.trim(),
            )
            .await?;
            let res = sqlx::query(
                "DELETE FROM agent_memories
                 WHERE scope = 'global' AND key = ? AND updated_at <= ?",
            )
            .bind(key)
            .bind(tomb.deleted_at)
            .execute(&mut *conn)
            .await?;
            if res.rows_affected() > 0 {
                stats.memories_deleted += 1;
            }
        }
        "bookmark" => {
            record_sync_tombstone_on(
                &mut *conn,
                "bookmark",
                key,
                tomb.deleted_at,
                tomb.source_host_id.trim(),
            )
            .await?;
            let res = sqlx::query(
                "DELETE FROM saved_hosts WHERE (id = ? OR LOWER(ws_url) = LOWER(?)) AND updated_at <= ?",
            )
            .bind(key)
            .bind(key)
            .bind(tomb.deleted_at)
            .execute(&mut *conn)
            .await?;
            if res.rows_affected() > 0 {
                stats.bookmarks_deleted += 1;
            }
        }
        _ => {}
    }
    Ok(())
}

async fn merge_global_memory(
    conn: &mut SqliteConnection,
    mem: &SyncedGlobalMemory,
) -> Result<bool> {
    let key = mem.key.trim();
    if key.is_empty()
        || key.len() > MAX_MEMORY_KEY_LEN
        || key.chars().any(char::is_control)
        || mem.content.len() > MAX_MEMORY_CONTENT_BYTES
    {
        return Ok(false);
    }
    let tomb_deleted_at: Option<i64> = sqlx::query_scalar(
        "SELECT deleted_at FROM fleet_sync_tombstones WHERE kind = 'memory' AND item_key = ?",
    )
    .bind(key)
    .fetch_optional(&mut *conn)
    .await?;
    if tomb_deleted_at.is_some_and(|d| d >= mem.updated_at) {
        return Ok(false);
    }

    let tags_csv = mem
        .tags
        .iter()
        .take(16)
        .map(|t| t.trim().replace(',', ""))
        .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
        .collect::<Vec<_>>()
        .join(",");

    let res = sqlx::query(
        "INSERT INTO agent_memories (scope, key, content, tags, created_at, updated_at)
         VALUES ('global', ?, ?, ?, ?, ?)
         ON CONFLICT(scope, key) DO UPDATE SET
            content = excluded.content,
            tags = excluded.tags,
            updated_at = excluded.updated_at
         WHERE (excluded.updated_at, excluded.content, excluded.tags)
             > (agent_memories.updated_at, agent_memories.content, agent_memories.tags)",
    )
    .bind(key)
    .bind(&mem.content)
    .bind(&tags_csv)
    .bind(mem.created_at)
    .bind(mem.updated_at)
    .execute(&mut *conn)
    .await?;
    if res.rows_affected() > 0 && tomb_deleted_at.is_some() {
        sqlx::query(
            "DELETE FROM fleet_sync_tombstones
             WHERE kind = 'memory' AND item_key = ? AND deleted_at < ?",
        )
        .bind(key)
        .bind(mem.updated_at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(res.rows_affected() > 0)
}

struct ValidatedSyncBookmark<'a> {
    id: &'a str,
    name: String,
    web_url: String,
    ws_url: String,
    host_id: Option<String>,
}

fn validate_sync_bookmark(bm: &SavedHostBookmark) -> Option<ValidatedSyncBookmark<'_>> {
    let id = bm.id.trim();
    if id.is_empty() || !redstart_protocol::is_valid_host_id(id) {
        return None;
    }
    let name: String = bm
        .name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    if name.is_empty() || name.chars().count() > 128 {
        return None;
    }
    let (web_url, ws_url) = normalize_host_bookmark_urls(&bm.web_url).ok()?;
    let host_id = bm
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && redstart_protocol::is_valid_host_id(s))
        .map(str::to_owned);
    Some(ValidatedSyncBookmark {
        id,
        name,
        web_url,
        ws_url,
        host_id,
    })
}

async fn try_update_existing_bookmark_by_url(
    conn: &mut SqliteConnection,
    v: &ValidatedSyncBookmark<'_>,
    updated_at: i64,
    tomb_deleted_at: Option<i64>,
) -> Result<Option<bool>> {
    let existing_by_url: Option<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, name, web_url, COALESCE(host_id, ''), updated_at
         FROM saved_hosts WHERE LOWER(ws_url) = LOWER(?)",
    )
    .bind(&v.ws_url)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((existing_id, ex_name, ex_web, ex_hid, ex_updated)) = existing_by_url else {
        return Ok(None);
    };
    let incoming = (
        updated_at,
        v.name.as_str(),
        v.web_url.as_str(),
        v.host_id.as_deref().unwrap_or(""),
    );
    let current = (
        ex_updated,
        ex_name.as_str(),
        ex_web.as_str(),
        ex_hid.as_str(),
    );
    if incoming <= current {
        return Ok(Some(false));
    }
    let res = sqlx::query(
        "UPDATE saved_hosts SET name = ?, web_url = ?, ws_url = ?, host_id = COALESCE(?, host_id), updated_at = ?
         WHERE id = ?",
    )
    .bind(&v.name)
    .bind(&v.web_url)
    .bind(&v.ws_url)
    .bind(&v.host_id)
    .bind(updated_at)
    .bind(&existing_id)
    .execute(&mut *conn)
    .await?;
    clear_superseded_bookmark_tombstones(&mut *conn, tomb_deleted_at, v.id, &v.ws_url, updated_at)
        .await?;
    Ok(Some(res.rows_affected() > 0))
}

async fn merge_saved_bookmark(conn: &mut SqliteConnection, bm: &SavedHostBookmark) -> Result<bool> {
    let Some(v) = validate_sync_bookmark(bm) else {
        return Ok(false);
    };

    let tomb_deleted_at: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(deleted_at) FROM fleet_sync_tombstones
         WHERE kind = 'bookmark' AND (item_key = ? OR LOWER(item_key) = LOWER(?))",
    )
    .bind(v.id)
    .bind(&v.ws_url)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    if tomb_deleted_at.is_some_and(|d| d >= bm.updated_at) {
        return Ok(false);
    }

    if let Some(applied) =
        try_update_existing_bookmark_by_url(&mut *conn, &v, bm.updated_at, tomb_deleted_at).await?
    {
        return Ok(applied);
    }

    let existing_by_id: Option<i64> = sqlx::query_scalar("SELECT 1 FROM saved_hosts WHERE id = ?")
        .bind(v.id)
        .fetch_optional(&mut *conn)
        .await?;
    if existing_by_id.is_none() {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM saved_hosts")
            .fetch_one(&mut *conn)
            .await?;
        if count >= 64 {
            return Ok(false);
        }
    }

    let res = sqlx::query(
        "INSERT INTO saved_hosts (id, name, web_url, ws_url, host_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            web_url = excluded.web_url,
            ws_url = excluded.ws_url,
            host_id = COALESCE(excluded.host_id, saved_hosts.host_id),
            updated_at = excluded.updated_at
         WHERE (excluded.updated_at, excluded.name, excluded.web_url, COALESCE(excluded.host_id, ''))
             > (saved_hosts.updated_at, saved_hosts.name, saved_hosts.web_url, COALESCE(saved_hosts.host_id, ''))",
    )
    .bind(v.id)
    .bind(&v.name)
    .bind(&v.web_url)
    .bind(&v.ws_url)
    .bind(&v.host_id)
    .bind(bm.created_at)
    .bind(bm.updated_at)
    .execute(&mut *conn)
    .await?;
    if res.rows_affected() > 0 {
        clear_superseded_bookmark_tombstones(
            &mut *conn,
            tomb_deleted_at,
            v.id,
            &v.ws_url,
            bm.updated_at,
        )
        .await?;
    }
    Ok(res.rows_affected() > 0)
}

async fn clear_superseded_bookmark_tombstones(
    conn: &mut SqliteConnection,
    tomb_deleted_at: Option<i64>,
    id: &str,
    ws_url: &str,
    updated_at: i64,
) -> Result<()> {
    if tomb_deleted_at.is_some() {
        sqlx::query(
            "DELETE FROM fleet_sync_tombstones
             WHERE kind = 'bookmark' AND (item_key = ? OR LOWER(item_key) = LOWER(?))
               AND deleted_at < ?",
        )
        .bind(id)
        .bind(ws_url)
        .bind(updated_at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}
