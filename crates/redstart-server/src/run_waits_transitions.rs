//! Atomic wake, cancel, hibernation, and retention-pruning transactions for `durable_waits`.

use anyhow::{Result, bail};
use sqlx::SqlitePool;

use crate::db::truncate_utf8_bytes;
use crate::db_attention::now_epoch_millis;
use crate::run_store::{SELECT_RUN_COLS, row_to_run};
use crate::run_store_steps::insert_step_tx;
use crate::run_types::{AgentRunRecord, RunStatus, sanitize_run_summary, validate_run_id};
use crate::run_waits_store::{SELECT_WAIT_COLS, row_to_wait};
use crate::run_waits_types::{
    DurableWaitRecord, MAX_WAIT_PAYLOAD_BYTES, WaitStatus, validate_wait_id,
};

/// Marks a pending wait as having had its idle ACP session evicted from RAM.
pub async fn mark_wait_hibernated(pool: &SqlitePool, wait_id: &str, run_id: &str) -> Result<bool> {
    let clean_wait = validate_wait_id(wait_id)?;
    let clean_run = validate_run_id(run_id)?;
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let res = sqlx::query(
        "UPDATE durable_waits SET hibernated = 1, updated_at = ?
         WHERE wait_id = ? AND status = 'pending' AND hibernated = 0",
    )
    .bind(now)
    .bind(&clean_wait)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(false);
    }
    insert_step_tx(
        &mut tx,
        &clean_run,
        "session_hibernated",
        "Evicted idle ACP session from RAM while parked",
        None,
        None,
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Atomically claims a `pending` wait (into `Resolved` or `Expired`) and transitions its `parked`
/// run back to `running` with an incremented `attempt_count`, preventing double-wake races.
pub async fn claim_wait_for_wake(
    pool: &SqlitePool,
    wait_id: &str,
    target_wait_status: WaitStatus,
    payload_json: Option<&str>,
    step_summary: &str,
) -> Result<Option<(DurableWaitRecord, AgentRunRecord)>> {
    let clean_wait = validate_wait_id(wait_id)?;
    if !matches!(
        target_wait_status,
        WaitStatus::Resolved | WaitStatus::Expired
    ) {
        bail!("invalid wake target wait status");
    }
    let bounded_payload =
        payload_json.map(|s| truncate_utf8_bytes(s, MAX_WAIT_PAYLOAD_BYTES).to_owned());
    let now = now_epoch_millis();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let wait_sql = format!("SELECT {SELECT_WAIT_COLS} FROM durable_waits WHERE wait_id = ?");
    let Some(wait_row) = sqlx::query(sqlx::AssertSqlSafe(wait_sql))
        .bind(&clean_wait)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let mut wait = row_to_wait(&wait_row)?;
    if wait.status != WaitStatus::Pending {
        bail!("wait `{clean_wait}` is already {}", wait.status.as_str());
    }

    let run_sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let Some(run_row) = sqlx::query(sqlx::AssertSqlSafe(run_sql))
        .bind(&wait.run_id)
        .fetch_optional(&mut *tx)
        .await?
    else {
        bail!("parent run `{}` not found", wait.run_id);
    };
    let mut run = row_to_run(&run_row)?;
    if run.status != RunStatus::Parked {
        bail!(
            "parent run `{}` is `{}` (not parked)",
            run.run_id,
            run.status.as_str()
        );
    }

    sqlx::query(
        "UPDATE durable_waits
         SET status = ?, resolved_payload_json = ?, updated_at = ?, resolved_at = ?
         WHERE wait_id = ? AND status = 'pending'",
    )
    .bind(target_wait_status.as_str())
    .bind(&bounded_payload)
    .bind(now)
    .bind(now)
    .bind(&clean_wait)
    .execute(&mut *tx)
    .await?;

    let next_attempt = run.attempt_count + 1;
    sqlx::query(
        "UPDATE agent_runs
         SET status = 'running', attempt_count = ?, interrupt_reason = NULL, updated_at = ?
         WHERE run_id = ? AND status = 'parked'",
    )
    .bind(next_attempt)
    .bind(now)
    .bind(&run.run_id)
    .execute(&mut *tx)
    .await?;

    let step_kind = if target_wait_status == WaitStatus::Expired {
        "wait_expired"
    } else {
        "wait_resolved"
    };
    insert_step_tx(
        &mut tx,
        &run.run_id,
        step_kind,
        &sanitize_run_summary(step_summary, 256),
        bounded_payload.as_deref(),
        None,
        now,
    )
    .await?;

    tx.commit().await?;

    wait.status = target_wait_status;
    wait.resolved_payload_json = bounded_payload;
    wait.updated_at = now;
    wait.resolved_at = Some(now);
    run.status = RunStatus::Running;
    run.attempt_count = next_attempt;
    run.updated_at = now;
    Ok(Some((wait, run)))
}

/// Atomically cancels a `pending` wait and its parent `parked` run.
pub async fn cancel_wait_and_run(
    pool: &SqlitePool,
    wait_id: &str,
    reason: &str,
) -> Result<Option<(DurableWaitRecord, AgentRunRecord)>> {
    let clean_wait = validate_wait_id(wait_id)?;
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let wait_sql = format!("SELECT {SELECT_WAIT_COLS} FROM durable_waits WHERE wait_id = ?");
    let Some(wait_row) = sqlx::query(sqlx::AssertSqlSafe(wait_sql))
        .bind(&clean_wait)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let mut wait = row_to_wait(&wait_row)?;
    if wait.status != WaitStatus::Pending {
        bail!("wait `{clean_wait}` is already {}", wait.status.as_str());
    }

    sqlx::query(
        "UPDATE durable_waits SET status = 'cancelled', updated_at = ?, resolved_at = ?
         WHERE run_id = ? AND status = 'pending'",
    )
    .bind(now)
    .bind(now)
    .bind(&wait.run_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE agent_runs SET status = 'cancelled', completed_at = ?, updated_at = ?
         WHERE run_id = ? AND status IN ('parked', 'interrupted')",
    )
    .bind(now)
    .bind(now)
    .bind(&wait.run_id)
    .execute(&mut *tx)
    .await?;

    insert_step_tx(
        &mut tx,
        &wait.run_id,
        "wait_cancelled",
        &sanitize_run_summary(reason, 256),
        None,
        None,
        now,
    )
    .await?;

    let run_sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let Some(run_row) = sqlx::query(sqlx::AssertSqlSafe(run_sql))
        .bind(&wait.run_id)
        .fetch_optional(&mut *tx)
        .await?
    else {
        bail!("parent run `{}` not found", wait.run_id);
    };
    let run = row_to_run(&run_row)?;
    tx.commit().await?;

    wait.status = WaitStatus::Cancelled;
    wait.updated_at = now;
    wait.resolved_at = Some(now);
    Ok(Some((wait, run)))
}

/// Prunes terminal `durable_waits` rows older than `cutoff_ms` (bounded by `max_rows`).
pub async fn prune_terminal_waits(pool: &SqlitePool, cutoff_ms: i64, max_rows: i64) -> Result<u64> {
    let lim = max_rows.clamp(1, 500);
    let res = sqlx::query(
        "DELETE FROM durable_waits
         WHERE wait_id IN (
             SELECT wait_id FROM durable_waits
             WHERE status IN ('resolved', 'expired', 'cancelled') AND updated_at < ?
             ORDER BY updated_at ASC
             LIMIT ?
         )",
    )
    .bind(cutoff_ms)
    .bind(lim)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}
