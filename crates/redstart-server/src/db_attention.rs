use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::db::{ServerDb, truncate_utf8_bytes};

const MAX_SESSION_ID_BYTES: usize = 256;
const MAX_AGENT_ID_BYTES: usize = 128;
const MAX_STATUS_BYTES: usize = 64;
const MAX_PREVIEW_BYTES: usize = 200;
const MAX_CONTEXT_LOOKUP_IDS: usize = 128;

/// Unread completed turn metadata read from `session_meta` (and optional linked schedule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadSessionRow {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub last_turn_completed_at: i64,
    pub last_turn_status: Option<String>,
    pub last_turn_preview: Option<String>,
    pub schedule_name: Option<String>,
}

/// Display metadata looked up for sessions with live pending permissions or elicitations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionAttentionContext {
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub schedule_name: Option<String>,
}

/// Returns the current Unix timestamp in milliseconds.
#[must_use]
pub fn now_epoch_millis() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

fn now_epoch_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

/// Collapses newlines/control chars and caps a turn preview cleanly on a UTF-8 boundary.
#[must_use]
pub fn sanitize_attention_preview(raw: &str) -> String {
    let mut collapsed = String::with_capacity(raw.len().min(MAX_PREVIEW_BYTES));
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space && !collapsed.is_empty() {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
            if collapsed.len() >= MAX_PREVIEW_BYTES + 16 {
                break;
            }
        }
    }
    let trimmed = collapsed.trim();
    if trimmed.len() <= MAX_PREVIEW_BYTES {
        return trimmed.to_owned();
    }
    let prefix = truncate_utf8_bytes(trimmed, MAX_PREVIEW_BYTES.saturating_sub(1)).trim_end();
    format!("{prefix}…")
}

/// Idempotently adds attention-tracking columns and index to `session_meta`.
pub(crate) async fn migrate_attention_columns(pool: &SqlitePool) -> Result<()> {
    let existing_cols: Vec<String> = sqlx::query("PRAGMA table_info(session_meta)")
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|row| row.try_get::<String, _>("name").ok())
        .collect();

    let columns: &[(&str, &str)] = &[
        (
            "agent_id",
            "ALTER TABLE session_meta ADD COLUMN agent_id TEXT",
        ),
        (
            "last_turn_completed_at",
            "ALTER TABLE session_meta ADD COLUMN last_turn_completed_at INTEGER",
        ),
        (
            "last_turn_status",
            "ALTER TABLE session_meta ADD COLUMN last_turn_status TEXT",
        ),
        (
            "last_turn_preview",
            "ALTER TABLE session_meta ADD COLUMN last_turn_preview TEXT",
        ),
        (
            "last_read_at",
            "ALTER TABLE session_meta ADD COLUMN last_read_at INTEGER",
        ),
        (
            "remote_host_id",
            "ALTER TABLE session_meta ADD COLUMN remote_host_id TEXT",
        ),
        (
            "remote_agent_id",
            "ALTER TABLE session_meta ADD COLUMN remote_agent_id TEXT",
        ),
        (
            "handoff_parent_id",
            "ALTER TABLE session_meta ADD COLUMN handoff_parent_id TEXT",
        ),
    ];

    for (col_name, ddl) in columns {
        if !existing_cols.iter().any(|c| c == col_name) {
            sqlx::query(sqlx::AssertSqlSafe(*ddl)).execute(pool).await?;
        }
    }

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_session_meta_unread
         ON session_meta(archived, last_turn_completed_at DESC)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

impl ServerDb {
    /// Associates a session with the agent that handled it (creating a `session_meta` row if needed).
    pub async fn record_session_agent(&self, session_id: &str, agent_id: &str) -> Result<()> {
        let sid = session_id.trim();
        let aid = agent_id.trim().to_ascii_lowercase();
        if sid.is_empty()
            || sid.len() > MAX_SESSION_ID_BYTES
            || aid.is_empty()
            || aid.len() > MAX_AGENT_ID_BYTES
        {
            return Ok(());
        }
        let now_secs = now_epoch_secs();
        sqlx::query(
            "INSERT INTO session_meta (session_id, pinned, archived, agent_id, updated_at)
             VALUES (?1, 0, 0, ?2, ?3)
             ON CONFLICT(session_id) DO UPDATE SET
                 agent_id = ?2,
                 updated_at = MAX(session_meta.updated_at, ?3)",
        )
        .bind(sid)
        .bind(&aid)
        .bind(now_secs)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Records a newly completed turn for `session_id` so it surfaces in the unified attention inbox
    /// until opened or dismissed. Cancelled turns are ignored so user cancellations do not create noise.
    pub async fn record_turn_completed(
        &self,
        session_id: &str,
        agent_id: Option<&str>,
        status: &str,
        preview: Option<&str>,
        completed_at_ms: i64,
    ) -> Result<()> {
        let sid = session_id.trim();
        if sid.is_empty() || sid.len() > MAX_SESSION_ID_BYTES {
            return Ok(());
        }
        let clean_status = truncate_utf8_bytes(status.trim(), MAX_STATUS_BYTES);
        if clean_status.eq_ignore_ascii_case("cancelled")
            || clean_status.eq_ignore_ascii_case("canceled")
        {
            return Ok(());
        }
        let norm_agent = agent_id
            .map(|a| a.trim().to_ascii_lowercase())
            .filter(|a| !a.is_empty() && a.len() <= MAX_AGENT_ID_BYTES);
        let norm_preview = preview
            .map(sanitize_attention_preview)
            .filter(|s| !s.is_empty());
        let now_secs = now_epoch_secs();
        let ts = completed_at_ms.max(1);

        sqlx::query(
            "INSERT INTO session_meta (
                 session_id, pinned, archived, agent_id,
                 last_turn_completed_at, last_turn_status, last_turn_preview, updated_at
             )
             VALUES (?1, 0, 0, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(session_id) DO UPDATE SET
                 agent_id = COALESCE(?2, session_meta.agent_id),
                 last_turn_completed_at = MAX(
                     COALESCE(session_meta.last_turn_completed_at, 0),
                     COALESCE(session_meta.last_read_at, 0) + 1,
                     ?3
                 ),
                 last_turn_status = ?4,
                 last_turn_preview = ?5,
                 updated_at = MAX(session_meta.updated_at, ?6)",
        )
        .bind(sid)
        .bind(norm_agent.as_deref())
        .bind(ts)
        .bind(if clean_status.is_empty() {
            "end_turn"
        } else {
            clean_status
        })
        .bind(norm_preview.as_deref())
        .bind(now_secs)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Reads the latest non-empty agent reply snippet for the current turn from `session_events`.
    pub async fn latest_assistant_preview(&self, session_id: &str) -> Result<Option<String>> {
        let sid = session_id.trim();
        if sid.is_empty() || sid.len() > MAX_SESSION_ID_BYTES {
            return Ok(None);
        }
        let body: Option<String> = sqlx::query_scalar(
            "SELECT body FROM session_events
             WHERE session_id = ?1
               AND kind = 'agent'
               AND TRIM(body) != ''
               AND id > COALESCE(
                   (SELECT MAX(id) FROM session_events WHERE session_id = ?1 AND kind = 'user'),
                   0
               )
             ORDER BY id DESC
             LIMIT 1",
        )
        .bind(sid)
        .fetch_optional(self.pool())
        .await?;
        Ok(body
            .map(|b| sanitize_attention_preview(&b))
            .filter(|s| !s.is_empty()))
    }

    /// Atomically marks `session_id` as read up to its completed turn timestamp.
    /// Returns `true` if the session transitioned from unread to read.
    pub async fn mark_session_read(&self, session_id: &str, _read_at_ms: i64) -> Result<bool> {
        let sid = session_id.trim();
        if sid.is_empty() || sid.len() > MAX_SESSION_ID_BYTES {
            return Ok(false);
        }
        let res = sqlx::query(
            "UPDATE session_meta
             SET last_read_at = MAX(COALESCE(last_read_at, 0), COALESCE(last_turn_completed_at, 0))
             WHERE session_id = ?1
               AND archived = 0
               AND last_turn_completed_at IS NOT NULL
               AND last_turn_completed_at > COALESCE(last_read_at, 0)",
        )
        .bind(sid)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Atomically marks all currently unread non-archived sessions as read. Returns rows updated.
    pub async fn mark_all_sessions_read(&self, _read_at_ms: i64) -> Result<u64> {
        let res = sqlx::query(
            "UPDATE session_meta
             SET last_read_at = MAX(COALESCE(last_read_at, 0), COALESCE(last_turn_completed_at, 0))
             WHERE archived = 0
               AND last_turn_completed_at IS NOT NULL
               AND last_turn_completed_at > COALESCE(last_read_at, 0)",
        )
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected())
    }

    /// Lists non-archived sessions whose latest completed turn has not yet been read.
    pub async fn list_unread_attention_sessions(
        &self,
        limit: i64,
    ) -> Result<Vec<UnreadSessionRow>> {
        let cap = limit.clamp(1, 200);
        let rows = sqlx::query(
            "SELECT
                 sm.session_id,
                 sm.agent_id,
                 sm.title,
                 sm.cwd,
                 sm.last_turn_completed_at,
                 sm.last_turn_status,
                 sm.last_turn_preview,
                 (SELECT st.name FROM scheduled_tasks st
                  WHERE st.last_session_id = sm.session_id
                  ORDER BY st.updated_at DESC
                  LIMIT 1) AS schedule_name
             FROM session_meta sm
             WHERE sm.archived = 0
               AND sm.last_turn_completed_at IS NOT NULL
               AND sm.last_turn_completed_at > COALESCE(sm.last_read_at, 0)
             ORDER BY sm.last_turn_completed_at DESC
             LIMIT ?1",
        )
        .bind(cap)
        .fetch_all(self.pool())
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(completed_at) = row.try_get::<Option<i64>, _>("last_turn_completed_at")?
            else {
                continue;
            };
            out.push(UnreadSessionRow {
                session_id: row.try_get("session_id")?,
                agent_id: row.try_get("agent_id")?,
                title: row.try_get("title")?,
                cwd: row.try_get("cwd")?,
                last_turn_completed_at: completed_at,
                last_turn_status: row.try_get("last_turn_status")?,
                last_turn_preview: row.try_get("last_turn_preview")?,
                schedule_name: row.try_get("schedule_name")?,
            });
        }
        Ok(out)
    }

    /// Batch-fetches session title, cwd, and linked schedule name for live interactive items.
    pub async fn lookup_session_attention_context(
        &self,
        session_ids: &[String],
    ) -> Result<HashMap<String, SessionAttentionContext>> {
        let unique: Vec<&str> = session_ids
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty() && s.len() <= MAX_SESSION_ID_BYTES)
            .take(MAX_CONTEXT_LOOKUP_IDS)
            .collect();
        if unique.is_empty() {
            return Ok(HashMap::new());
        }

        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT
                 sm.session_id,
                 sm.title,
                 sm.cwd,
                 (SELECT st.name FROM scheduled_tasks st
                  WHERE st.last_session_id = sm.session_id
                  ORDER BY st.updated_at DESC
                  LIMIT 1) AS schedule_name
             FROM session_meta sm
             WHERE sm.session_id IN (",
        );
        let mut separated = qb.separated(", ");
        for sid in &unique {
            separated.push_bind(*sid);
        }
        separated.push_unseparated(")");

        let rows = qb.build().fetch_all(self.pool()).await?;
        let mut out = HashMap::with_capacity(rows.len());
        for row in rows {
            let sid: String = row.try_get("session_id")?;
            out.insert(
                sid,
                SessionAttentionContext {
                    title: row.try_get("title")?,
                    cwd: row.try_get("cwd")?,
                    schedule_name: row.try_get("schedule_name")?,
                },
            );
        }
        Ok(out)
    }

    /// Persists turn-completion attention state (skipping cancelled turns) and broadcasts updates.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn record_turn_attention_and_broadcast(
        &self,
        phone_action_tx: &tokio::sync::broadcast::Sender<String>,
        push_dispatcher: Option<&crate::push_dispatch::PushDispatcher>,
        session_id: &str,
        agent_id: Option<&str>,
        reason_str: &str,
        is_error: bool,
        tool_status: &str,
        suppress_push: bool,
    ) {
        if tool_status != "cancelled" {
            let preview = self
                .latest_assistant_preview(session_id)
                .await
                .ok()
                .flatten();
            let status_label = if is_error { "error" } else { reason_str };
            let _ = self
                .record_turn_completed(
                    session_id,
                    agent_id,
                    status_label,
                    preview.as_deref(),
                    now_epoch_millis(),
                )
                .await;
            if !suppress_push && let Some(push) = push_dispatcher {
                let session_title: Option<String> =
                    sqlx::query_scalar("SELECT title FROM session_meta WHERE session_id = ?")
                        .bind(session_id)
                        .fetch_optional(self.pool())
                        .await
                        .ok()
                        .flatten()
                        .flatten()
                        .filter(|t: &String| !t.trim().is_empty());
                let title = if is_error {
                    session_title
                        .map_or_else(|| "Turn Failed".to_owned(), |t| format!("{t} (failed)"))
                } else {
                    session_title.unwrap_or_else(|| "Turn Finished".to_owned())
                };
                let body = preview.unwrap_or_else(|| {
                    if is_error {
                        "Agent turn ended with an error.".to_owned()
                    } else {
                        "Agent finished responding.".to_owned()
                    }
                });
                push.dispatch(crate::push_dispatch::PushEventPayload {
                    event: crate::push_dispatch::PushEventKind::TurnCompleted,
                    title,
                    body,
                    agent_id: agent_id.map(str::to_owned),
                    session_id: Some(session_id.to_owned()),
                    priority: None,
                });
            }
        }
        crate::indexer_state::broadcast_turn_finished(
            phone_action_tx,
            session_id,
            reason_str,
            agent_id,
        );
        crate::indexer_state::broadcast_attention_changed(
            phone_action_tx,
            agent_id,
            Some(session_id),
        );
    }

    /// Marks `session_id` read and emits `attention_changed` if its unread state cleared.
    pub(crate) async fn mark_session_read_and_broadcast(
        &self,
        phone_action_tx: &tokio::sync::broadcast::Sender<String>,
        session_id: &str,
        agent_id: Option<&str>,
    ) {
        if self
            .mark_session_read(session_id, now_epoch_millis())
            .await
            .unwrap_or(false)
        {
            crate::indexer_state::broadcast_attention_changed(
                phone_action_tx,
                agent_id,
                Some(session_id),
            );
        }
    }
}

#[cfg(test)]
#[path = "db_attention_tests.rs"]
mod tests;
