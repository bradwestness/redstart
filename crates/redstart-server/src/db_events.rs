use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;
use sqlx::Row;

use crate::db::{ServerDb, now_epoch_secs, truncate_utf8_bytes};
use crate::db_types::PersistedSessionEvent;
use crate::user_attachments::merge_user_raw_json;

static EVENT_KEY_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const MAX_THOUGHT_BYTES: usize = 128 * 1024;
pub(crate) const MAX_BODY_BYTES: usize = 256 * 1024;
pub(crate) const MAX_TOOL_FIELD_BYTES: usize = 64 * 1024;
pub(crate) const MAX_FTS_BODY_BYTES: usize = 8000;

impl ServerDb {
    /// Always inserts a brand-new `session_events` row with a fresh monotonic `id` and `created_at`
    /// (used for discrete inbound `session/prompt` and `_session/steering` turns so consecutive
    /// user prompts are never concatenated and `plan_store` row-ID staleness ordering always holds).
    pub async fn insert_session_message(
        &self,
        session_id: &str,
        kind: &str,
        thought: &str,
        body: &str,
    ) -> Result<()> {
        self.insert_session_message_with_raw(session_id, kind, thought, body, None)
            .await
    }

    /// Inserts a brand-new `session_events` row carrying optional structured `raw_json` metadata
    /// (e.g., compact user prompt attachment descriptors).
    pub async fn insert_session_message_with_raw(
        &self,
        session_id: &str,
        kind: &str,
        thought: &str,
        body: &str,
        raw_json: Option<&str>,
    ) -> Result<()> {
        let sid = session_id.trim();
        let raw = raw_json.map(str::trim).filter(|s| !s.is_empty());
        if sid.is_empty() || (thought.is_empty() && body.is_empty() && raw.is_none()) {
            return Ok(());
        }
        let now = now_epoch_secs();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        insert_message_row_tx(&mut tx, sid, kind, thought, body, raw, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Appends or coalesces a `user` or `agent` message/thought chunk into `session_events`.
    ///
    /// - For `kind == "user"`: checks the latest row INCLUDING `'plan'` rows so a user turn can
    ///   never coalesce backward across a plan row and defeat `plan_store` staleness checks. When
    ///   `dedupe_exact_body` is `true`, an exact match against the latest user row is skipped, while
    ///   any distinct user body inserts a brand-new row instead of concatenating without separator.
    /// - For `kind == "agent"`: coalesces consecutive streaming chunks across `'plan'` rows.
    pub async fn append_session_message(
        &self,
        session_id: &str,
        kind: &str,
        thought_delta: &str,
        body_delta: &str,
        dedupe_exact_body: bool,
    ) -> Result<()> {
        self.append_session_message_with_raw(
            session_id,
            kind,
            thought_delta,
            body_delta,
            None,
            dedupe_exact_body,
        )
        .await
    }

    /// Appends or coalesces a `user` or `agent` chunk into `session_events`, optionally merging
    /// structured user attachment `raw_json` metadata onto the coalesced row.
    pub async fn append_session_message_with_raw(
        &self,
        session_id: &str,
        kind: &str,
        thought_delta: &str,
        body_delta: &str,
        raw_json: Option<&str>,
        dedupe_exact_body: bool,
    ) -> Result<()> {
        let sid = session_id.trim();
        let raw = raw_json.map(str::trim).filter(|s| !s.is_empty());
        if sid.is_empty() || (thought_delta.is_empty() && body_delta.is_empty() && raw.is_none()) {
            return Ok(());
        }
        let now = now_epoch_secs();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let latest_sql = if kind == "user" {
            "SELECT id, kind, thought, body, raw_json FROM session_events
             WHERE session_id = ?
             ORDER BY id DESC LIMIT 1"
        } else {
            "SELECT id, kind, thought, body, raw_json FROM session_events
             WHERE session_id = ? AND kind != 'plan'
             ORDER BY id DESC LIMIT 1"
        };
        let latest = sqlx::query(latest_sql)
            .bind(sid)
            .fetch_optional(&mut *tx)
            .await?;

        if let Some(row) = latest {
            let last_kind: String = row.get("kind");
            if last_kind == kind {
                let row_id: i64 = row.get("id");
                let prev_thought: String = row.get("thought");
                let prev_body: String = row.get("body");
                let prev_raw: Option<String> = row.get("raw_json");
                if dedupe_exact_body
                    && !body_delta.is_empty()
                    && prev_body.trim() == body_delta.trim()
                {
                    if kind == "user"
                        && let Some(m) = merge_user_raw_json(prev_raw.as_deref(), raw)
                    {
                        sqlx::query(
                            "UPDATE session_events SET raw_json = ?, updated_at = ? WHERE id = ?",
                        )
                        .bind(truncate_utf8_bytes(&m, MAX_TOOL_FIELD_BYTES))
                        .bind(now)
                        .bind(row_id)
                        .execute(&mut *tx)
                        .await?;
                    }
                    tx.commit().await?;
                    return Ok(());
                }
                if !(dedupe_exact_body && kind == "user") {
                    let mut next_thought = prev_thought;
                    if !thought_delta.is_empty() && next_thought.len() < MAX_THOUGHT_BYTES {
                        next_thought.push_str(thought_delta);
                    }
                    let mut next_body = prev_body;
                    if !body_delta.is_empty() && next_body.len() < MAX_BODY_BYTES {
                        next_body.push_str(body_delta);
                    }
                    let merged_raw = if kind == "user" {
                        merge_user_raw_json(prev_raw.as_deref(), raw)
                    } else {
                        raw.map(str::to_owned)
                    };
                    sqlx::query(
                        "UPDATE session_events SET thought = ?, body = ?, raw_json = COALESCE(?, raw_json), updated_at = ? WHERE id = ?",
                    )
                    .bind(truncate_utf8_bytes(&next_thought, MAX_THOUGHT_BYTES))
                    .bind(truncate_utf8_bytes(&next_body, MAX_BODY_BYTES))
                    .bind(merged_raw.as_deref().map(|s| truncate_utf8_bytes(s, MAX_TOOL_FIELD_BYTES)))
                    .bind(now)
                    .bind(row_id)
                    .execute(&mut *tx)
                    .await?;
                    tx.commit().await?;
                    return Ok(());
                }
            }
        }

        insert_message_row_tx(&mut tx, sid, kind, thought_delta, body_delta, raw, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Upserts a tool call event keyed by `tool_call_id`, preserving non-empty prior fields.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_tool_event(
        &self,
        session_id: &str,
        tool_call_id: &str,
        title: Option<&str>,
        tool_kind: Option<&str>,
        status: Option<&str>,
        detail: Option<&str>,
        raw_json: Option<&str>,
    ) -> Result<()> {
        let sid = session_id.trim();
        let tcid = tool_call_id.trim();
        if sid.is_empty() || tcid.is_empty() {
            return Ok(());
        }
        let item_key = format!("tool:{tcid}");
        let now = now_epoch_secs();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let existing = sqlx::query(
            "SELECT title, tool_kind, status, body, raw_json
             FROM session_events WHERE session_id = ? AND item_key = ?",
        )
        .bind(sid)
        .bind(&item_key)
        .fetch_optional(&mut *tx)
        .await?;

        let prev_title: Option<String> = existing.as_ref().and_then(|r| r.get("title"));
        let prev_kind: Option<String> = existing.as_ref().and_then(|r| r.get("tool_kind"));
        let prev_status: Option<String> = existing.as_ref().and_then(|r| r.get("status"));
        let prev_body: String = existing
            .as_ref()
            .map_or_else(String::new, |r| r.get("body"));
        let prev_raw: Option<String> = existing.as_ref().and_then(|r| r.get("raw_json"));

        let next_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_bytes(s, 512).to_owned())
            .or(prev_title);
        let next_kind = tool_kind
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_bytes(s, 128).to_owned())
            .or(prev_kind);
        let next_status = status
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_bytes(s, 64).to_owned())
            .or(prev_status)
            .or_else(|| Some("in_progress".to_owned()));
        let next_body = detail.filter(|s| !s.is_empty()).map_or(prev_body, |s| {
            truncate_utf8_bytes(s, MAX_TOOL_FIELD_BYTES).to_owned()
        });
        let next_raw = raw_json
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_bytes(s, MAX_TOOL_FIELD_BYTES).to_owned())
            .or(prev_raw);

        sqlx::query(
            "INSERT INTO session_events
                (session_id, item_key, kind, tool_call_id, title, tool_kind, status, thought, body, raw_json, created_at, updated_at)
             VALUES (?, ?, 'tool', ?, ?, ?, ?, '', ?, ?, ?, ?)
             ON CONFLICT(session_id, item_key) DO UPDATE SET
                title = excluded.title,
                tool_kind = excluded.tool_kind,
                status = excluded.status,
                body = excluded.body,
                raw_json = excluded.raw_json,
                updated_at = excluded.updated_at",
        )
        .bind(sid)
        .bind(&item_key)
        .bind(tcid)
        .bind(&next_title)
        .bind(&next_kind)
        .bind(&next_status)
        .bind(&next_body)
        .bind(&next_raw)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Upserts the latest persistent plan JSON for `session_id` with a fresh monotonic row ID
    /// so same-second turns deterministically distinguish pre-turn and post-turn plans.
    pub async fn upsert_plan_event(&self, session_id: &str, raw_json: &str) -> Result<()> {
        let sid = session_id.trim();
        if sid.is_empty() || raw_json.trim().is_empty() {
            return Ok(());
        }
        let now = now_epoch_secs();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM session_events WHERE session_id = ? AND kind = 'plan'")
            .bind(sid)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO session_events
                (session_id, item_key, kind, thought, body, raw_json, created_at, updated_at)
             VALUES (?, 'plan:latest', 'plan', '', '', ?, ?, ?)",
        )
        .bind(sid)
        .bind(truncate_utf8_bytes(raw_json, MAX_TOOL_FIELD_BYTES))
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Returns the latest active plan JSON for `session_id` (ignoring stale plans from prior turns).
    pub async fn latest_plan_json(&self, session_id: &str) -> Result<Option<String>> {
        crate::plan_store::latest_active_plan_json(self.pool(), session_id).await
    }

    /// Clears the persisted plan snapshot when a brand-new user turn starts.
    pub async fn clear_plan_event(&self, session_id: &str) -> Result<()> {
        crate::plan_store::clear_plan_event(self.pool(), session_id).await
    }

    /// Reconciles lingering non-terminal steps in the persisted plan once a turn finishes/cancels.
    pub async fn finalize_plan_event(&self, session_id: &str, stop_reason: &str) -> Result<()> {
        crate::plan_store::finalize_plan_event(self.pool(), session_id, stop_reason).await
    }

    /// Reconciles any lingering `in_progress` or `pending` tool events for `session_id`
    /// once a turn finishes or is cancelled/interrupted.
    pub async fn finalize_in_progress_tools(
        &self,
        session_id: &str,
        final_status: &str,
    ) -> Result<()> {
        let sid = session_id.trim();
        if sid.is_empty() {
            return Ok(());
        }
        let now = now_epoch_secs();
        sqlx::query(
            "UPDATE session_events
             SET status = ?, updated_at = ?
             WHERE session_id = ? AND kind = 'tool'
               AND (status IS NULL OR status IN ('in_progress', 'pending'))",
        )
        .bind(final_status)
        .bind(now)
        .bind(sid)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Returns ordered persisted timeline events for `session_id`, falling back to legacy
    /// `session_turns_fts` rows only when `session_fts_sessions` records legacy entries.
    pub async fn list_session_events(
        &self,
        session_id: &str,
        limit: i64,
    ) -> Result<Vec<PersistedSessionEvent>> {
        let mut tx = self.pool().begin().await?;
        let events = list_session_events_conn(&mut tx, session_id, limit).await?;
        tx.commit().await?;
        Ok(events)
    }

    /// Atomically reads both ordered timeline events and the latest active plan JSON inside a
    /// single `SQLite` read transaction so snapshot consumers never observe split-turn state.
    pub async fn read_session_snapshot(
        &self,
        session_id: &str,
        limit: i64,
    ) -> Result<(Vec<PersistedSessionEvent>, Option<String>)> {
        let mut tx = self.pool().begin().await?;
        let events = list_session_events_conn(&mut tx, session_id, limit).await?;
        let plan_json =
            crate::plan_store::latest_active_plan_json_conn(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok((events, plan_json))
    }
}

async fn insert_message_row_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    sid: &str,
    kind: &str,
    thought: &str,
    body: &str,
    raw_json: Option<&str>,
    now: i64,
) -> Result<()> {
    let seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) + 1 FROM session_events")
        .fetch_one(&mut **tx)
        .await?;
    let nonce = EVENT_KEY_SEQ.fetch_add(1, Ordering::Relaxed);
    let item_key = format!("{kind}:{seq}:{nonce}");
    sqlx::query(
        "INSERT INTO session_events
            (session_id, item_key, kind, thought, body, raw_json, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(sid)
    .bind(&item_key)
    .bind(kind)
    .bind(truncate_utf8_bytes(thought, MAX_THOUGHT_BYTES))
    .bind(truncate_utf8_bytes(body, MAX_BODY_BYTES))
    .bind(raw_json.map(|s| truncate_utf8_bytes(s, MAX_TOOL_FIELD_BYTES)))
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn list_session_events_conn(
    conn: &mut sqlx::SqliteConnection,
    session_id: &str,
    limit: i64,
) -> Result<Vec<PersistedSessionEvent>> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Ok(Vec::new());
    }
    let cap = limit.clamp(1, 2000);
    let rows = sqlx::query(
        "SELECT item_key, kind, tool_call_id, title, tool_kind, status, thought, body, raw_json, updated_at
         FROM (
            SELECT id, item_key, kind, tool_call_id, title, tool_kind, status, thought, body, raw_json, updated_at
            FROM session_events
            WHERE session_id = ?
            ORDER BY id DESC
            LIMIT ?
         )
         ORDER BY id ASC",
    )
    .bind(sid)
    .bind(cap)
    .fetch_all(&mut *conn)
    .await?;

    if !rows.is_empty() {
        return Ok(rows
            .into_iter()
            .map(|r| PersistedSessionEvent {
                item_key: r.get("item_key"),
                kind: r.get("kind"),
                tool_call_id: r.get("tool_call_id"),
                title: r.get("title"),
                tool_kind: r.get("tool_kind"),
                status: r.get("status"),
                thought: r.get("thought"),
                body: r.get("body"),
                raw_json: r.get("raw_json"),
                updated_at: r.get("updated_at"),
            })
            .collect());
    }

    // Fast O(log N) PK check avoids scanning the unindexed `session_turns_fts` virtual table
    // whenever a brand-new or empty session is opened.
    let has_fts: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM session_fts_sessions WHERE session_id = ?")
            .bind(sid)
            .fetch_optional(&mut *conn)
            .await?;
    if has_fts.is_none() {
        return Ok(Vec::new());
    }

    // Legacy fallback: reconstruct coarse turns from FTS5 index for pre-migration sessions.
    let fts_rows = sqlx::query(
        "SELECT rowid, sender, body
         FROM session_turns_fts
         WHERE session_id = ?
         ORDER BY rowid ASC
         LIMIT ?",
    )
    .bind(sid)
    .bind(cap)
    .fetch_all(&mut *conn)
    .await?;

    let mut merged: Vec<PersistedSessionEvent> = Vec::new();
    for row in fts_rows {
        let rowid: i64 = row.get("rowid");
        let sender: String = row.get("sender");
        let body: String = row.get("body");
        let kind = if sender.eq_ignore_ascii_case("You") {
            "user"
        } else {
            "agent"
        };
        if let Some(last) = merged.last_mut()
            && last.kind == kind
        {
            last.body.push_str(&body);
            continue;
        }
        merged.push(PersistedSessionEvent {
            item_key: format!("fts:{rowid}"),
            kind: kind.to_owned(),
            tool_call_id: None,
            title: None,
            tool_kind: None,
            status: None,
            thought: String::new(),
            body,
            raw_json: None,
            updated_at: 0,
        });
    }
    Ok(merged)
}
