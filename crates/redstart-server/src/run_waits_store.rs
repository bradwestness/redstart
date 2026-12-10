//! SQLite WAL persistence for durable awakeables (`durable_waits`) and atomic park/wake transitions.

use anyhow::{Result, bail};
use sqlx::{Row, SqlitePool};

use crate::db_attention::now_epoch_millis;
use crate::host_identity::generate_host_id;
use crate::run_store::{SELECT_RUN_COLS, row_to_run};
use crate::run_store_steps::insert_step_tx;
use crate::run_types::{AgentRunRecord, RunStatus, sanitize_run_summary, validate_run_id};
pub use crate::run_waits_transitions::{
    cancel_wait_and_run, claim_wait_for_wake, mark_wait_hibernated, prune_terminal_waits,
};
use crate::run_waits_types::{
    DurableWaitRecord, MAX_LIST_WAITS, MAX_PENDING_WAITS_PER_RUN, MAX_PENDING_WAITS_TOTAL,
    MAX_WAIT_HINT_BYTES, MAX_WAIT_PROMPT_BYTES, MAX_WAIT_TITLE_BYTES, NewDurableWait, WaitKind,
    WaitStatus, sanitize_wait_options, sanitize_wait_text, validate_event_topic, validate_wait_id,
};

pub(crate) const SELECT_WAIT_COLS: &str =
    "wait_id, run_id, session_id, agent_id, kind, status, title,
    prompt, input_kind, options_json, topic, resume_hint, wake_at_ms, hibernated,
    resolved_payload_json, created_at, updated_at, resolved_at";

/// Creates the SQLite WAL `durable_waits` table and indexes.
pub async fn migrate_wait_tables(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS durable_waits (
            wait_id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            agent_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            status TEXT NOT NULL,
            title TEXT NOT NULL,
            prompt TEXT NOT NULL,
            input_kind TEXT,
            options_json TEXT,
            topic TEXT,
            resume_hint TEXT,
            wake_at_ms INTEGER,
            hibernated INTEGER NOT NULL DEFAULT 0,
            resolved_payload_json TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            resolved_at INTEGER
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_durable_waits_status_wake
         ON durable_waits(status, wake_at_ms)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_durable_waits_status_topic
         ON durable_waits(status, topic)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_durable_waits_run_status
         ON durable_waits(run_id, status)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

pub(crate) fn row_to_wait(row: &sqlx::sqlite::SqliteRow) -> Result<DurableWaitRecord> {
    let options_json: Option<String> = row.try_get("options_json")?;
    let options: Vec<String> = options_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
        .unwrap_or_default();
    let hibernated_i64: i64 = row.try_get("hibernated")?;
    Ok(DurableWaitRecord {
        wait_id: row.try_get("wait_id")?,
        run_id: row.try_get("run_id")?,
        session_id: row.try_get("session_id")?,
        agent_id: row.try_get("agent_id")?,
        kind: WaitKind::parse(&row.try_get::<String, _>("kind")?)?,
        status: WaitStatus::parse(&row.try_get::<String, _>("status")?)?,
        title: row.try_get("title")?,
        prompt: row.try_get("prompt")?,
        input_kind: row.try_get("input_kind")?,
        options,
        topic: row.try_get("topic")?,
        resume_hint: row.try_get("resume_hint")?,
        wake_at_ms: row.try_get("wake_at_ms")?,
        hibernated: hibernated_i64 != 0,
        resolved_payload_json: row.try_get("resolved_payload_json")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        resolved_at: row.try_get("resolved_at")?,
    })
}

struct NormalizedWaitInput {
    kind: WaitKind,
    title: String,
    prompt: String,
    input_kind: Option<String>,
    options: Vec<String>,
    options_json: Option<String>,
    topic: Option<String>,
    resume_hint: Option<String>,
    wake_at_ms: Option<i64>,
}

fn normalize_new_wait(input: NewDurableWait) -> Result<NormalizedWaitInput> {
    let topic = match input.topic {
        Some(raw) if !raw.trim().is_empty() => Some(validate_event_topic(&raw)?),
        _ => None,
    };
    if input.kind == WaitKind::Event && topic.is_none() {
        bail!("event wait requires a non-empty `topic`");
    }
    if input.kind == WaitKind::Timer && input.wake_at_ms.is_none() {
        bail!("timer wait requires `wake_at_ms`");
    }
    let title = sanitize_run_summary(&input.title, MAX_WAIT_TITLE_BYTES);
    let title = if title.is_empty() {
        match input.kind {
            WaitKind::Human => "Awaiting human response".to_owned(),
            WaitKind::Timer => "Scheduled wake".to_owned(),
            WaitKind::Event => format!("Waiting for {}", topic.as_deref().unwrap_or("event")),
        }
    } else {
        title
    };
    let prompt = sanitize_wait_text(&input.prompt, MAX_WAIT_PROMPT_BYTES);
    let options = sanitize_wait_options(input.options);
    let options_json = (!options.is_empty())
        .then(|| serde_json::to_string(&options))
        .transpose()?;
    let resume_hint = input
        .resume_hint
        .as_deref()
        .map(|s| sanitize_wait_text(s, MAX_WAIT_HINT_BYTES))
        .filter(|s| !s.is_empty());
    let input_kind = input.input_kind.map(|k| k.as_str().to_owned());
    Ok(NormalizedWaitInput {
        kind: input.kind,
        title,
        prompt,
        input_kind,
        options,
        options_json,
        topic,
        resume_hint,
        wake_at_ms: input.wake_at_ms,
    })
}

async fn validate_park_capacity_and_run_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    clean_run_id: &str,
    expected_attempt: Option<i64>,
) -> Result<AgentRunRecord> {
    let total_pending: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM durable_waits WHERE status = 'pending'")
            .fetch_one(&mut **tx)
            .await?;
    if total_pending >= MAX_PENDING_WAITS_TOTAL {
        bail!("too many pending durable waits (limit {MAX_PENDING_WAITS_TOTAL})");
    }
    let run_pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM durable_waits WHERE run_id = ? AND status = 'pending'",
    )
    .bind(clean_run_id)
    .fetch_one(&mut **tx)
    .await?;
    if run_pending >= MAX_PENDING_WAITS_PER_RUN {
        bail!("too many pending durable waits for run `{clean_run_id}`");
    }

    let run_sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let Some(run_row) = sqlx::query(sqlx::AssertSqlSafe(run_sql))
        .bind(clean_run_id)
        .fetch_optional(&mut **tx)
        .await?
    else {
        bail!("durable run `{clean_run_id}` not found");
    };
    let run = row_to_run(&run_row)?;
    if run.status != RunStatus::Running {
        bail!(
            "cannot park run `{clean_run_id}` because status is `{}`",
            run.status.as_str()
        );
    }
    if let Some(exp) = expected_attempt
        && run.attempt_count != exp
    {
        bail!("run `{clean_run_id}` attempt mismatch");
    }
    Ok(run)
}

/// Atomically parks a `running` durable run and inserts its persistent `durable_waits` row.
pub async fn park_run_with_wait(
    pool: &SqlitePool,
    run_id: &str,
    expected_attempt: Option<i64>,
    input: NewDurableWait,
) -> Result<(DurableWaitRecord, AgentRunRecord)> {
    let clean_run_id = validate_run_id(run_id)?;
    let norm = normalize_new_wait(input)?;
    let wait_id = format!("wait-{}", generate_host_id());
    let now = now_epoch_millis();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut run =
        validate_park_capacity_and_run_tx(&mut tx, &clean_run_id, expected_attempt).await?;

    sqlx::query(
        "INSERT INTO durable_waits (
            wait_id, run_id, session_id, agent_id, kind, status, title, prompt,
            input_kind, options_json, topic, resume_hint, wake_at_ms, hibernated,
            resolved_payload_json, created_at, updated_at, resolved_at
         ) VALUES (?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?, ?, ?, ?, 0, NULL, ?, ?, NULL)",
    )
    .bind(&wait_id)
    .bind(&run.run_id)
    .bind(&run.session_id)
    .bind(&run.agent_id)
    .bind(norm.kind.as_str())
    .bind(&norm.title)
    .bind(&norm.prompt)
    .bind(&norm.input_kind)
    .bind(&norm.options_json)
    .bind(&norm.topic)
    .bind(&norm.resume_hint)
    .bind(norm.wake_at_ms)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    let updated = sqlx::query(
        "UPDATE agent_runs
         SET status = 'parked', interrupt_reason = NULL, updated_at = ?
         WHERE run_id = ? AND status = 'running'",
    )
    .bind(now)
    .bind(&run.run_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        bail!("run `{clean_run_id}` transitioned concurrently while parking");
    }

    let step_summary = sanitize_run_summary(
        &format!("Parked ({}): {}", norm.kind.as_str(), norm.title),
        256,
    );
    insert_step_tx(
        &mut tx,
        &run.run_id,
        "wait_parked",
        &step_summary,
        Some(&serde_json::json!({ "wait_id": wait_id, "kind": norm.kind.as_str() }).to_string()),
        None,
        now,
    )
    .await?;

    tx.commit().await?;

    run.status = RunStatus::Parked;
    run.updated_at = now;
    let wait = DurableWaitRecord {
        wait_id,
        run_id: run.run_id.clone(),
        session_id: run.session_id.clone(),
        agent_id: run.agent_id.clone(),
        kind: norm.kind,
        status: WaitStatus::Pending,
        title: norm.title,
        prompt: norm.prompt,
        input_kind: norm.input_kind,
        options: norm.options,
        topic: norm.topic,
        resume_hint: norm.resume_hint,
        wake_at_ms: norm.wake_at_ms,
        hibernated: false,
        resolved_payload_json: None,
        created_at: now,
        updated_at: now,
        resolved_at: None,
    };
    Ok((wait, run))
}

/// Fetches a single durable wait by `wait_id`.
pub async fn get_durable_wait(
    pool: &SqlitePool,
    wait_id: &str,
) -> Result<Option<DurableWaitRecord>> {
    let clean_id = validate_wait_id(wait_id)?;
    let sql = format!("SELECT {SELECT_WAIT_COLS} FROM durable_waits WHERE wait_id = ?");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&clean_id)
        .fetch_optional(pool)
        .await?;
    row.as_ref().map(row_to_wait).transpose()
}

/// Lists durable waits filtered by optional `status` and `kind`, ordered most recently updated first.
pub async fn list_durable_waits(
    pool: &SqlitePool,
    status: Option<WaitStatus>,
    kind: Option<WaitKind>,
    limit: usize,
) -> Result<Vec<DurableWaitRecord>> {
    let lim = i64::try_from(limit.clamp(1, MAX_LIST_WAITS)).unwrap_or(64);
    let rows = match (status, kind) {
        (Some(st), Some(kd)) => {
            let sql = format!(
                "SELECT {SELECT_WAIT_COLS} FROM durable_waits
                 WHERE status = ? AND kind = ?
                 ORDER BY created_at DESC LIMIT ?"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(st.as_str())
                .bind(kd.as_str())
                .bind(lim)
                .fetch_all(pool)
                .await?
        }
        (Some(st), None) => {
            let sql = format!(
                "SELECT {SELECT_WAIT_COLS} FROM durable_waits
                 WHERE status = ?
                 ORDER BY created_at DESC LIMIT ?"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(st.as_str())
                .bind(lim)
                .fetch_all(pool)
                .await?
        }
        (None, Some(kd)) => {
            let sql = format!(
                "SELECT {SELECT_WAIT_COLS} FROM durable_waits
                 WHERE kind = ?
                 ORDER BY created_at DESC LIMIT ?"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(kd.as_str())
                .bind(lim)
                .fetch_all(pool)
                .await?
        }
        (None, None) => {
            let sql = format!(
                "SELECT {SELECT_WAIT_COLS} FROM durable_waits
                 ORDER BY created_at DESC LIMIT ?"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(lim)
                .fetch_all(pool)
                .await?
        }
    };
    rows.iter().map(row_to_wait).collect()
}

/// Lists pending waits whose `wake_at_ms` deadline is due (`<= now_ms`).
pub async fn list_due_waits(
    pool: &SqlitePool,
    now_ms: i64,
    limit: usize,
) -> Result<Vec<DurableWaitRecord>> {
    let lim = i64::try_from(limit.clamp(1, 32)).unwrap_or(16);
    let sql = format!(
        "SELECT {SELECT_WAIT_COLS} FROM durable_waits
         WHERE status = 'pending' AND wake_at_ms IS NOT NULL AND wake_at_ms <= ?
         ORDER BY wake_at_ms ASC LIMIT ?"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(now_ms)
        .bind(lim)
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_wait).collect()
}

/// Lists pending `event` waits subscribed to `topic`.
pub async fn list_pending_waits_by_topic(
    pool: &SqlitePool,
    topic: &str,
    limit: usize,
) -> Result<Vec<DurableWaitRecord>> {
    let clean_topic = validate_event_topic(topic)?;
    let lim = i64::try_from(limit.clamp(1, 32)).unwrap_or(16);
    let sql = format!(
        "SELECT {SELECT_WAIT_COLS} FROM durable_waits
         WHERE status = 'pending' AND kind = 'event' AND topic = ?
         ORDER BY created_at ASC LIMIT ?"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&clean_topic)
        .bind(lim)
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_wait).collect()
}
