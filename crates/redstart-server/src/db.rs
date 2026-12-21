use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use sqlx::Row;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

use crate::db_events::MAX_FTS_BODY_BYTES;
pub use crate::db_types::{
    AgentMemory, ClientState, PersistedSessionEvent, QueuedPromptRecord, QueuedPromptSummary,
    ScheduledTask, SearchHit, SessionMeta, UpsertScheduledTask, normalize_busy_send_mode,
};

const MAX_MEMORY_SCOPE_BYTES: usize = 512;
const MAX_MEMORY_KEY_BYTES: usize = 256;
const MAX_MEMORY_CONTENT_BYTES: usize = 32 * 1024;
const MAX_MEMORY_TAGS: usize = 16;
const MAX_MEMORY_TAG_BYTES: usize = 64;
const MAX_MEMORY_QUERY_BYTES: usize = 512;
const MAX_MEMORY_QUERY_TERMS: usize = 16;
const MAX_MEMORY_ROWS: i64 = 2000;

const MAX_SCHEDULE_ID_BYTES: usize = 128;
const MAX_SCHEDULE_NAME_BYTES: usize = 256;
const MAX_SCHEDULE_PROMPT_BYTES: usize = 64 * 1024;
const MAX_SCHEDULE_CRON_BYTES: usize = 128;
const MAX_SCHEDULE_AGENT_ID_BYTES: usize = 128;
const MAX_SCHEDULE_CWD_BYTES: usize = 4096;
const MAX_SCHEDULE_RESULT_TEXT_BYTES: usize = 4096;
const MAX_SCHEDULE_ROWS: i64 = 200;

/// Server-owned `SQLite` + `FTS5` database shared across Web and Android clients.
#[derive(Clone)]
pub struct ServerDb {
    pool: SqlitePool,
}

impl ServerDb {
    /// Opens or creates the persistent server database at `path`.
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("failed creating db directory {}", parent.display()))?;
        }
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await
            .with_context(|| format!("failed opening sqlite db at {}", path.display()))?;
        let db = Self { pool };
        let _ = sqlx::query("PRAGMA auto_vacuum = INCREMENTAL")
            .execute(&db.pool)
            .await;
        db.migrate().await?;
        Ok(db)
    }

    /// Opens an ephemeral in-memory `SQLite` database (used for tests or fallback).
    pub async fn open_in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        let db = Self { pool };
        let _ = sqlx::query("PRAGMA auto_vacuum = INCREMENTAL")
            .execute(&db.pool)
            .await;
        db.migrate().await?;
        Ok(db)
    }

    /// Returns the default persistent database path (`$XDG_DATA_HOME/redstart/redstart.db`
    /// or `~/.local/share/redstart/redstart.db`).
    #[must_use]
    pub fn default_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("redstart").join("redstart.db");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("redstart")
                .join("redstart.db");
        }
        PathBuf::from("redstart.db")
    }

    /// Returns the default uploads directory sibling to [`Self::default_path`].
    #[must_use]
    pub fn default_uploads_dir() -> PathBuf {
        Self::default_path()
            .parent()
            .map_or_else(|| PathBuf::from("."), PathBuf::from)
            .join("uploads")
    }

    /// Exposes the underlying `SQLite` connection pool for companion storage modules.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn migrate(&self) -> Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS session_meta (
                session_id TEXT PRIMARY KEY,
                pinned INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0,
                title TEXT,
                cwd TEXT,
                updated_at INTEGER NOT NULL
            )",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE VIRTUAL TABLE IF NOT EXISTS session_turns_fts USING fts5(
                session_id UNINDEXED,
                sender,
                body,
                tokenize='unicode61'
            )",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS client_state (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            )",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS scheduled_tasks (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                prompt TEXT NOT NULL,
                cron_expr TEXT NOT NULL,
                agent_id TEXT,
                cwd TEXT NOT NULL,
                reuse_session INTEGER NOT NULL DEFAULT 0,
                enabled INTEGER NOT NULL DEFAULT 1,
                last_run_at INTEGER,
                last_status TEXT,
                last_error TEXT,
                last_session_id TEXT,
                last_preview TEXT,
                next_run_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            )",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS session_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                item_key TEXT NOT NULL,
                kind TEXT NOT NULL,
                tool_call_id TEXT,
                title TEXT,
                tool_kind TEXT,
                status TEXT,
                thought TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL DEFAULT '',
                raw_json TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                UNIQUE(session_id, item_key)
            )",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_session_events_sid_id
             ON session_events(session_id, id)",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS agent_memories (
                scope TEXT NOT NULL,
                key TEXT NOT NULL,
                content TEXT NOT NULL,
                tags TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (scope, key)
            )",
        )
        .execute(&self.pool)
        .await?;

        self.migrate_companion_tables().await?;

        Ok(())
    }

    async fn migrate_companion_tables(&self) -> Result<()> {
        self.migrate_fts_sessions().await?;
        crate::prompt_queue_store::migrate_queue_table(&self.pool).await?;
        crate::host_peers::migrate_saved_hosts_table(&self.pool).await?;
        crate::fleet_store::migrate_fleet_tables(&self.pool).await?;
        crate::push_store::migrate_push_tables(&self.pool).await?;
        crate::run_store::migrate_run_tables(&self.pool).await?;
        crate::run_dag_store::migrate_dag_tables(&self.pool).await?;
        crate::run_waits_store::migrate_wait_tables(&self.pool).await?;
        crate::mcp_hub_ledger::migrate_mcp_ledger_table(&self.pool).await?;
        crate::turn_telemetry_store::migrate_turn_telemetry_table(&self.pool).await?;
        crate::db_attention::migrate_attention_columns(&self.pool).await?;
        crate::db_panels::migrate_panels_table(&self.pool).await?;
        crate::db_session_lineage::migrate_session_lineage_table(&self.pool).await?;
        Ok(())
    }

    async fn migrate_fts_sessions(&self) -> Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS session_fts_sessions (
                session_id TEXT PRIMARY KEY
            )",
        )
        .execute(&self.pool)
        .await?;

        let backfilled: Option<String> = sqlx::query_scalar(
            "SELECT value FROM client_state WHERE key = 'fts_sessions_backfilled'",
        )
        .fetch_optional(&self.pool)
        .await?;
        if backfilled.is_none() {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            sqlx::query(
                "INSERT OR IGNORE INTO session_fts_sessions (session_id)
                 SELECT DISTINCT session_id FROM session_turns_fts",
            )
            .execute(&mut *tx)
            .await?;
            set_state_kv_tx(&mut tx, "fts_sessions_backfilled", "1", now_epoch_secs()).await?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// Reads the shared last-active agent, session, cwd, and per-agent last sessions.
    pub async fn get_client_state(&self) -> Result<ClientState> {
        let rows =
            sqlx::query("SELECT key, value FROM client_state ORDER BY updated_at DESC LIMIT 1000")
                .fetch_all(&self.pool)
                .await?;
        parse_client_state_rows(rows)
    }

    /// Updates the shared last-active agent, session, cwd, and/or preferences across all clients.
    pub async fn update_client_state(
        &self,
        active_agent_id: Option<&str>,
        active_session_id: Option<&str>,
        active_cwd: Option<&str>,
        busy_send_mode: Option<&str>,
    ) -> Result<ClientState> {
        let now = now_epoch_secs();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let norm_agent = active_agent_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128);
        let norm_sid = active_session_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 256);
        if let Some(agent) = norm_agent {
            set_state_kv_tx(&mut tx, "active_agent_id", agent, now).await?;
            if let Some(sid) = norm_sid {
                set_state_kv_tx(&mut tx, &format!("last_session:{agent}"), sid, now).await?;
                set_state_kv_tx(&mut tx, "active_session_id", sid, now).await?;
            } else {
                // Keep `active_session_id` aligned with the newly selected agent so clients
                // never preview or load a previous agent's session under the new agent.
                let last_for_agent: Option<String> =
                    sqlx::query_scalar("SELECT value FROM client_state WHERE key = ?")
                        .bind(format!("last_session:{agent}"))
                        .fetch_optional(&mut *tx)
                        .await?
                        .filter(|s: &String| !s.is_empty());
                if let Some(saved_sid) = last_for_agent {
                    set_state_kv_tx(&mut tx, "active_session_id", &saved_sid, now).await?;
                } else {
                    sqlx::query("DELETE FROM client_state WHERE key = 'active_session_id'")
                        .execute(&mut *tx)
                        .await?;
                }
            }
        } else if let Some(sid) = norm_sid {
            set_state_kv_tx(&mut tx, "active_session_id", sid, now).await?;
            let current_agent: Option<String> =
                sqlx::query_scalar("SELECT value FROM client_state WHERE key = 'active_agent_id'")
                    .fetch_optional(&mut *tx)
                    .await?
                    .filter(|s: &String| !s.is_empty());
            if let Some(agent) = current_agent {
                set_state_kv_tx(&mut tx, &format!("last_session:{agent}"), sid, now).await?;
            }
        }
        if let Some(cwd) = active_cwd
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 4096)
        {
            set_state_kv_tx(&mut tx, "active_cwd", cwd, now).await?;
        }
        if let Some(mode) = busy_send_mode.and_then(normalize_busy_send_mode) {
            set_state_kv_tx(&mut tx, "busy_send_mode", mode, now).await?;
        }
        let rows =
            sqlx::query("SELECT key, value FROM client_state ORDER BY updated_at DESC LIMIT 1000")
                .fetch_all(&mut *tx)
                .await?;
        let state = parse_client_state_rows(rows)?;
        tx.commit().await?;
        Ok(state)
    }

    /// Lists all stored session metadata records.
    pub async fn list_meta(&self) -> Result<Vec<SessionMeta>> {
        let rows = sqlx::query(
            "SELECT session_id, pinned, archived, title, cwd, updated_at, agent_id
             FROM session_meta
             ORDER BY pinned DESC, updated_at DESC
             LIMIT 1000",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| SessionMeta {
                session_id: r.get("session_id"),
                pinned: r.get::<i64, _>("pinned") != 0,
                archived: r.get::<i64, _>("archived") != 0,
                title: r.get("title"),
                cwd: r.get("cwd"),
                updated_at: r.get("updated_at"),
                agent_id: r.try_get("agent_id").ok().flatten(),
            })
            .collect())
    }

    /// Fetches a single `session_meta` row by `session_id`, if present.
    pub async fn get_session_meta(&self, session_id: &str) -> Result<Option<SessionMeta>> {
        let trimmed = session_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let row = sqlx::query(
            "SELECT session_id, pinned, archived, title, cwd, updated_at, agent_id
             FROM session_meta
             WHERE session_id = ?
             LIMIT 1",
        )
        .bind(trimmed)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| SessionMeta {
            session_id: r.get("session_id"),
            pinned: r.get::<i64, _>("pinned") != 0,
            archived: r.get::<i64, _>("archived") != 0,
            title: r.get("title"),
            cwd: r.get("cwd"),
            updated_at: r.get("updated_at"),
            agent_id: r.try_get("agent_id").ok().flatten(),
        }))
    }

    /// Returns whether `session_id` is marked archived in `session_meta`.
    pub async fn is_session_archived(&self, session_id: &str) -> Result<bool> {
        let trimmed = session_id.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let archived: Option<i64> =
            sqlx::query_scalar("SELECT archived FROM session_meta WHERE session_id = ?")
                .bind(trimmed)
                .fetch_optional(&self.pool)
                .await?;
        Ok(archived.is_some_and(|v| v != 0))
    }

    /// Upserts pin/archive/title/cwd flags for `session_id` and returns the updated record.
    pub async fn upsert_meta(
        &self,
        session_id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
        title: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<SessionMeta> {
        let trimmed_id = session_id.trim();
        if trimmed_id.is_empty() || trimmed_id.len() > 256 {
            anyhow::bail!("session_id must be 1..=256 bytes");
        }
        let clipped_title = title.map(|t| truncate_utf8_bytes(t, 512));
        let clipped_cwd = cwd.map(|c| truncate_utf8_bytes(c, 4096));

        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let existing = sqlx::query(
            "SELECT pinned, archived, title, cwd, agent_id FROM session_meta WHERE session_id = ?",
        )
        .bind(trimmed_id)
        .fetch_optional(&mut *tx)
        .await?;

        let prev_pinned = existing
            .as_ref()
            .is_some_and(|r| r.get::<i64, _>("pinned") != 0);
        let prev_archived = existing
            .as_ref()
            .is_some_and(|r| r.get::<i64, _>("archived") != 0);
        let prev_title: Option<String> = existing.as_ref().and_then(|r| r.get("title"));
        let prev_cwd: Option<String> = existing.as_ref().and_then(|r| r.get("cwd"));
        let prev_agent_id: Option<String> = existing
            .as_ref()
            .and_then(|r| r.try_get::<Option<String>, _>("agent_id").ok().flatten());

        let next_pinned = pinned.unwrap_or(prev_pinned);
        let next_archived = archived.unwrap_or(prev_archived);
        let next_title = clipped_title.map(ToOwned::to_owned).or(prev_title);
        let next_cwd = clipped_cwd.map(ToOwned::to_owned).or(prev_cwd);
        let now = now_epoch_secs();

        sqlx::query(
            "INSERT INTO session_meta (session_id, pinned, archived, title, cwd, updated_at, agent_id)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(session_id) DO UPDATE SET
                pinned = excluded.pinned,
                archived = excluded.archived,
                title = excluded.title,
                cwd = excluded.cwd,
                updated_at = excluded.updated_at,
                agent_id = COALESCE(session_meta.agent_id, excluded.agent_id)",
        )
        .bind(trimmed_id)
        .bind(i64::from(next_pinned))
        .bind(i64::from(next_archived))
        .bind(&next_title)
        .bind(&next_cwd)
        .bind(now)
        .bind(&prev_agent_id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        Ok(SessionMeta {
            session_id: trimmed_id.to_owned(),
            pinned: next_pinned,
            archived: next_archived,
            title: next_title,
            cwd: next_cwd,
            updated_at: now,
            agent_id: prev_agent_id,
        })
    }

    /// Persists a newly created user session (`session/new` / `session/fork`) with its `agent_id`,
    /// `cwd`, and current timestamp so it immediately surfaces in the session catalog before any
    /// prompt is sent without clobbering existing title/pin/archive state.
    pub async fn record_user_session_created(
        &self,
        session_id: &str,
        agent_id: &str,
        cwd: Option<&str>,
    ) -> Result<()> {
        let sid = session_id.trim();
        let aid = agent_id.trim().to_ascii_lowercase();
        if sid.is_empty() || sid.len() > 256 || aid.is_empty() || aid.len() > 128 {
            return Ok(());
        }
        let clean_cwd = cwd
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(|c| truncate_utf8_bytes(c, 4096));
        let now = now_epoch_secs();
        sqlx::query(
            "INSERT INTO session_meta (session_id, pinned, archived, cwd, agent_id, updated_at)
             VALUES (?1, 0, 0, ?2, ?3, ?4)
             ON CONFLICT(session_id) DO UPDATE SET
                 agent_id = ?3,
                 cwd = COALESCE(session_meta.cwd, excluded.cwd),
                 updated_at = MAX(session_meta.updated_at, excluded.updated_at)",
        )
        .bind(sid)
        .bind(clean_cwd)
        .bind(&aid)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Indexes a message body for `session_id` into `FTS5`.
    pub async fn index_turn(&self, session_id: &str, sender: &str, body: &str) -> Result<()> {
        let sid = session_id.trim();
        let trimmed = body.trim();
        if sid.is_empty() || trimmed.is_empty() {
            return Ok(());
        }
        let capped = truncate_utf8_bytes(trimmed, MAX_FTS_BODY_BYTES);
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT INTO session_turns_fts (session_id, sender, body) VALUES (?, ?, ?)")
            .bind(sid)
            .bind(sender)
            .bind(capped)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT OR IGNORE INTO session_fts_sessions (session_id) VALUES (?)")
            .bind(sid)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Searches indexed conversation turns via `FTS5` and returns deduplicated `session_id` + snippet hits.
    pub async fn search(&self, raw_query: &str, limit: i64) -> Result<Vec<SearchHit>> {
        let Some(fts_query) = build_fts5_query(raw_query) else {
            return Ok(Vec::new());
        };
        let cap = limit.clamp(1, 50);
        let rows = sqlx::query(
            "SELECT f.session_id,
                    snippet(session_turns_fts, 2, '', '', '…', 14) AS snip,
                    m.agent_id,
                    m.title,
                    m.cwd
             FROM session_turns_fts f
             LEFT JOIN session_meta m ON m.session_id = f.session_id
             WHERE f.body MATCH ?
             ORDER BY bm25(session_turns_fts)
             LIMIT ?",
        )
        .bind(fts_query)
        .bind(cap * 10)
        .fetch_all(&self.pool)
        .await?;

        let mut seen = std::collections::HashSet::new();
        let mut hits = Vec::with_capacity(usize::try_from(cap).unwrap_or(10));
        for row in rows {
            let sid: String = row.get("session_id");
            if !seen.insert(sid.clone()) {
                continue;
            }
            let raw_snip: String = row.get("snip");
            let clean = raw_snip.split_whitespace().collect::<Vec<_>>().join(" ");
            let opt_col = |col: &str| {
                row.try_get::<Option<String>, _>(col)
                    .ok()
                    .flatten()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            };
            if !clean.is_empty() {
                hits.push(SearchHit {
                    session_id: sid,
                    snippet: clean,
                    agent_id: opt_col("agent_id"),
                    title: opt_col("title"),
                    cwd: opt_col("cwd"),
                });
            }
            if i64::try_from(hits.len()).unwrap_or(cap) >= cap {
                break;
            }
        }
        Ok(hits)
    }

    /// Creates or updates a shared cross-agent memory entry under `(scope, key)`.
    pub async fn upsert_memory(
        &self,
        scope: &str,
        key: &str,
        content: &str,
        tags: &[String],
    ) -> Result<AgentMemory> {
        let norm_scope = normalize_memory_scope(scope);
        if norm_scope.len() > MAX_MEMORY_SCOPE_BYTES {
            anyhow::bail!(
                "memory scope exceeds maximum allowed length ({MAX_MEMORY_SCOPE_BYTES} bytes)"
            );
        }
        let norm_key = key.trim();
        if norm_key.is_empty() || norm_key.len() > MAX_MEMORY_KEY_BYTES {
            anyhow::bail!("memory key must be 1..={MAX_MEMORY_KEY_BYTES} bytes");
        }
        let norm_content = truncate_utf8_bytes(content.trim(), MAX_MEMORY_CONTENT_BYTES);
        let clean_tags: Vec<String> = tags
            .iter()
            .filter_map(|t| {
                let lower = t.replace(',', "").trim().to_lowercase();
                let capped = truncate_utf8_bytes(&lower, MAX_MEMORY_TAG_BYTES).trim();
                (!capped.is_empty()).then(|| capped.to_owned())
            })
            .take(MAX_MEMORY_TAGS)
            .collect();
        let tags_joined = clean_tags.join(",");
        let now = now_epoch_secs();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let existing_updated: Option<i64> =
            sqlx::query_scalar("SELECT updated_at FROM agent_memories WHERE scope = ? AND key = ?")
                .bind(&norm_scope)
                .bind(norm_key)
                .fetch_optional(&mut *tx)
                .await?;
        if existing_updated.is_none() {
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_memories")
                .fetch_one(&mut *tx)
                .await?;
            if count >= MAX_MEMORY_ROWS {
                anyhow::bail!("memory store reached maximum capacity ({MAX_MEMORY_ROWS} entries)");
            }
        }
        let base_now = existing_updated.map_or(now, |u| now.max(u.saturating_add(1)));
        let effective_now = if norm_scope == "global" {
            crate::fleet_prefs_store::bump_and_clear_tombstone_on(
                &mut tx, "memory", norm_key, None, base_now,
            )
            .await?
        } else {
            base_now
        };
        sqlx::query(
            "INSERT INTO agent_memories (scope, key, content, tags, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(scope, key) DO UPDATE SET
                content = excluded.content,
                tags = excluded.tags,
                updated_at = excluded.updated_at",
        )
        .bind(&norm_scope)
        .bind(norm_key)
        .bind(norm_content)
        .bind(&tags_joined)
        .bind(effective_now)
        .bind(effective_now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AgentMemory {
            scope: norm_scope,
            key: norm_key.to_owned(),
            content: norm_content.to_owned(),
            tags: clean_tags,
            updated_at: effective_now,
        })
    }

    /// Deletes a shared cross-agent memory entry by `(scope, key)`.
    pub async fn delete_memory(&self, scope: &str, key: &str) -> Result<bool> {
        let norm_scope = normalize_memory_scope(scope);
        let trimmed_key = key.trim();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let existing_updated: Option<i64> =
            sqlx::query_scalar("SELECT updated_at FROM agent_memories WHERE scope = ? AND key = ?")
                .bind(&norm_scope)
                .bind(trimmed_key)
                .fetch_optional(&mut *tx)
                .await?;
        let res = sqlx::query("DELETE FROM agent_memories WHERE scope = ? AND key = ?")
            .bind(&norm_scope)
            .bind(trimmed_key)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() > 0 && norm_scope == "global" {
            let host_id = crate::host_identity::current_host_identity().host_id;
            let deleted_at =
                existing_updated.map_or_else(now_epoch_secs, |u| now_epoch_secs().max(u));
            crate::fleet_prefs_store::record_sync_tombstone_on(
                &mut tx,
                "memory",
                trimmed_key,
                deleted_at,
                &host_id,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }

    /// Searches or lists shared cross-agent memories, optionally filtered by `query` and `scope`.
    /// When `scope` is provided (and not `"all"`), returns memories from that scope plus `"global"`.
    pub async fn search_memories(
        &self,
        query: Option<&str>,
        scope: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AgentMemory>> {
        let cap = limit.clamp(1, 100);
        let rows = match scope
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            Some(s) => {
                let norm = normalize_memory_scope(s);
                sqlx::query(
                    "SELECT scope, key, content, tags, updated_at
                     FROM agent_memories
                     WHERE scope = ? OR scope = 'global'
                     ORDER BY CASE WHEN scope = ? THEN 0 ELSE 1 END, updated_at DESC
                     LIMIT 500",
                )
                .bind(&norm)
                .bind(&norm)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query(
                    "SELECT scope, key, content, tags, updated_at
                     FROM agent_memories
                     ORDER BY updated_at DESC
                     LIMIT 500",
                )
                .fetch_all(&self.pool)
                .await?
            }
        };
        let bounded_query = truncate_utf8_bytes(query.unwrap_or(""), MAX_MEMORY_QUERY_BYTES);
        let terms: Vec<String> = bounded_query
            .split_whitespace()
            .map(str::to_lowercase)
            .filter(|t| !t.is_empty())
            .take(MAX_MEMORY_QUERY_TERMS)
            .collect();
        let mut out = Vec::new();
        for row in rows {
            let entry = AgentMemory {
                scope: row.try_get("scope")?,
                key: row.try_get("key")?,
                content: row.try_get("content")?,
                tags: row
                    .try_get::<String, _>("tags")?
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(ToOwned::to_owned)
                    .collect(),
                updated_at: row.try_get("updated_at")?,
            };
            if !terms.is_empty() {
                let hay = format!(
                    "{} {} {} {}",
                    entry.scope.to_lowercase(),
                    entry.key.to_lowercase(),
                    entry.content.to_lowercase(),
                    entry.tags.join(" ").to_lowercase()
                );
                if !terms.iter().all(|t| hay.contains(t.as_str())) {
                    continue;
                }
            }
            out.push(entry);
            if i64::try_from(out.len()).unwrap_or(i64::MAX) >= cap {
                break;
            }
        }
        Ok(out)
    }

    /// Lists all scheduled tasks ordered by enabled status and most recent update.
    pub async fn list_scheduled_tasks(&self) -> Result<Vec<ScheduledTask>> {
        let rows = sqlx::query(
            "SELECT id, name, prompt, cron_expr, agent_id, cwd, reuse_session, enabled,
                    last_run_at, last_status, last_error, last_session_id, last_preview,
                    next_run_at, created_at, updated_at
             FROM scheduled_tasks
             ORDER BY enabled DESC, updated_at DESC
             LIMIT ?",
        )
        .bind(MAX_SCHEDULE_ROWS)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_to_scheduled_task).collect()
    }

    /// Loads a single scheduled task by ID.
    pub async fn get_scheduled_task(&self, id: &str) -> Result<Option<ScheduledTask>> {
        let row = sqlx::query(
            "SELECT id, name, prompt, cron_expr, agent_id, cwd, reuse_session, enabled,
                    last_run_at, last_status, last_error, last_session_id, last_preview,
                    next_run_at, created_at, updated_at
             FROM scheduled_tasks
             WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(row_to_scheduled_task).transpose()
    }

    /// Creates or updates a scheduled task, preserving prior run history on update.
    pub async fn upsert_scheduled_task(
        &self,
        input: &UpsertScheduledTask,
    ) -> Result<ScheduledTask> {
        let valid = validate_scheduled_task_input(input)?;
        let now = now_epoch_secs();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let existing_row = sqlx::query(
            "SELECT id, name, prompt, cron_expr, agent_id, cwd, reuse_session, enabled,
                    last_run_at, last_status, last_error, last_session_id, last_preview,
                    next_run_at, created_at, updated_at
             FROM scheduled_tasks
             WHERE id = ?",
        )
        .bind(valid.id)
        .fetch_optional(&mut *tx)
        .await?;
        let existing = existing_row
            .as_ref()
            .map(row_to_scheduled_task)
            .transpose()?;
        if existing.is_none() {
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM scheduled_tasks")
                .fetch_one(&mut *tx)
                .await?;
            if count >= MAX_SCHEDULE_ROWS {
                anyhow::bail!(
                    "scheduled tasks reached maximum capacity ({MAX_SCHEDULE_ROWS} tasks)"
                );
            }
        }
        let created_at = existing.as_ref().map_or(now, |t| t.created_at);
        let last_run_at = existing.as_ref().and_then(|t| t.last_run_at);
        let last_status = existing.as_ref().and_then(|t| t.last_status.clone());
        let last_error = existing.as_ref().and_then(|t| t.last_error.clone());
        let last_session_id = existing.as_ref().and_then(|t| t.last_session_id.clone());
        let last_preview = existing.as_ref().and_then(|t| t.last_preview.clone());

        sqlx::query(
            "INSERT INTO scheduled_tasks (
                id, name, prompt, cron_expr, agent_id, cwd, reuse_session, enabled,
                last_run_at, last_status, last_error, last_session_id, last_preview,
                next_run_at, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                prompt = excluded.prompt,
                cron_expr = excluded.cron_expr,
                agent_id = excluded.agent_id,
                cwd = excluded.cwd,
                reuse_session = excluded.reuse_session,
                enabled = excluded.enabled,
                next_run_at = excluded.next_run_at,
                updated_at = excluded.updated_at",
        )
        .bind(valid.id)
        .bind(valid.name)
        .bind(valid.prompt)
        .bind(valid.cron_expr)
        .bind(valid.agent_id)
        .bind(valid.cwd)
        .bind(i64::from(input.reuse_session))
        .bind(i64::from(input.enabled))
        .bind(last_run_at)
        .bind(&last_status)
        .bind(&last_error)
        .bind(&last_session_id)
        .bind(&last_preview)
        .bind(input.next_run_at)
        .bind(created_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(ScheduledTask {
            id: valid.id.to_owned(),
            name: valid.name.to_owned(),
            prompt: valid.prompt.to_owned(),
            cron_expr: valid.cron_expr.to_owned(),
            agent_id: valid.agent_id.map(str::to_owned),
            cwd: valid.cwd.to_owned(),
            reuse_session: input.reuse_session,
            enabled: input.enabled,
            last_run_at,
            last_status,
            last_error,
            last_session_id,
            last_preview,
            next_run_at: input.next_run_at,
            created_at,
            updated_at: now,
        })
    }

    /// Deletes a scheduled task by ID. Returns `true` if a row was removed.
    pub async fn delete_scheduled_task(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM scheduled_tasks WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Marks a scheduled task as running and advances `next_run_at` to prevent double-firing.
    pub async fn mark_schedule_running(&self, id: &str, next_run_at: Option<i64>) -> Result<()> {
        let now = now_epoch_secs();
        sqlx::query(
            "UPDATE scheduled_tasks
             SET last_run_at = ?, last_status = 'running', last_error = NULL,
                 next_run_at = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(now)
        .bind(next_run_at)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Persists the final outcome of a scheduled task execution.
    pub async fn record_schedule_result(
        &self,
        id: &str,
        status: &str,
        error: Option<&str>,
        session_id: Option<&str>,
        preview: Option<&str>,
        next_run_at: Option<i64>,
    ) -> Result<()> {
        let now = now_epoch_secs();
        let clipped_err = error.map(|e| truncate_utf8_bytes(e, MAX_SCHEDULE_RESULT_TEXT_BYTES));
        let clipped_sid = session_id.map(|s| truncate_utf8_bytes(s, 256));
        let clipped_preview =
            preview.map(|p| truncate_utf8_bytes(p, MAX_SCHEDULE_RESULT_TEXT_BYTES));
        sqlx::query(
            "UPDATE scheduled_tasks
             SET last_status = ?,
                 last_error = ?,
                 last_session_id = COALESCE(?, last_session_id),
                 last_preview = COALESCE(?, last_preview),
                 next_run_at = ?,
                 updated_at = ?
             WHERE id = ?",
        )
        .bind(truncate_utf8_bytes(status, 64))
        .bind(clipped_err)
        .bind(clipped_sid)
        .bind(clipped_preview)
        .bind(next_run_at)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

struct ValidatedScheduleInput<'a> {
    id: &'a str,
    name: &'a str,
    prompt: &'a str,
    cron_expr: &'a str,
    agent_id: Option<&'a str>,
    cwd: &'a str,
}

fn validate_scheduled_task_input(
    input: &UpsertScheduledTask,
) -> Result<ValidatedScheduleInput<'_>> {
    let id = input.id.trim();
    if id.is_empty() || id.len() > MAX_SCHEDULE_ID_BYTES {
        anyhow::bail!("scheduled task id must be 1..={MAX_SCHEDULE_ID_BYTES} bytes");
    }
    let name = input.name.trim();
    if name.is_empty() || name.len() > MAX_SCHEDULE_NAME_BYTES {
        anyhow::bail!("scheduled task name must be 1..={MAX_SCHEDULE_NAME_BYTES} bytes");
    }
    let prompt = input.prompt.trim();
    if prompt.is_empty() || prompt.len() > MAX_SCHEDULE_PROMPT_BYTES {
        anyhow::bail!("scheduled task prompt must be 1..={MAX_SCHEDULE_PROMPT_BYTES} bytes");
    }
    let cron_expr = input.cron_expr.trim();
    if cron_expr.is_empty() || cron_expr.len() > MAX_SCHEDULE_CRON_BYTES {
        anyhow::bail!("scheduled task cron_expr must be 1..={MAX_SCHEDULE_CRON_BYTES} bytes");
    }
    let agent_id = input
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if agent_id.is_some_and(|a| a.len() > MAX_SCHEDULE_AGENT_ID_BYTES) {
        anyhow::bail!(
            "scheduled task agent_id exceeds maximum allowed length ({MAX_SCHEDULE_AGENT_ID_BYTES} bytes)"
        );
    }
    let cwd = input.cwd.trim();
    if cwd.len() > MAX_SCHEDULE_CWD_BYTES {
        anyhow::bail!(
            "scheduled task cwd exceeds maximum allowed length ({MAX_SCHEDULE_CWD_BYTES} bytes)"
        );
    }
    Ok(ValidatedScheduleInput {
        id,
        name,
        prompt,
        cron_expr,
        agent_id,
        cwd,
    })
}

fn row_to_scheduled_task(row: &sqlx::sqlite::SqliteRow) -> Result<ScheduledTask> {
    Ok(ScheduledTask {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        prompt: row.try_get("prompt")?,
        cron_expr: row.try_get("cron_expr")?,
        agent_id: row.try_get("agent_id")?,
        cwd: row.try_get("cwd")?,
        reuse_session: row.try_get::<i64, _>("reuse_session")? != 0,
        enabled: row.try_get::<i64, _>("enabled")? != 0,
        last_run_at: row.try_get("last_run_at")?,
        last_status: row.try_get("last_status")?,
        last_error: row.try_get("last_error")?,
        last_session_id: row.try_get("last_session_id")?,
        last_preview: row.try_get("last_preview")?,
        next_run_at: row.try_get("next_run_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn parse_client_state_rows(rows: Vec<sqlx::sqlite::SqliteRow>) -> Result<ClientState> {
    let mut state = ClientState::default();
    for row in rows {
        let key: String = row.try_get("key")?;
        let value: String = row.try_get("value")?;
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "active_agent_id" => state.active_agent_id = Some(value),
            "active_session_id" => state.active_session_id = Some(value),
            "active_cwd" => state.active_cwd = Some(value),
            "busy_send_mode" => {
                if let Some(norm) = normalize_busy_send_mode(&value) {
                    norm.clone_into(&mut state.busy_send_mode);
                }
            }
            other => {
                if let Some(agent_id) = other.strip_prefix("last_session:") {
                    state
                        .last_sessions_by_agent
                        .insert(agent_id.to_owned(), value);
                }
            }
        }
    }
    Ok(state)
}

async fn set_state_kv_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &str,
    value: &str,
    now: i64,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO client_state (key, value, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn normalize_memory_scope(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("global") {
        "global".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn now_epoch_secs() -> i64 {
    #[allow(clippy::cast_possible_wrap)]
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn build_fts5_query(raw: &str) -> Option<String> {
    let mut tokens: Vec<String> = Vec::new();
    let bounded = truncate_utf8_bytes(raw, 512);
    for piece in bounded.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let low: String = piece.trim().to_lowercase().chars().take(64).collect();
        if low.len() >= 2 && !tokens.contains(&low) {
            tokens.push(low);
            if tokens.len() >= 6 {
                break;
            }
        }
    }
    if tokens.is_empty() {
        return None;
    }
    Some(
        tokens
            .into_iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stores_session_meta_and_searches_fts5() {
        let db = ServerDb::open_in_memory().await.expect("in-memory db");
        let meta = db
            .upsert_meta(
                "sess-1",
                Some(true),
                Some(false),
                Some("MASH Web UI"),
                Some("/repos/redstart"),
            )
            .await
            .expect("upsert");
        assert!(meta.pinned);
        assert!(!meta.archived);

        let all = db.list_meta().await.expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title.as_deref(), Some("MASH Web UI"));

        db.index_turn(
            "sess-1",
            "Agent",
            "Implemented SQLite FTS5 indexing on the Redstart server.",
        )
        .await
        .expect("index");
        let hits = db.search("fts5 server", 10).await.expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "sess-1");
        assert!(hits[0].snippet.contains("FTS5"));

        let st = db
            .update_client_state(Some("qwen"), Some("q-sess-9"), Some("/home/dev/repo"), None)
            .await
            .expect("update state");
        assert_eq!(st.active_agent_id.as_deref(), Some("qwen"));
        assert_eq!(st.active_session_id.as_deref(), Some("q-sess-9"));
        assert_eq!(st.active_cwd.as_deref(), Some("/home/dev/repo"));
        assert_eq!(
            st.last_sessions_by_agent.get("qwen").map(String::as_str),
            Some("q-sess-9")
        );

        let task = db
            .upsert_scheduled_task(&UpsertScheduledTask {
                id: "sched-1".to_owned(),
                name: "Morning CI".to_owned(),
                prompt: "Check git status and CI".to_owned(),
                cron_expr: "0 8 * * 1-5".to_owned(),
                agent_id: Some("agy".to_owned()),
                cwd: "/repos/redstart".to_owned(),
                reuse_session: false,
                enabled: true,
                next_run_at: Some(1_800_000_000),
            })
            .await
            .expect("upsert schedule");
        assert_eq!(task.name, "Morning CI");
        db.record_schedule_result(
            "sched-1",
            "ok",
            None,
            Some("sess-run-1"),
            Some("All green"),
            Some(1_800_086_400),
        )
        .await
        .expect("record result");
        let loaded = db
            .get_scheduled_task("sched-1")
            .await
            .expect("get schedule")
            .expect("exists");
        assert_eq!(loaded.last_status.as_deref(), Some("ok"));
        assert_eq!(loaded.last_session_id.as_deref(), Some("sess-run-1"));
        assert!(db.delete_scheduled_task("sched-1").await.expect("delete"));
        assert_eq!(db.list_scheduled_tasks().await.expect("list").len(), 0);
    }

    #[tokio::test]
    async fn persists_and_reconciles_session_events_and_tool_lifecycle() {
        let db = ServerDb::open_in_memory().await.expect("in-memory db");
        db.append_session_message("s-hist", "user", "", "Hello Redstart", true)
            .await
            .expect("user prompt");
        // Duplicate exact user echo is ignored.
        db.append_session_message("s-hist", "user", "", "Hello Redstart", true)
            .await
            .expect("dup user");
        db.append_session_message("s-hist", "agent", "Thinking...", "", false)
            .await
            .expect("thought");
        db.append_session_message("s-hist", "agent", "", "Hi there!", false)
            .await
            .expect("agent body");
        db.upsert_tool_event(
            "s-hist",
            "tc-1",
            Some("cargo test"),
            Some("execute"),
            Some("in_progress"),
            Some("running"),
            None,
        )
        .await
        .expect("tool start");
        db.finalize_in_progress_tools("s-hist", "cancelled")
            .await
            .expect("finalize");

        let events = db
            .list_session_events("s-hist", 200)
            .await
            .expect("list events");
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].kind, "user");
        assert_eq!(events[0].body, "Hello Redstart");
        assert_eq!(events[1].kind, "agent");
        assert_eq!(events[1].thought, "Thinking...");
        assert_eq!(events[1].body, "Hi there!");
        assert_eq!(events[2].kind, "tool");
        assert_eq!(events[2].tool_call_id.as_deref(), Some("tc-1"));
        assert_eq!(events[2].status.as_deref(), Some("cancelled"));
    }

    #[tokio::test]
    async fn stores_searches_and_deletes_shared_agent_memories() {
        let db = ServerDb::open_in_memory().await.expect("in-memory db");
        db.upsert_memory(
            "global",
            "tailscale-port",
            "Redstart serves on Tailscale HTTPS port 8444",
            &["homelab".to_owned(), "tailscale".to_owned()],
        )
        .await
        .expect("upsert global");
        db.upsert_memory(
            "/repos/redstart",
            "android-jdk",
            "Use JAVA_HOME=/home/linuxbrew/.linuxbrew/opt/openjdk@17 for Gradle",
            &["android".to_owned(), "build".to_owned()],
        )
        .await
        .expect("upsert repo");

        let repo_hits = db
            .search_memories(None, Some("/repos/redstart/"), 10)
            .await
            .expect("search repo");
        assert_eq!(repo_hits.len(), 2);
        assert_eq!(repo_hits[0].key, "android-jdk");
        assert_eq!(repo_hits[1].key, "tailscale-port");

        let kw_hits = db
            .search_memories(Some("gradle jdk"), Some("/repos/redstart"), 10)
            .await
            .expect("keyword search");
        assert_eq!(kw_hits.len(), 1);
        assert_eq!(kw_hits[0].key, "android-jdk");

        assert!(
            db.delete_memory("global", "tailscale-port")
                .await
                .expect("delete")
        );
        assert_eq!(
            db.search_memories(None, Some("all"), 10)
                .await
                .expect("remaining")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn persists_and_normalizes_busy_send_mode_in_client_state() {
        let db = ServerDb::open_in_memory().await.expect("in-memory db");
        let initial = db.get_client_state().await.expect("initial");
        assert_eq!(initial.busy_send_mode, "queue");

        let updated = db
            .update_client_state(None, None, None, Some("INTERRUPT"))
            .await
            .expect("set interrupt");
        assert_eq!(updated.busy_send_mode, "interrupt");

        // Invalid values are ignored without overwriting the valid setting.
        let ignored = db
            .update_client_state(None, None, None, Some("bogus"))
            .await
            .expect("ignore invalid");
        assert_eq!(ignored.busy_send_mode, "interrupt");

        let restored = db
            .update_client_state(None, None, None, Some("queue"))
            .await
            .expect("set queue");
        assert_eq!(restored.busy_send_mode, "queue");
    }
}
