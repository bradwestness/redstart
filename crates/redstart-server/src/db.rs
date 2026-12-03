use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionMeta {
    pub session_id: String,
    pub pinned: bool,
    pub archived: bool,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHit {
    pub session_id: String,
    pub snippet: String,
}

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
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await
            .with_context(|| format!("failed opening sqlite db at {}", path.display()))?;
        let db = Self { pool };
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

        Ok(())
    }

    /// Lists all stored session metadata records.
    pub async fn list_meta(&self) -> Result<Vec<SessionMeta>> {
        let rows = sqlx::query(
            "SELECT session_id, pinned, archived, title, cwd, updated_at
             FROM session_meta
             ORDER BY pinned DESC, updated_at DESC",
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
            })
            .collect())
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
        let existing = sqlx::query(
            "SELECT pinned, archived, title, cwd FROM session_meta WHERE session_id = ?",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;

        let prev_pinned = existing
            .as_ref()
            .is_some_and(|r| r.get::<i64, _>("pinned") != 0);
        let prev_archived = existing
            .as_ref()
            .is_some_and(|r| r.get::<i64, _>("archived") != 0);
        let prev_title: Option<String> = existing.as_ref().and_then(|r| r.get("title"));
        let prev_cwd: Option<String> = existing.as_ref().and_then(|r| r.get("cwd"));

        let next_pinned = pinned.unwrap_or(prev_pinned);
        let next_archived = archived.unwrap_or(prev_archived);
        let next_title = title.map(ToOwned::to_owned).or(prev_title);
        let next_cwd = cwd.map(ToOwned::to_owned).or(prev_cwd);
        let now = now_epoch_secs();

        sqlx::query(
            "INSERT INTO session_meta (session_id, pinned, archived, title, cwd, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(session_id) DO UPDATE SET
                pinned = excluded.pinned,
                archived = excluded.archived,
                title = excluded.title,
                cwd = excluded.cwd,
                updated_at = excluded.updated_at",
        )
        .bind(session_id)
        .bind(i64::from(next_pinned))
        .bind(i64::from(next_archived))
        .bind(&next_title)
        .bind(&next_cwd)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(SessionMeta {
            session_id: session_id.to_owned(),
            pinned: next_pinned,
            archived: next_archived,
            title: next_title,
            cwd: next_cwd,
            updated_at: now,
        })
    }

    /// Indexes a message body for `session_id` into `FTS5`.
    pub async fn index_turn(&self, session_id: &str, sender: &str, body: &str) -> Result<()> {
        let trimmed = body.trim();
        if session_id.trim().is_empty() || trimmed.is_empty() {
            return Ok(());
        }
        let capped = if trimmed.len() > 8000 {
            let mut end = 8000;
            while end > 0 && !trimmed.is_char_boundary(end) {
                end -= 1;
            }
            &trimmed[..end]
        } else {
            trimmed
        };
        sqlx::query("INSERT INTO session_turns_fts (session_id, sender, body) VALUES (?, ?, ?)")
            .bind(session_id)
            .bind(sender)
            .bind(capped)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Searches indexed conversation turns via `FTS5` and returns deduplicated `session_id` + snippet hits.
    pub async fn search(&self, raw_query: &str, limit: i64) -> Result<Vec<SearchHit>> {
        let Some(fts_query) = build_fts5_query(raw_query) else {
            return Ok(Vec::new());
        };
        let cap = limit.clamp(1, 50);
        let rows = sqlx::query(
            "SELECT session_id, snippet(session_turns_fts, 2, '', '', '…', 14) AS snip
             FROM session_turns_fts
             WHERE body MATCH ?
             LIMIT ?",
        )
        .bind(fts_query)
        .bind(cap * 3)
        .fetch_all(&self.pool)
        .await?;

        let mut seen = std::collections::HashSet::new();
        let mut hits = Vec::new();
        for row in rows {
            let sid: String = row.get("session_id");
            if !seen.insert(sid.clone()) {
                continue;
            }
            let raw_snip: String = row.get("snip");
            let clean = raw_snip.split_whitespace().collect::<Vec<_>>().join(" ");
            if !clean.is_empty() {
                hits.push(SearchHit {
                    session_id: sid,
                    snippet: clean,
                });
            }
            if i64::try_from(hits.len()).unwrap_or(cap) >= cap {
                break;
            }
        }
        Ok(hits)
    }
}

fn now_epoch_secs() -> i64 {
    #[allow(clippy::cast_possible_wrap)]
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn build_fts5_query(raw: &str) -> Option<String> {
    let mut tokens: Vec<String> = Vec::new();
    for piece in raw.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let low = piece.trim().to_lowercase();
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
            .map(|t| format!("{t}*"))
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
    }
}
