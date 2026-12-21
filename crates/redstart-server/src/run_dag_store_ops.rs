//! Cancellation, wave-scoped queries, boot reconciliation lookups, and retention pruning
//! for `run_dag_children`.

use anyhow::{Result, bail};
use sqlx::{Row, SqlitePool};

use crate::db_attention::now_epoch_millis;
use crate::run_store::{SELECT_RUN_COLS, row_to_run};
use crate::run_store_steps::insert_step_tx;
use crate::run_types::{
    AgentRunRecord, CancelledDagChild, DagChildRecord, DagJoinResult, RunStatus, validate_run_id,
};

use super::{
    MAX_DAG_DEPTH, SELECT_CHILD_COLS, list_dag_children_for_wave_tx, row_to_child,
    transition_waiting_parent_to_running_tx,
};

/// Manually claims a `waiting_children` parent run early (proceeding with partial child results).
pub async fn claim_waiting_dag_parent_early(
    pool: &SqlitePool,
    parent_run_id: &str,
) -> Result<Option<DagJoinResult>> {
    let clean_parent = validate_run_id(parent_run_id)?;
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let sql = format!(
        "SELECT {SELECT_RUN_COLS}, dag_blackboard_prefix, dag_wave_attempt
         FROM agent_runs WHERE run_id = ?"
    );
    let Some(row) = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&clean_parent)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let mut parent = row_to_run(&row)?;
    if parent.status != RunStatus::WaitingChildren {
        bail!(
            "run `{clean_parent}` is `{}` (not waiting_children)",
            parent.status.as_str()
        );
    }
    let blackboard_prefix: Option<String> = row.try_get("dag_blackboard_prefix")?;
    let active_wave = row
        .try_get::<Option<i64>, _>("dag_wave_attempt")?
        .unwrap_or(parent.attempt_count);
    let children = list_dag_children_for_wave_tx(&mut tx, &clean_parent, active_wave).await?;
    transition_waiting_parent_to_running_tx(
        &mut tx,
        &mut parent,
        "dag_woken_early",
        "Parent DAG woken manually before all children settled",
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(Some((parent, children, blackboard_prefix)))
}

/// Atomically cancels a `waiting_children` parent run, its still-running DAG edges, and any
/// active local descendant `agent_runs` (plus their pending `durable_waits`), returning the
/// cancelled parent and local descendants so the coordinator can release tokens and preempt turns.
pub async fn cancel_waiting_dag_parent(
    pool: &SqlitePool,
    parent_run_id: &str,
) -> Result<Option<(AgentRunRecord, Vec<CancelledDagChild>)>> {
    let clean_parent = validate_run_id(parent_run_id)?;
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let run_sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let Some(row) = sqlx::query(sqlx::AssertSqlSafe(run_sql))
        .bind(&clean_parent)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let mut parent = row_to_run(&row)?;
    if parent.status != RunStatus::WaitingChildren {
        bail!(
            "run `{clean_parent}` is `{}` (not waiting_children)",
            parent.status.as_str()
        );
    }
    let cancelled_children = cancel_waiting_dag_parent_tx(&mut tx, &mut parent, now).await?;
    tx.commit().await?;
    Ok(Some((parent, cancelled_children)))
}

/// Cancels a `waiting_children` parent run, its still-running DAG edges, and active local
/// descendants inside an already-open `BEGIN IMMEDIATE` transaction.
pub(crate) async fn cancel_waiting_dag_parent_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    parent: &mut AgentRunRecord,
    now: i64,
) -> Result<Vec<CancelledDagChild>> {
    sqlx::query(
        "UPDATE agent_runs SET status = 'cancelled', completed_at = ?, updated_at = ?
         WHERE run_id = ? AND status = 'waiting_children'",
    )
    .bind(now)
    .bind(now)
    .bind(&parent.run_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE run_dag_children SET status = 'cancelled', updated_at = ?, settled_at = ?
         WHERE parent_run_id = ? AND status = 'running'",
    )
    .bind(now)
    .bind(now)
    .bind(&parent.run_id)
    .execute(&mut **tx)
    .await?;
    insert_step_tx(
        tx,
        &parent.run_id,
        "cancelled",
        "Cancelled waiting_children parent DAG run by user",
        None,
        None,
        now,
    )
    .await?;

    let cancelled_children = cancel_local_descendants_tx(tx, &parent.run_id, now).await?;
    parent.status = RunStatus::Cancelled;
    parent.completed_at = Some(now);
    parent.updated_at = now;
    Ok(cancelled_children)
}

async fn cancel_local_descendants_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    root_parent_id: &str,
    now: i64,
) -> Result<Vec<CancelledDagChild>> {
    let mut cancelled = Vec::new();
    let mut frontier = vec![root_parent_id.to_owned()];
    for _ in 0..=MAX_DAG_DEPTH {
        if frontier.is_empty() {
            break;
        }
        let mut next_frontier = Vec::new();
        for pid in frontier {
            let rows = sqlx::query(
                "SELECT run_id, agent_id, session_id
                 FROM agent_runs
                 WHERE parent_run_id = ?
                   AND status IN ('running', 'parked', 'interrupted', 'waiting_children')",
            )
            .bind(&pid)
            .fetch_all(&mut **tx)
            .await?;
            for row in rows {
                let child = CancelledDagChild {
                    run_id: row.try_get("run_id")?,
                    agent_id: row.try_get("agent_id")?,
                    session_id: row.try_get("session_id")?,
                };
                sqlx::query(
                    "UPDATE agent_runs SET status = 'cancelled', completed_at = ?, updated_at = ?
                     WHERE run_id = ?
                       AND status IN ('running', 'parked', 'interrupted', 'waiting_children')",
                )
                .bind(now)
                .bind(now)
                .bind(&child.run_id)
                .execute(&mut **tx)
                .await?;
                sqlx::query(
                    "UPDATE durable_waits SET status = 'cancelled', resolved_at = ?, updated_at = ?
                     WHERE run_id = ? AND status = 'pending'",
                )
                .bind(now)
                .bind(now)
                .bind(&child.run_id)
                .execute(&mut **tx)
                .await?;
                sqlx::query(
                    "UPDATE run_dag_children SET status = 'cancelled', updated_at = ?, settled_at = ?
                     WHERE parent_run_id = ? AND status = 'running'",
                )
                .bind(now)
                .bind(now)
                .bind(&child.run_id)
                .execute(&mut **tx)
                .await?;
                insert_step_tx(
                    tx,
                    &child.run_id,
                    "cancelled",
                    "Cancelled because parent DAG run was cancelled",
                    None,
                    None,
                    now,
                )
                .await?;
                next_frontier.push(child.run_id.clone());
                cancelled.push(child);
            }
        }
        frontier = next_frontier;
    }
    Ok(cancelled)
}

/// Lists all registered DAG children across all waves for `parent_run_id`.
pub async fn list_dag_children(
    pool: &SqlitePool,
    parent_run_id: &str,
) -> Result<Vec<DagChildRecord>> {
    let clean_parent = validate_run_id(parent_run_id)?;
    let sql = format!(
        "SELECT {SELECT_CHILD_COLS} FROM run_dag_children
         WHERE parent_run_id = ? ORDER BY parent_attempt ASC, created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&clean_parent)
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_child).collect()
}

/// Lists DAG children registered for a specific fan-out wave (`parent_attempt`).
pub async fn list_dag_children_for_wave(
    pool: &SqlitePool,
    parent_run_id: &str,
    parent_attempt: i64,
) -> Result<Vec<DagChildRecord>> {
    let clean_parent = validate_run_id(parent_run_id)?;
    let sql = format!(
        "SELECT {SELECT_CHILD_COLS} FROM run_dag_children
         WHERE parent_run_id = ? AND parent_attempt = ? ORDER BY created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&clean_parent)
        .bind(parent_attempt)
        .fetch_all(pool)
        .await?;
    rows.iter().map(row_to_child).collect()
}

/// Lists `run_dag_children` rows still marked `running` created at or before `before_ms` that have
/// no corresponding local `agent_runs` row (stranded in-memory remote fleet HTTP children).
pub async fn list_stranded_remote_dag_children_before(
    pool: &SqlitePool,
    before_ms: i64,
) -> Result<Vec<String>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT c.child_id
         FROM run_dag_children c
         WHERE c.status = 'running'
           AND c.created_at <= ?
           AND NOT EXISTS (SELECT 1 FROM agent_runs a WHERE a.run_id = c.child_id)
         ORDER BY c.created_at ASC",
    )
    .bind(before_ms)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

/// Deletes `run_dag_children` rows owned by `parent_run_id` inside an active write transaction.
pub(crate) async fn delete_dag_children_for_parent_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    parent_run_id: &str,
) -> Result<()> {
    sqlx::query("DELETE FROM run_dag_children WHERE parent_run_id = ?")
        .bind(parent_run_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Deletes `run_dag_children` rows belonging to terminal `agent_runs` of `session_id` inside `tx`.
pub(crate) async fn delete_terminal_dag_children_for_session_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
) -> Result<()> {
    sqlx::query(
        "DELETE FROM run_dag_children
         WHERE parent_run_id IN (
             SELECT run_id FROM agent_runs
             WHERE session_id = ? AND status IN ('completed', 'failed', 'cancelled')
         )",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Bounded cleanup of orphaned `run_dag_children` rows whose parent run no longer exists.
pub(crate) async fn prune_orphan_dag_children(pool: &SqlitePool, cap: i64) {
    let _ = sqlx::query(
        "DELETE FROM run_dag_children
         WHERE child_id IN (
             SELECT c.child_id FROM run_dag_children c
             WHERE NOT EXISTS (SELECT 1 FROM agent_runs a WHERE a.run_id = c.parent_run_id)
             LIMIT ?
         )",
    )
    .bind(cap)
    .execute(pool)
    .await;
}
