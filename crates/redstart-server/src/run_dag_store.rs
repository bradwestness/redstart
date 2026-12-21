//! SQLite WAL persistence for Durable Multi-Agent Run DAGs (`parent_run_id`, `waiting_children`,
//! `run_dag_children`) and atomic all/quorum join transitions.

use anyhow::{Result, bail};
use sqlx::{Row, SqlitePool};

use crate::db::truncate_utf8_bytes;
use crate::db_attention::now_epoch_millis;
use crate::run_store::{SELECT_RUN_COLS, row_to_run};
use crate::run_store_steps::insert_step_tx;
use crate::run_types::{
    AgentRunRecord, DagJoinPolicy, MAX_DAG_AGENT_ID_BYTES, MAX_DAG_BLACKBOARD_KEY_BYTES,
    MAX_DAG_ROLE_BYTES, RunStatus, sanitize_dag_label, sanitize_run_summary, validate_run_id,
};
pub use crate::run_types::{
    CancelledDagChild, DagChildRecord, DagJoinResult, NewDagChild, WaitingDagParentSummary,
};

#[path = "run_dag_store_ops.rs"]
mod ops;

pub use ops::{
    cancel_waiting_dag_parent, claim_waiting_dag_parent_early, list_dag_children,
    list_dag_children_for_wave, list_stranded_remote_dag_children_before,
};
pub(crate) use ops::{
    cancel_waiting_dag_parent_tx, delete_dag_children_for_parent_tx,
    delete_terminal_dag_children_for_session_tx, prune_orphan_dag_children,
};

pub const MAX_DAG_CHILDREN_PER_PARENT: usize = 12;
pub const MAX_TOTAL_DAG_CHILDREN_PER_PARENT: i64 = 96;
pub const MAX_DAG_DEPTH: usize = 4;
const MAX_CHILD_EXCERPT_BYTES: usize = 4096;
const MAX_BLACKBOARD_PREFIX_BYTES: usize = 96;
const MAX_DAG_HOST_ID_BYTES: usize = 64;

pub(super) const SELECT_CHILD_COLS: &str = "child_id, parent_run_id, parent_attempt, host_id,
    agent_id, role, worktree_path, status, summary, reply_excerpt, blackboard_key, created_at,
    updated_at, settled_at";

/// Applies idempotent DAG schema migrations (`agent_runs` columns + `run_dag_children` table).
pub async fn migrate_dag_tables(pool: &SqlitePool) -> Result<()> {
    for stmt in [
        "ALTER TABLE agent_runs ADD COLUMN parent_run_id TEXT",
        "ALTER TABLE agent_runs ADD COLUMN dag_join_policy TEXT",
        "ALTER TABLE agent_runs ADD COLUMN dag_quorum_count INTEGER",
        "ALTER TABLE agent_runs ADD COLUMN dag_blackboard_prefix TEXT",
        "ALTER TABLE agent_runs ADD COLUMN dag_wave_attempt INTEGER",
    ] {
        let _ = sqlx::query(stmt).execute(pool).await;
    }
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_agent_runs_parent ON agent_runs(parent_run_id)")
        .execute(pool)
        .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS run_dag_children (
            child_id TEXT PRIMARY KEY,
            parent_run_id TEXT NOT NULL,
            parent_attempt INTEGER NOT NULL DEFAULT 1,
            host_id TEXT,
            agent_id TEXT NOT NULL,
            role TEXT,
            worktree_path TEXT,
            status TEXT NOT NULL,
            summary TEXT,
            reply_excerpt TEXT,
            blackboard_key TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            settled_at INTEGER
        )",
    )
    .execute(pool)
    .await?;
    let _ = sqlx::query(
        "ALTER TABLE run_dag_children ADD COLUMN parent_attempt INTEGER NOT NULL DEFAULT 1",
    )
    .execute(pool)
    .await;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_run_dag_children_parent_status
         ON run_dag_children(parent_run_id, status)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_run_dag_children_parent_attempt
         ON run_dag_children(parent_run_id, parent_attempt, status)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) fn row_to_child(row: &sqlx::sqlite::SqliteRow) -> Result<DagChildRecord> {
    Ok(DagChildRecord {
        child_id: row.try_get("child_id")?,
        parent_run_id: row.try_get("parent_run_id")?,
        parent_attempt: row.try_get("parent_attempt")?,
        host_id: row.try_get("host_id")?,
        agent_id: row.try_get("agent_id")?,
        role: row.try_get("role")?,
        worktree_path: row.try_get("worktree_path")?,
        status: row.try_get("status")?,
        summary: row.try_get("summary")?,
        reply_excerpt: row.try_get("reply_excerpt")?,
        blackboard_key: row.try_get("blackboard_key")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        settled_at: row.try_get("settled_at")?,
    })
}

pub(super) async fn list_dag_children_for_wave_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    parent_run_id: &str,
    parent_attempt: i64,
) -> Result<Vec<DagChildRecord>> {
    let sql = format!(
        "SELECT {SELECT_CHILD_COLS} FROM run_dag_children
         WHERE parent_run_id = ? AND parent_attempt = ? ORDER BY created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(parent_run_id)
        .bind(parent_attempt)
        .fetch_all(&mut **tx)
        .await?;
    rows.iter().map(row_to_child).collect()
}

pub(crate) fn parse_dag_meta(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<(DagJoinPolicy, usize, Option<String>)> {
    let policy = row
        .try_get::<Option<String>, _>("dag_join_policy")?
        .as_deref()
        .and_then(|s| DagJoinPolicy::parse(s).ok())
        .unwrap_or(DagJoinPolicy::All);
    let quorum = usize::try_from(
        row.try_get::<Option<i64>, _>("dag_quorum_count")?
            .unwrap_or(1)
            .max(1),
    )
    .unwrap_or(1);
    let prefix: Option<String> = row.try_get("dag_blackboard_prefix")?;
    Ok((policy, quorum, prefix))
}

/// Checks ancestry depth of `parent_run_id` so recursive DAG fan-out stays strictly <= `MAX_DAG_DEPTH`.
pub async fn check_dag_depth(pool: &SqlitePool, parent_run_id: &str) -> Result<usize> {
    let mut depth = 0usize;
    let mut current = Some(validate_run_id(parent_run_id)?);
    while let Some(rid) = current {
        if depth >= MAX_DAG_DEPTH {
            bail!("durable DAG nesting exceeds maximum depth ({MAX_DAG_DEPTH})");
        }
        let next: Option<Option<String>> =
            sqlx::query_scalar("SELECT parent_run_id FROM agent_runs WHERE run_id = ?")
                .bind(&rid)
                .fetch_optional(pool)
                .await?;
        match next.flatten() {
            Some(p) if !p.trim().is_empty() => {
                depth += 1;
                current = Some(p);
            }
            _ => break,
        }
    }
    Ok(depth)
}

/// Attaches `parent_run_id` onto a freshly created local child `agent_runs` row.
pub async fn set_run_parent(
    pool: &SqlitePool,
    child_run_id: &str,
    parent_run_id: &str,
) -> Result<()> {
    let clean_child = validate_run_id(child_run_id)?;
    let clean_parent = validate_run_id(parent_run_id)?;
    if clean_child == clean_parent {
        bail!("run cannot be its own parent");
    }
    sqlx::query("UPDATE agent_runs SET parent_run_id = ? WHERE run_id = ?")
        .bind(&clean_parent)
        .bind(&clean_child)
        .execute(pool)
        .await?;
    Ok(())
}

/// Atomically transitions a `running` parent run into `waiting_children` and registers its
/// fanned-out child edges in `run_dag_children`.
pub async fn park_parent_for_children(
    pool: &SqlitePool,
    parent_run_id: &str,
    expected_attempt: Option<i64>,
    join_policy: DagJoinPolicy,
    quorum_count: Option<usize>,
    blackboard_prefix: Option<&str>,
    children: &[NewDagChild],
) -> Result<AgentRunRecord> {
    let clean_parent = validate_run_id(parent_run_id)?;
    if children.is_empty() || children.len() > MAX_DAG_CHILDREN_PER_PARENT {
        bail!("DAG fan-out requires 1..={MAX_DAG_CHILDREN_PER_PARENT} children");
    }
    let effective_quorum = match join_policy {
        DagJoinPolicy::All => children.len(),
        DagJoinPolicy::Quorum => quorum_count.unwrap_or(1).clamp(1, children.len()),
    };
    let clean_prefix = blackboard_prefix
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| sanitize_run_summary(s, MAX_BLACKBOARD_PREFIX_BYTES));

    check_dag_depth(pool, &clean_parent).await?;
    let now = now_epoch_millis();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let run_sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let Some(row) = sqlx::query(sqlx::AssertSqlSafe(run_sql))
        .bind(&clean_parent)
        .fetch_optional(&mut *tx)
        .await?
    else {
        bail!("parent run `{clean_parent}` not found");
    };
    let mut parent = row_to_run(&row)?;
    if parent.status != RunStatus::Running {
        bail!(
            "cannot park parent run `{clean_parent}` for children because status is `{}`",
            parent.status.as_str()
        );
    }
    if let Some(exp) = expected_attempt
        && parent.attempt_count != exp
    {
        bail!("parent run `{clean_parent}` attempt mismatch");
    }
    let existing_total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM run_dag_children WHERE parent_run_id = ?")
            .bind(&clean_parent)
            .fetch_one(&mut *tx)
            .await?;
    let new_count = i64::try_from(children.len()).unwrap_or(i64::MAX);
    if existing_total.saturating_add(new_count) > MAX_TOTAL_DAG_CHILDREN_PER_PARENT {
        bail!(
            "parent run `{clean_parent}` exceeded total DAG child limit ({MAX_TOTAL_DAG_CHILDREN_PER_PARENT})"
        );
    }

    let wave_attempt = parent.attempt_count;
    // Retire any straggler running edges from earlier waves so they cannot pollute this wave.
    sqlx::query(
        "UPDATE run_dag_children
         SET status = 'cancelled',
             summary = COALESCE(summary, 'Superseded by newer DAG fan-out wave'),
             updated_at = ?, settled_at = COALESCE(settled_at, ?)
         WHERE parent_run_id = ? AND parent_attempt < ? AND status = 'running'",
    )
    .bind(now)
    .bind(now)
    .bind(&clean_parent)
    .bind(wave_attempt)
    .execute(&mut *tx)
    .await?;

    for child in children {
        insert_dag_child_tx(&mut tx, &clean_parent, wave_attempt, child, now).await?;
    }

    let q_i64 = i64::try_from(effective_quorum).unwrap_or(1);
    sqlx::query(
        "UPDATE agent_runs
         SET status = 'waiting_children', dag_join_policy = ?, dag_quorum_count = ?,
             dag_blackboard_prefix = ?, dag_wave_attempt = ?, interrupt_reason = NULL, updated_at = ?
         WHERE run_id = ? AND status = 'running'",
    )
    .bind(join_policy.as_str())
    .bind(q_i64)
    .bind(&clean_prefix)
    .bind(wave_attempt)
    .bind(now)
    .bind(&clean_parent)
    .execute(&mut *tx)
    .await?;

    let summary = format!(
        "Fanned out {} durable child run(s) (policy={}, quorum={effective_quorum})",
        children.len(),
        join_policy.as_str()
    );
    insert_step_tx(
        &mut tx,
        &clean_parent,
        "dag_fanout",
        &summary,
        None,
        None,
        now,
    )
    .await?;
    tx.commit().await?;
    parent.status = RunStatus::WaitingChildren;
    parent.updated_at = now;
    Ok(parent)
}

async fn insert_dag_child_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    parent_run_id: &str,
    wave_attempt: i64,
    child: &NewDagChild,
    now: i64,
) -> Result<()> {
    let clean_child = validate_run_id(&child.child_id)?;
    if clean_child == parent_run_id {
        bail!("child_id cannot equal parent_run_id");
    }
    let clean_agent = sanitize_dag_label(&child.agent_id, MAX_DAG_AGENT_ID_BYTES);
    if clean_agent.is_empty() {
        bail!("child agent_id cannot be empty");
    }
    let clean_host = child
        .host_id
        .as_deref()
        .map(|h| sanitize_dag_label(h, MAX_DAG_HOST_ID_BYTES))
        .filter(|s| !s.is_empty());
    let clean_role = child
        .role
        .as_deref()
        .map(|r| sanitize_dag_label(r, MAX_DAG_ROLE_BYTES))
        .filter(|s| !s.is_empty());
    let clean_bb_key = child
        .blackboard_key
        .as_deref()
        .map(|k| sanitize_dag_label(k, MAX_DAG_BLACKBOARD_KEY_BYTES))
        .filter(|s| !s.is_empty());

    sqlx::query(
        "INSERT INTO run_dag_children (
            child_id, parent_run_id, parent_attempt, host_id, agent_id, role, worktree_path,
            status, summary, reply_excerpt, blackboard_key, created_at, updated_at, settled_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, 'running', NULL, NULL, ?, ?, ?, NULL)",
    )
    .bind(&clean_child)
    .bind(parent_run_id)
    .bind(wave_attempt)
    .bind(&clean_host)
    .bind(&clean_agent)
    .bind(&clean_role)
    .bind(&child.worktree_path)
    .bind(&clean_bb_key)
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Records settlement of a child run and, if the parent's `all`/`quorum` join predicate is now met,
/// atomically transitions the parent from `waiting_children` -> `running` (incrementing `attempt_count`).
pub async fn record_child_settlement_and_check_join(
    pool: &SqlitePool,
    child_id: &str,
    child_status: RunStatus,
    summary: Option<&str>,
    reply_excerpt: Option<&str>,
    blackboard_key: Option<&str>,
) -> Result<Option<DagJoinResult>> {
    let clean_child = validate_run_id(child_id)?;
    let terminal_str = match child_status {
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
        _ => bail!("child settlement requires terminal status (completed, failed, or cancelled)"),
    };
    let clean_summary = summary.map(|s| sanitize_run_summary(s, 256));
    let clean_excerpt =
        reply_excerpt.map(|s| truncate_utf8_bytes(s.trim(), MAX_CHILD_EXCERPT_BYTES).to_owned());
    let clean_bb_key = blackboard_key
        .map(|k| sanitize_dag_label(k, MAX_DAG_BLACKBOARD_KEY_BYTES))
        .filter(|s| !s.is_empty());
    let now = now_epoch_millis();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some((parent_run_id, child_wave)): Option<(String, i64)> = sqlx::query_as(
        "SELECT parent_run_id, parent_attempt
         FROM run_dag_children
         WHERE child_id = ? AND status = 'running'",
    )
    .bind(&clean_child)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };

    sqlx::query(
        "UPDATE run_dag_children
         SET status = ?, summary = ?, reply_excerpt = ?, blackboard_key = COALESCE(?, blackboard_key),
             updated_at = ?, settled_at = ?
         WHERE child_id = ? AND status = 'running'",
    )
    .bind(terminal_str)
    .bind(&clean_summary)
    .bind(&clean_excerpt)
    .bind(&clean_bb_key)
    .bind(now)
    .bind(now)
    .bind(&clean_child)
    .execute(&mut *tx)
    .await?;

    let joined = try_join_parent_tx(&mut tx, &parent_run_id, child_wave, now).await?;
    tx.commit().await?;
    Ok(joined)
}

pub(super) async fn transition_waiting_parent_to_running_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    parent: &mut AgentRunRecord,
    step_kind: &str,
    step_summary: &str,
    now: i64,
) -> Result<()> {
    let next_attempt = parent.attempt_count + 1;
    sqlx::query(
        "UPDATE agent_runs SET status = 'running', attempt_count = ?, updated_at = ?
         WHERE run_id = ? AND status = 'waiting_children'",
    )
    .bind(next_attempt)
    .bind(now)
    .bind(&parent.run_id)
    .execute(&mut **tx)
    .await?;
    insert_step_tx(tx, &parent.run_id, step_kind, step_summary, None, None, now).await?;
    parent.status = RunStatus::Running;
    parent.attempt_count = next_attempt;
    parent.updated_at = now;
    Ok(())
}

async fn try_join_parent_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    parent_run_id: &str,
    child_wave: i64,
    now: i64,
) -> Result<Option<DagJoinResult>> {
    let sql = format!(
        "SELECT {SELECT_RUN_COLS}, dag_join_policy, dag_quorum_count, dag_blackboard_prefix, dag_wave_attempt
         FROM agent_runs WHERE run_id = ?"
    );
    let Some(row) = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(parent_run_id)
        .fetch_optional(&mut **tx)
        .await?
    else {
        return Ok(None);
    };
    let mut parent = row_to_run(&row)?;
    if parent.status != RunStatus::WaitingChildren {
        return Ok(None);
    }
    let active_wave = row
        .try_get::<Option<i64>, _>("dag_wave_attempt")?
        .unwrap_or(parent.attempt_count);
    if child_wave != active_wave {
        return Ok(None);
    }
    let (policy, quorum, blackboard_prefix) = parse_dag_meta(&row)?;
    let children = list_dag_children_for_wave_tx(tx, parent_run_id, active_wave).await?;
    if children.is_empty() {
        return Ok(None);
    }
    let still_running = children.iter().filter(|c| c.status == "running").count();
    let completed = children.iter().filter(|c| c.status == "completed").count();
    let join_ready = match policy {
        DagJoinPolicy::All => still_running == 0,
        DagJoinPolicy::Quorum => completed >= quorum || (completed + still_running) < quorum,
    };
    if !join_ready {
        return Ok(None);
    }
    let settled = children.len().saturating_sub(still_running);
    let step = format!(
        "DAG joined ({settled}/{} children settled, {completed} succeeded)",
        children.len()
    );
    transition_waiting_parent_to_running_tx(tx, &mut parent, "dag_joined", &step, now).await?;
    Ok(Some((parent, children, blackboard_prefix)))
}
