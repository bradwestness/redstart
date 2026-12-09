use anyhow::{Result, bail};
use sqlx::{Row, SqlitePool};

use crate::db::truncate_utf8_bytes;
use crate::db_attention::now_epoch_millis;
use crate::run_store::{SELECT_RUN_COLS, row_to_run};
use crate::run_types::{
    AgentRunRecord, MAX_STEP_DETAIL_BYTES, MAX_STEP_SUMMARY_BYTES, MAX_STEPS_PER_RUN, RunStatus,
    RunStepRecord, sanitize_run_summary, validate_run_id,
};

const MAX_DIFF_SUMMARY_BYTES: usize = 256;
const MAX_INTERRUPT_REASON_BYTES: usize = 256;
const MAX_CHECKPOINT_REF_BYTES: usize = 256;

fn row_to_step(row: &sqlx::sqlite::SqliteRow) -> Result<RunStepRecord> {
    Ok(RunStepRecord {
        id: row.try_get("id")?,
        run_id: row.try_get("run_id")?,
        step_index: row.try_get("step_index")?,
        kind: row.try_get("kind")?,
        summary: row.try_get("summary")?,
        detail_json: row.try_get("detail_json")?,
        checkpoint_ref: row.try_get("checkpoint_ref")?,
        created_at: row.try_get("created_at")?,
    })
}

/// Lists append-only steps for a durable run in chronological order.
pub async fn list_run_steps(pool: &SqlitePool, run_id: &str) -> Result<Vec<RunStepRecord>> {
    let clean = validate_run_id(run_id)?;
    let cap = i64::try_from(MAX_STEPS_PER_RUN).unwrap_or(256);
    let rows = sqlx::query(
        "SELECT id, run_id, step_index, kind, summary, detail_json, checkpoint_ref, created_at
         FROM run_steps
         WHERE run_id = ?
         ORDER BY id ASC
         LIMIT ?",
    )
    .bind(&clean)
    .bind(cap)
    .fetch_all(pool)
    .await?;
    rows.iter().map(row_to_step).collect()
}

/// Appends a bounded step entry to `run_steps` and updates `current_step` / last tool or plan hint.
pub async fn append_run_step(
    pool: &SqlitePool,
    run_id: &str,
    kind: &str,
    summary: &str,
    detail_json: Option<&str>,
    checkpoint_ref: Option<&str>,
) -> Result<i64> {
    let clean_id = validate_run_id(run_id)?;
    let now = now_epoch_millis();
    let clean_summary = sanitize_run_summary(summary, MAX_STEP_SUMMARY_BYTES);
    let clean_detail = detail_json.map(|d| truncate_utf8_bytes(d, MAX_STEP_DETAIL_BYTES));
    let clean_ref = checkpoint_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8_bytes(s, MAX_CHECKPOINT_REF_BYTES));

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM run_steps WHERE run_id = ?")
        .bind(&clean_id)
        .fetch_one(&mut *tx)
        .await?;
    let next_step = count;
    if usize::try_from(count).unwrap_or(usize::MAX) < MAX_STEPS_PER_RUN {
        sqlx::query(
            "INSERT INTO run_steps (run_id, step_index, kind, summary, detail_json, checkpoint_ref, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&clean_id)
        .bind(next_step)
        .bind(kind)
        .bind(&clean_summary)
        .bind(clean_detail)
        .bind(clean_ref)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }

    match kind {
        "tool_call" => {
            sqlx::query(
                "UPDATE agent_runs
                 SET current_step = ?, last_tool_title = ?, updated_at = ?
                 WHERE run_id = ?",
            )
            .bind(next_step)
            .bind(&clean_summary)
            .bind(now)
            .bind(&clean_id)
            .execute(&mut *tx)
            .await?;
        }
        "plan_update" => {
            sqlx::query(
                "UPDATE agent_runs
                 SET current_step = ?, last_plan_step = ?, updated_at = ?
                 WHERE run_id = ?",
            )
            .bind(next_step)
            .bind(&clean_summary)
            .bind(now)
            .bind(&clean_id)
            .execute(&mut *tx)
            .await?;
        }
        _ => {
            sqlx::query("UPDATE agent_runs SET current_step = ?, updated_at = ? WHERE run_id = ?")
                .bind(next_step)
                .bind(now)
                .bind(&clean_id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(next_step)
}

/// Inserts a bounded step row inside an already-open `BEGIN IMMEDIATE` transaction.
pub(crate) async fn insert_step_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    run_id: &str,
    kind: &str,
    summary: &str,
    detail_json: Option<&str>,
    checkpoint_ref: Option<&str>,
    now_ms: i64,
) -> Result<i64> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM run_steps WHERE run_id = ?")
        .bind(run_id)
        .fetch_one(&mut **tx)
        .await?;
    let clean_summary = sanitize_run_summary(summary, MAX_STEP_SUMMARY_BYTES);
    let clean_detail = detail_json.map(|s| truncate_utf8_bytes(s, MAX_STEP_DETAIL_BYTES));
    let clean_ref = checkpoint_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8_bytes(s, MAX_CHECKPOINT_REF_BYTES));
    if usize::try_from(count).unwrap_or(usize::MAX) < MAX_STEPS_PER_RUN {
        sqlx::query(
            "INSERT INTO run_steps (run_id, step_index, kind, summary, detail_json, checkpoint_ref, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(run_id)
        .bind(count)
        .bind(kind)
        .bind(&clean_summary)
        .bind(clean_detail)
        .bind(clean_ref)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
    }
    Ok(count)
}

/// Records the pre-turn or post-turn hidden Git checkpoint ref & commit SHA on a run.
pub async fn record_run_checkpoint(
    pool: &SqlitePool,
    run_id: &str,
    is_pre_turn: bool,
    checkpoint_ref: &str,
    commit_sha: &str,
) -> Result<()> {
    let clean_id = validate_run_id(run_id)?;
    let now = now_epoch_millis();
    let sql = if is_pre_turn {
        "UPDATE agent_runs
         SET pre_turn_checkpoint_ref = ?, pre_turn_commit_sha = ?, updated_at = ?
         WHERE run_id = ?"
    } else {
        "UPDATE agent_runs
         SET post_turn_checkpoint_ref = ?, post_turn_commit_sha = ?, updated_at = ?
         WHERE run_id = ?"
    };
    sqlx::query(sql)
        .bind(truncate_utf8_bytes(
            checkpoint_ref,
            MAX_CHECKPOINT_REF_BYTES,
        ))
        .bind(truncate_utf8_bytes(commit_sha, 64))
        .bind(now)
        .bind(&clean_id)
        .execute(pool)
        .await?;
    let kind = if is_pre_turn {
        "checkpoint_pre"
    } else {
        "checkpoint_post"
    };
    let summary = if is_pre_turn {
        format!("Captured pre-turn checkpoint ({checkpoint_ref})")
    } else {
        format!("Captured post-turn checkpoint ({checkpoint_ref})")
    };
    let _ = append_run_step(pool, &clean_id, kind, &summary, None, Some(checkpoint_ref)).await;
    Ok(())
}

/// Marks a single `running` durable run (`run_id`) as `interrupted`.
pub async fn mark_run_interrupted(
    pool: &SqlitePool,
    run_id: &str,
    reason: &str,
) -> Result<Option<AgentRunRecord>> {
    mark_run_interrupted_for_attempt(pool, run_id, None, reason).await
}

/// Marks a single `running` durable run (`run_id`) as `interrupted`, optionally fenced to a
/// specific `expected_attempt` so a stale attempt cannot clobber a newly resumed attempt.
pub async fn mark_run_interrupted_for_attempt(
    pool: &SqlitePool,
    run_id: &str,
    expected_attempt: Option<i64>,
    reason: &str,
) -> Result<Option<AgentRunRecord>> {
    let clean_id = validate_run_id(run_id)?;
    let now = now_epoch_millis();
    let clean_reason = sanitize_run_summary(reason, MAX_INTERRUPT_REASON_BYTES);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = if let Some(attempt) = expected_attempt {
        let sql = format!(
            "SELECT {SELECT_RUN_COLS} FROM agent_runs
             WHERE run_id = ? AND status = 'running' AND attempt_count = ?"
        );
        sqlx::query(&sql)
            .bind(&clean_id)
            .bind(attempt)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        let sql = format!(
            "SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ? AND status = 'running'"
        );
        sqlx::query(&sql)
            .bind(&clean_id)
            .fetch_optional(&mut *tx)
            .await?
    };
    let Some(row) = row else {
        return Ok(None);
    };
    let mut rec = row_to_run(&row)?;
    let res = sqlx::query(
        "UPDATE agent_runs
         SET status = 'interrupted', interrupt_reason = ?, updated_at = ?
         WHERE run_id = ? AND status = 'running' AND attempt_count = ?",
    )
    .bind(&clean_reason)
    .bind(now)
    .bind(&rec.run_id)
    .bind(rec.attempt_count)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    let step_idx = rec.current_step + 1;
    sqlx::query(
        "INSERT INTO run_steps (run_id, step_index, kind, summary, created_at)
         VALUES (?, ?, 'interrupted', ?, ?)",
    )
    .bind(&rec.run_id)
    .bind(step_idx)
    .bind(&clean_reason)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    rec.status = RunStatus::Interrupted;
    rec.interrupt_reason = Some(clean_reason);
    rec.updated_at = now;
    rec.current_step = step_idx;
    Ok(Some(rec))
}

/// Marks all `running` runs (globally on server boot, or filtered by `agent_id`) as `interrupted`.
pub async fn mark_running_runs_interrupted(
    pool: &SqlitePool,
    agent_id_filter: Option<&str>,
    reason: &str,
) -> Result<Vec<AgentRunRecord>> {
    mark_runs_interrupted_filtered(pool, agent_id_filter, None, None, reason).await
}

/// Marks `running` runs created at or before `created_at_max_ms` as `interrupted` (used by boot
/// reconciliation so post-startup runs cannot race with boot sweep).
pub async fn mark_running_runs_interrupted_before(
    pool: &SqlitePool,
    agent_id_filter: Option<&str>,
    created_at_max_ms: Option<i64>,
    reason: &str,
) -> Result<Vec<AgentRunRecord>> {
    mark_runs_interrupted_filtered(pool, agent_id_filter, None, created_at_max_ms, reason).await
}

/// Marks any `running` interactive attempt-1 run for a specific `session_id` as `interrupted`.
///
/// Background runs (`source = 'background'`) and resumed/rewound attempts (`attempt_count > 1`)
/// are supervised directly by `run_exec` with explicit `attempt_count` fencing; excluding them
/// prevents queued `IndexEvent::ChildExited` frames from clobbering a newly resumed attempt.
pub async fn mark_session_runs_interrupted(
    pool: &SqlitePool,
    session_id: &str,
    reason: &str,
) -> Result<Vec<AgentRunRecord>> {
    mark_runs_interrupted_filtered(pool, None, Some(session_id), None, reason).await
}

async fn mark_runs_interrupted_filtered(
    pool: &SqlitePool,
    agent_id_filter: Option<&str>,
    session_id_filter: Option<&str>,
    created_at_max_ms: Option<i64>,
    reason: &str,
) -> Result<Vec<AgentRunRecord>> {
    let now = now_epoch_millis();
    let clean_reason = sanitize_run_summary(reason, MAX_INTERRUPT_REASON_BYTES);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rows = if let Some(sid) = session_id_filter.map(str::trim).filter(|s| !s.is_empty()) {
        let sql = format!(
            "SELECT {SELECT_RUN_COLS} FROM agent_runs
             WHERE status = 'running'
               AND session_id = ?
               AND source = 'interactive'
               AND attempt_count = 1
             ORDER BY updated_at DESC"
        );
        sqlx::query(&sql).bind(sid).fetch_all(&mut *tx).await?
    } else if let Some(aid) = agent_id_filter.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(max_ms) = created_at_max_ms {
            let sql = format!(
                "SELECT {SELECT_RUN_COLS} FROM agent_runs
                 WHERE status = 'running' AND agent_id = ? AND created_at <= ?
                 ORDER BY updated_at DESC"
            );
            sqlx::query(&sql)
                .bind(aid.to_ascii_lowercase())
                .bind(max_ms)
                .fetch_all(&mut *tx)
                .await?
        } else {
            let sql = format!(
                "SELECT {SELECT_RUN_COLS} FROM agent_runs
                 WHERE status = 'running' AND agent_id = ?
                 ORDER BY updated_at DESC"
            );
            sqlx::query(&sql)
                .bind(aid.to_ascii_lowercase())
                .fetch_all(&mut *tx)
                .await?
        }
    } else if let Some(max_ms) = created_at_max_ms {
        let sql = format!(
            "SELECT {SELECT_RUN_COLS} FROM agent_runs
             WHERE status = 'running' AND created_at <= ?
             ORDER BY updated_at DESC"
        );
        sqlx::query(&sql).bind(max_ms).fetch_all(&mut *tx).await?
    } else {
        let sql = format!(
            "SELECT {SELECT_RUN_COLS} FROM agent_runs
             WHERE status = 'running'
             ORDER BY updated_at DESC"
        );
        sqlx::query(&sql).fetch_all(&mut *tx).await?
    };

    let mut interrupted = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut rec = row_to_run(row)?;
        sqlx::query(
            "UPDATE agent_runs
             SET status = 'interrupted', interrupt_reason = ?, updated_at = ?
             WHERE run_id = ? AND status = 'running' AND attempt_count = ?",
        )
        .bind(&clean_reason)
        .bind(now)
        .bind(&rec.run_id)
        .bind(rec.attempt_count)
        .execute(&mut *tx)
        .await?;

        let step_idx = rec.current_step + 1;
        sqlx::query(
            "INSERT INTO run_steps (run_id, step_index, kind, summary, created_at)
             VALUES (?, ?, 'interrupted', ?, ?)",
        )
        .bind(&rec.run_id)
        .bind(step_idx)
        .bind(&clean_reason)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        rec.status = RunStatus::Interrupted;
        rec.interrupt_reason = Some(clean_reason.clone());
        rec.updated_at = now;
        rec.current_step = step_idx;
        interrupted.push(rec);
    }
    tx.commit().await?;
    Ok(interrupted)
}

/// Updates the working-tree diff summary shown on an interrupted run's Inbox card.
pub async fn update_run_diff_summary(
    pool: &SqlitePool,
    run_id: &str,
    diff_summary: Option<&str>,
) -> Result<()> {
    let clean_id = validate_run_id(run_id)?;
    let clean_diff = diff_summary
        .map(|s| sanitize_run_summary(s, MAX_DIFF_SUMMARY_BYTES))
        .filter(|s| !s.is_empty());
    sqlx::query("UPDATE agent_runs SET diff_summary = ?, updated_at = ? WHERE run_id = ?")
        .bind(&clean_diff)
        .bind(now_epoch_millis())
        .bind(&clean_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Atomically claims an `interrupted` run into `running` (incrementing `attempt_count`) or
/// `cancelled`, preventing duplicate concurrent recovery dispatches across devices.
pub async fn transition_interrupted_run(
    pool: &SqlitePool,
    run_id: &str,
    target_status: RunStatus,
    step_kind: &str,
    step_summary: &str,
) -> Result<Option<AgentRunRecord>> {
    let clean_id = validate_run_id(run_id)?;
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let Some(row) = sqlx::query(&sql)
        .bind(&clean_id)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let mut rec = row_to_run(&row)?;
    if rec.status != RunStatus::Interrupted {
        bail!("run `{clean_id}` is already {}", rec.status.as_str());
    }
    let next_attempt = if target_status == RunStatus::Running {
        rec.attempt_count + 1
    } else {
        rec.attempt_count
    };
    let completed_at = (target_status == RunStatus::Cancelled).then_some(now);
    sqlx::query(
        "UPDATE agent_runs
         SET status = ?, attempt_count = ?, interrupt_reason = NULL, updated_at = ?, completed_at = ?
         WHERE run_id = ? AND status = 'interrupted'",
    )
    .bind(target_status.as_str())
    .bind(next_attempt)
    .bind(now)
    .bind(completed_at)
    .bind(&clean_id)
    .execute(&mut *tx)
    .await?;

    let step_idx = rec.current_step + 1;
    sqlx::query(
        "INSERT INTO run_steps (run_id, step_index, kind, summary, created_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&clean_id)
    .bind(step_idx)
    .bind(step_kind)
    .bind(sanitize_run_summary(step_summary, MAX_STEP_SUMMARY_BYTES))
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    rec.status = target_status;
    rec.attempt_count = next_attempt;
    rec.interrupt_reason = None;
    rec.updated_at = now;
    rec.completed_at = completed_at;
    rec.current_step = step_idx;
    Ok(Some(rec))
}
