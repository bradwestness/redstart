use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use sqlx::{Row, SqlitePool};

use crate::db::QueuedPromptRecord;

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

/// Creates the `queued_prompts` table and index if they do not exist yet.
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
            created_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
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
        return display_label.to_owned();
    }
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !clean.is_empty() {
        return clean;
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
    }
}

pub async fn enqueue_prompt(
    pool: &SqlitePool,
    input: &EnqueuePromptInput<'_>,
) -> Result<QueuedPromptRecord> {
    let rec = QueuedPromptRecord {
        id: next_queue_id(),
        session_id: input.session_id.trim().to_owned(),
        agent_id: input.agent_id.trim().to_owned(),
        cwd: input.cwd.trim().to_owned(),
        text: input.text.to_owned(),
        blocks_json: input.blocks_json.to_owned(),
        display_label: input.display_label.to_owned(),
        attachment_count: input.attachment_count,
        created_at: now_millis(),
    };
    sqlx::query(
        "INSERT INTO queued_prompts
            (id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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

pub async fn list_queued_prompts(
    pool: &SqlitePool,
    session_id: Option<&str>,
) -> Result<Vec<QueuedPromptRecord>> {
    let rows = if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query(
            "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at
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
            "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at
             FROM queued_prompts
             ORDER BY created_at ASC, id ASC
             LIMIT 200",
        )
        .fetch_all(pool)
        .await?
    };
    Ok(rows.iter().map(row_to_record).collect())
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
        "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at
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
        "SELECT id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at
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

/// Re-inserts a previously popped prompt preserving its original `id` and `created_at`
/// so transient setup/busy failures never drop queued user prompts.
pub async fn requeue_prompt(pool: &SqlitePool, rec: &QueuedPromptRecord) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO queued_prompts
            (id, session_id, agent_id, cwd, text, blocks_json, display_label, attachment_count, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ServerDb;

    #[tokio::test]
    async fn enqueues_lists_pops_and_takes_prompts_in_fifo_order() {
        let db = ServerDb::open_in_memory().await.expect("db");
        let a = enqueue_prompt(
            db.pool(),
            &EnqueuePromptInput {
                session_id: "s1",
                agent_id: "agy",
                cwd: "/repo",
                text: "first",
                blocks_json: "[]",
                display_label: "first",
                attachment_count: 0,
            },
        )
        .await
        .expect("enqueue 1");
        let b = enqueue_prompt(
            db.pool(),
            &EnqueuePromptInput {
                session_id: "s1",
                agent_id: "agy",
                cwd: "/repo",
                text: "second",
                blocks_json: "[]",
                display_label: "second",
                attachment_count: 0,
            },
        )
        .await
        .expect("enqueue 2");
        let _c = enqueue_prompt(
            db.pool(),
            &EnqueuePromptInput {
                session_id: "s2",
                agent_id: "qwen",
                cwd: "/repo",
                text: "other",
                blocks_json: "[]",
                display_label: "other",
                attachment_count: 0,
            },
        )
        .await
        .expect("enqueue 3");

        let s1 = list_queued_prompts(db.pool(), Some("s1"))
            .await
            .expect("list s1");
        assert_eq!(s1.len(), 2);
        assert_eq!(s1[0].id, a.id);
        assert_eq!(s1[1].id, b.id);

        let taken = take_queued_prompt(db.pool(), &b.id)
            .await
            .expect("take b")
            .expect("present");
        assert_eq!(taken.text, "second");

        let popped = pop_next_queued_prompt(db.pool(), "s1")
            .await
            .expect("pop s1")
            .expect("present");
        assert_eq!(popped.text, "first");
        assert!(
            pop_next_queued_prompt(db.pool(), "s1")
                .await
                .expect("empty")
                .is_none()
        );
        assert_eq!(
            list_queued_session_ids(db.pool()).await.expect("sids"),
            vec!["s2".to_owned()]
        );

        // Requeue preserves original id and FIFO position ahead of newer items.
        requeue_prompt(db.pool(), &popped).await.expect("requeue");
        let after_requeue = list_queued_prompts(db.pool(), Some("s1"))
            .await
            .expect("list after requeue");
        assert_eq!(after_requeue.len(), 1);
        assert_eq!(after_requeue[0].id, popped.id);
    }
}
