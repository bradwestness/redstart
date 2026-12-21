use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use sqlx::{Row, SqlitePool};

use crate::db::{QueuedPromptRecord, QueuedPromptSummary};

pub(crate) const MAX_QUEUED_PER_SESSION: i64 = 50;
pub(crate) const MAX_QUEUED_GLOBAL: i64 = 200;
pub(crate) const MAX_QUEUE_ITEM_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_QUEUE_SESSION_ID_BYTES: usize = 256;
pub(crate) const MAX_QUEUE_AGENT_ID_BYTES: usize = 64;
pub(crate) const MAX_QUEUE_CWD_BYTES: usize = 4096;
const MAX_QUEUE_LABEL_CHARS: usize = 240;
pub(crate) const MAX_QUEUE_SUMMARY_TEXT_CHARS: usize = 4096;

/// Validates per-field metadata bounds and total byte size for queued/steered prompts.
#[must_use]
pub fn validate_queue_payload_bounds(
    session_id: &str,
    agent_id: &str,
    cwd: &str,
    text: &str,
    blocks_json: &str,
) -> bool {
    let sid_len = session_id.trim().len();
    let aid_len = agent_id.trim().len();
    let cwd_len = cwd.trim().len();
    sid_len <= MAX_QUEUE_SESSION_ID_BYTES
        && aid_len <= MAX_QUEUE_AGENT_ID_BYTES
        && cwd_len <= MAX_QUEUE_CWD_BYTES
        && sid_len
            .saturating_add(aid_len)
            .saturating_add(cwd_len)
            .saturating_add(text.len())
            .saturating_add(blocks_json.len())
            <= MAX_QUEUE_ITEM_BYTES
}

static QUEUE_ID_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_millis() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

fn next_queue_id() -> String {
    let seq = QUEUE_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("q-{}-{seq:010}", now_millis())
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().nth(max_chars).is_some() {
        out.push('…');
    }
    out
}

/// Failure modes for bounded prompt queue insertion.
#[derive(Debug)]
pub enum EnqueueError {
    SessionLimitReached,
    GlobalLimitReached,
    PayloadTooLarge,
    Db(anyhow::Error),
}

impl EnqueueError {
    #[must_use]
    pub fn client_message(&self) -> Option<&'static str> {
        match self {
            Self::SessionLimitReached => {
                Some("Prompt queue limit reached for this session (max 50).")
            }
            Self::GlobalLimitReached => Some("Global prompt queue limit reached (max 200)."),
            Self::PayloadTooLarge => Some("Queued prompt payload exceeds maximum allowed size."),
            Self::Db(_) => None,
        }
    }
}

/// Creates the `queued_prompts` table and index if they do not exist yet, and migrates
/// `requeue_count` / `dispatched_once` columns idempotently on existing databases.
pub async fn migrate_queue_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS queued_prompts (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            agent_id TEXT NOT NULL DEFAULT '',
            cwd TEXT NOT NULL DEFAULT '.',
            text TEXT NOT NULL DEFAULT '',
            blocks_json TEXT NOT NULL DEFAULT '[]',
            display_label TEXT NOT NULL DEFAULT '',
            attachment_count INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            requeue_count INTEGER NOT NULL DEFAULT 0,
            dispatched_once INTEGER NOT NULL DEFAULT 0
        )",
    )
    .execute(pool)
    .await?;
    let cols = sqlx::query("PRAGMA table_info(queued_prompts)")
        .fetch_all(pool)
        .await?;
    let has_col = |name: &str| {
        cols.iter()
            .any(|r| r.try_get::<String, _>("name").is_ok_and(|c| c == name))
    };
    if !has_col("requeue_count") {
        sqlx::query(
            "ALTER TABLE queued_prompts ADD COLUMN requeue_count INTEGER NOT NULL DEFAULT 0",
        )
        .execute(pool)
        .await?;
    }
    if !has_col("dispatched_once") {
        sqlx::query(
            "ALTER TABLE queued_prompts ADD COLUMN dispatched_once INTEGER NOT NULL DEFAULT 0",
        )
        .execute(pool)
        .await?;
    }
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_queued_prompts_session_created
         ON queued_prompts(session_id, created_at, id)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Builds a clean single-line queue preview label from user text and attachment count.
#[must_use]
pub fn build_queue_label(display_label: &str, text: &str, attachment_count: i64) -> String {
    if !display_label.trim().is_empty() {
        return truncate_chars(display_label.trim(), MAX_QUEUE_LABEL_CHARS);
    }
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !clean.is_empty() {
        return truncate_chars(&clean, MAX_QUEUE_LABEL_CHARS);
    }
    if attachment_count == 1 {
        "[1 attachment]".to_owned()
    } else {
        format!("[{} attachments]", attachment_count.max(1))
    }
}

/// Parameters for inserting a new prompt into the host-side `SQLite` queue.
pub struct EnqueuePromptInput<'a> {
    pub session_id: &'a str,
    pub agent_id: &'a str,
    pub cwd: &'a str,
    pub text: &'a str,
    pub blocks_json: &'a str,
    pub display_label: &'a str,
    pub attachment_count: i64,
}

fn row_to_record(r: &sqlx::sqlite::SqliteRow) -> QueuedPromptRecord {
    QueuedPromptRecord {
        id: r.get("id"),
        session_id: r.get("session_id"),
        agent_id: r.get("agent_id"),
        cwd: r.get("cwd"),
        text: r.get("text"),
        blocks_json: r.get("blocks_json"),
        display_label: r.get("display_label"),
        attachment_count: r.get("attachment_count"),
        created_at: r.get("created_at"),
        requeue_count: r.get("requeue_count"),
        dispatched_once: r.get::<i64, _>("dispatched_once") != 0,
    }
}

fn row_to_summary(r: &sqlx::sqlite::SqliteRow) -> QueuedPromptSummary {
    let raw_text: String = r.get("text");
    QueuedPromptSummary {
        id: r.get("id"),
        session_id: r.get("session_id"),
        agent_id: r.get("agent_id"),
        cwd: r.get("cwd"),
        text: truncate_chars(&raw_text, MAX_QUEUE_SUMMARY_TEXT_CHARS),
        display_label: r.get("display_label"),
        attachment_count: r.get("attachment_count"),
        created_at: r.get("created_at"),
    }
}

fn build_record_from_input(input: &EnqueuePromptInput<'_>) -> QueuedPromptRecord {
    QueuedPromptRecord {
        id: next_queue_id(),
        session_id: input.session_id.trim().to_owned(),
        agent_id: input.agent_id.trim().to_owned(),
        cwd: input.cwd.trim().to_owned(),
        text: input.text.to_owned(),
        blocks_json: input.blocks_json.to_owned(),
        display_label: truncate_chars(input.display_label, MAX_QUEUE_LABEL_CHARS),
        attachment_count: input.attachment_count,
        created_at: now_millis(),
        requeue_count: 0,
        dispatched_once: false,
    }
}

pub async fn enqueue_prompt(
    pool: &SqlitePool,
    input: &EnqueuePromptInput<'_>,
) -> Result<QueuedPromptRecord> {
    let rec = build_record_from_input(input);
    sqlx::query(
        "INSERT INTO queued_prompts
            (id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0)",
    )
    .bind(&rec.id)
    .bind(&rec.session_id)
    .bind(&rec.agent_id)
    .bind(&rec.cwd)
    .bind(&rec.text)
    .bind(&rec.blocks_json)
    .bind(&rec.display_label)
    .bind(rec.attachment_count)
    .bind(rec.created_at)
    .execute(pool)
    .await?;
    Ok(rec)
}

async fn insert_record_bounded_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    rec: &QueuedPromptRecord,
    max_per_session: i64,
    max_global: i64,
    ignore_conflict: bool,
) -> std::result::Result<(), EnqueueError> {
    if !validate_queue_payload_bounds(
        &rec.session_id,
        &rec.agent_id,
        &rec.cwd,
        &rec.text,
        &rec.blocks_json,
    ) {
        return Err(EnqueueError::PayloadTooLarge);
    }
    let session_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM queued_prompts WHERE session_id = ?1")
            .bind(&rec.session_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|e| EnqueueError::Db(e.into()))?;
    if session_count >= max_per_session {
        return Err(EnqueueError::SessionLimitReached);
    }
    let total_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queued_prompts")
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| EnqueueError::Db(e.into()))?;
    if total_count >= max_global {
        return Err(EnqueueError::GlobalLimitReached);
    }
    let sql = if ignore_conflict {
        "INSERT OR IGNORE INTO queued_prompts
            (id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
    } else {
        "INSERT INTO queued_prompts
            (id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
    };
    sqlx::query(sql)
        .bind(&rec.id)
        .bind(&rec.session_id)
        .bind(&rec.agent_id)
        .bind(&rec.cwd)
        .bind(&rec.text)
        .bind(&rec.blocks_json)
        .bind(&rec.display_label)
        .bind(rec.attachment_count)
        .bind(rec.created_at)
        .bind(rec.requeue_count)
        .bind(i64::from(rec.dispatched_once))
        .execute(&mut **tx)
        .await
        .map_err(|e| EnqueueError::Db(e.into()))?;
    Ok(())
}

async fn insert_record_bounded(
    pool: &SqlitePool,
    rec: &QueuedPromptRecord,
    max_per_session: i64,
    max_global: i64,
    ignore_conflict: bool,
) -> std::result::Result<(), EnqueueError> {
    if !validate_queue_payload_bounds(
        &rec.session_id,
        &rec.agent_id,
        &rec.cwd,
        &rec.text,
        &rec.blocks_json,
    ) {
        return Err(EnqueueError::PayloadTooLarge);
    }
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|e| EnqueueError::Db(e.into()))?;
    insert_record_bounded_in_tx(&mut tx, rec, max_per_session, max_global, ignore_conflict).await?;
    tx.commit().await.map_err(|e| EnqueueError::Db(e.into()))?;
    Ok(())
}

/// Inserts a prompt inside an existing `BEGIN IMMEDIATE` transaction while enforcing per-session,
/// global, and payload-size caps atomically alongside caller mutations.
pub(crate) async fn enqueue_prompt_bounded_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    input: &EnqueuePromptInput<'_>,
    max_per_session: i64,
    max_global: i64,
) -> std::result::Result<QueuedPromptRecord, EnqueueError> {
    let rec = build_record_from_input(input);
    insert_record_bounded_in_tx(tx, &rec, max_per_session, max_global, false).await?;
    Ok(rec)
}

/// Atomically checks per-session and global queue caps plus per-item payload size inside a single
/// `BEGIN IMMEDIATE` transaction before inserting into `queued_prompts`.
pub async fn enqueue_prompt_bounded(
    pool: &SqlitePool,
    input: &EnqueuePromptInput<'_>,
    max_per_session: i64,
    max_global: i64,
) -> std::result::Result<QueuedPromptRecord, EnqueueError> {
    let rec = build_record_from_input(input);
    insert_record_bounded(pool, &rec, max_per_session, max_global, false).await?;
    Ok(rec)
}

/// Transactionally inserts an ad-hoc steer record into `queued_prompts` only if within caps.
pub async fn requeue_prompt_bounded(
    pool: &SqlitePool,
    rec: &QueuedPromptRecord,
    max_per_session: i64,
    max_global: i64,
) -> std::result::Result<(), EnqueueError> {
    insert_record_bounded(pool, rec, max_per_session, max_global, true).await
}

pub async fn count_queued_prompts_for_session(pool: &SqlitePool, session_id: &str) -> Result<i64> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM queued_prompts WHERE session_id = ?1")
            .bind(session_id.trim())
            .fetch_one(pool)
            .await?;
    Ok(count)
}

pub async fn list_queued_prompts(
    pool: &SqlitePool,
    session_id: Option<&str>,
) -> Result<Vec<QueuedPromptRecord>> {
    let rows = if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query(
            "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once
             FROM queued_prompts
             WHERE session_id = ?1
             ORDER BY created_at ASC, id ASC
             LIMIT 100",
        )
        .bind(sid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once
             FROM queued_prompts
             ORDER BY created_at ASC, id ASC
             LIMIT 200",
        )
        .fetch_all(pool)
        .await?
    };
    Ok(rows.iter().map(row_to_record).collect())
}

/// Lists metadata-only prompt summaries without loading `blocks_json` into RAM.
pub async fn list_queued_prompt_summaries(
    pool: &SqlitePool,
    session_id: Option<&str>,
) -> Result<Vec<QueuedPromptSummary>> {
    let rows = if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query(
            "SELECT id, session_id, agent_id, cwd, substr(text, 1, 4097) AS text, display_label, attachment_count, created_at
             FROM queued_prompts
             WHERE session_id = ?1
             ORDER BY created_at ASC, id ASC
             LIMIT 100",
        )
        .bind(sid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            "SELECT id, session_id, agent_id, cwd, substr(text, 1, 4097) AS text, display_label, attachment_count, created_at
             FROM queued_prompts
             ORDER BY created_at ASC, id ASC
             LIMIT 200",
        )
        .fetch_all(pool)
        .await?
    };
    Ok(rows.iter().map(row_to_summary).collect())
}

pub async fn list_queued_session_ids(pool: &SqlitePool) -> Result<Vec<String>> {
    let rows = sqlx::query("SELECT DISTINCT session_id FROM queued_prompts LIMIT 100")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|r| r.get("session_id")).collect())
}

pub async fn pop_next_queued_prompt(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<QueuedPromptRecord>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once
         FROM queued_prompts
         WHERE session_id = ?1
         ORDER BY created_at ASC, id ASC
         LIMIT 1",
    )
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let rec = row_to_record(&r);
    sqlx::query("DELETE FROM queued_prompts WHERE id = ?1")
        .bind(&rec.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(rec))
}

pub async fn take_queued_prompt(pool: &SqlitePool, id: &str) -> Result<Option<QueuedPromptRecord>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once
         FROM queued_prompts WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let rec = row_to_record(&r);
    sqlx::query("DELETE FROM queued_prompts WHERE id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(rec))
}

/// Re-inserts a previously popped prompt preserving its original `id`, `created_at`,
/// `requeue_count`, and `dispatched_once` so transient failures never drop or duplicate prompts.
pub async fn requeue_prompt(pool: &SqlitePool, rec: &QueuedPromptRecord) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO queued_prompts
            (id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at, requeue_count, dispatched_once)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .bind(&rec.id)
    .bind(&rec.session_id)
    .bind(&rec.agent_id)
    .bind(&rec.cwd)
    .bind(&rec.text)
    .bind(&rec.blocks_json)
    .bind(&rec.display_label)
    .bind(rec.attachment_count)
    .bind(rec.created_at)
    .bind(rec.requeue_count)
    .bind(i64::from(rec.dispatched_once))
    .execute(pool)
    .await?;
    Ok(())
}
