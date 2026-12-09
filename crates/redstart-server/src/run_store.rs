use std::collections::HashSet;

use anyhow::Result;
use sqlx::{Row, SqlitePool};

use crate::db::truncate_utf8_bytes;
use crate::db_attention::now_epoch_millis;
use crate::host_identity::generate_host_id;
pub use crate::run_store_steps::{
    append_run_step, list_run_steps, mark_run_interrupted, mark_run_interrupted_for_attempt,
    mark_running_runs_interrupted, mark_running_runs_interrupted_before,
    mark_session_runs_interrupted, record_run_checkpoint, transition_interrupted_run,
    update_run_diff_summary,
};
pub use crate::run_types::{
    AgentRunRecord, MAX_AUTO_RECOVERY_ATTEMPTS, MAX_LIST_RUNS, MAX_RUN_PROMPT_BYTES,
    MAX_STEP_DETAIL_BYTES, MAX_STEP_SUMMARY_BYTES, MAX_STEPS_PER_RUN, NewAgentRun, RecoveryPolicy,
    RunIsolationMode, RunStatus, RunStepRecord, sanitize_run_summary, validate_run_id,
};

const MAX_TITLE_BYTES: usize = 256;
const MAX_CWD_BYTES: usize = 4096;

pub(crate) const SELECT_RUN_COLS: &str = "run_id, session_id, agent_id, cwd, worktree_path, title,
    prompt_text, status, recovery_policy, isolation_mode, source, current_step, last_tool_title,
    last_plan_step, pre_turn_checkpoint_ref, pre_turn_commit_sha, post_turn_checkpoint_ref,
    post_turn_commit_sha, interrupt_reason, diff_summary, attempt_count, created_at, updated_at,
    completed_at";

/// Creates the SQLite WAL `agent_runs` and append-only `run_steps` tables.
pub async fn migrate_run_tables(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS agent_runs (
            run_id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            agent_id TEXT NOT NULL,
            cwd TEXT NOT NULL,
            worktree_path TEXT,
            title TEXT,
            prompt_text TEXT NOT NULL,
            status TEXT NOT NULL,
            recovery_policy TEXT NOT NULL DEFAULT 'ask',
            isolation_mode TEXT NOT NULL DEFAULT 'none',
            source TEXT NOT NULL DEFAULT 'interactive',
            current_step INTEGER NOT NULL DEFAULT 0,
            last_tool_title TEXT,
            last_plan_step TEXT,
            pre_turn_checkpoint_ref TEXT,
            pre_turn_commit_sha TEXT,
            post_turn_checkpoint_ref TEXT,
            post_turn_commit_sha TEXT,
            interrupt_reason TEXT,
            diff_summary TEXT,
            attempt_count INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            completed_at INTEGER
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_agent_runs_status_updated
         ON agent_runs(status, updated_at DESC)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_agent_runs_session_updated
         ON agent_runs(session_id, updated_at DESC)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS run_steps (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            run_id TEXT NOT NULL,
            step_index INTEGER NOT NULL,
            kind TEXT NOT NULL,
            summary TEXT NOT NULL,
            detail_json TEXT,
            checkpoint_ref TEXT,
            created_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_run_steps_run_id_id
         ON run_steps(run_id, id ASC)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

pub(crate) fn row_to_run(row: &sqlx::sqlite::SqliteRow) -> Result<AgentRunRecord> {
    let status_raw: String = row.try_get("status")?;
    let policy_raw: String = row.try_get("recovery_policy")?;
    let iso_raw: String = row.try_get("isolation_mode")?;
    Ok(AgentRunRecord {
        run_id: row.try_get("run_id")?,
        session_id: row.try_get("session_id")?,
        agent_id: row.try_get("agent_id")?,
        cwd: row.try_get("cwd")?,
        worktree_path: row.try_get("worktree_path")?,
        title: row.try_get("title")?,
        prompt_text: row.try_get("prompt_text")?,
        status: RunStatus::parse(&status_raw)?,
        recovery_policy: RecoveryPolicy::parse(&policy_raw).unwrap_or_default(),
        isolation_mode: RunIsolationMode::parse_lossy(&iso_raw),
        source: row.try_get("source")?,
        current_step: row.try_get("current_step")?,
        last_tool_title: row.try_get("last_tool_title")?,
        last_plan_step: row.try_get("last_plan_step")?,
        pre_turn_checkpoint_ref: row.try_get("pre_turn_checkpoint_ref")?,
        pre_turn_commit_sha: row.try_get("pre_turn_commit_sha")?,
        post_turn_checkpoint_ref: row.try_get("post_turn_checkpoint_ref")?,
        post_turn_commit_sha: row.try_get("post_turn_commit_sha")?,
        interrupt_reason: row.try_get("interrupt_reason")?,
        diff_summary: row.try_get("diff_summary")?,
        attempt_count: row.try_get("attempt_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        completed_at: row.try_get("completed_at")?,
    })
}

/// Inserts a new `running` durable run and its initial `run_started` append-only step.
pub async fn create_agent_run(pool: &SqlitePool, input: &NewAgentRun) -> Result<AgentRunRecord> {
    let run_id = format!("run-{}", &generate_host_id()[..12]);
    let now = now_epoch_millis();
    let prompt_text = truncate_utf8_bytes(input.prompt_text.trim(), MAX_RUN_PROMPT_BYTES);
    let cwd = truncate_utf8_bytes(input.cwd.trim(), MAX_CWD_BYTES);
    let worktree_path = input
        .worktree_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8_bytes(s, MAX_CWD_BYTES).to_owned());
    let title = input
        .title
        .as_deref()
        .map(|s| sanitize_run_summary(s, MAX_TITLE_BYTES))
        .filter(|s| !s.is_empty());
    let agent_id = input.agent_id.trim().to_ascii_lowercase();
    let source = input.source.trim().to_ascii_lowercase();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT INTO agent_runs (
            run_id, session_id, agent_id, cwd, worktree_path, title, prompt_text,
            status, recovery_policy, isolation_mode, source, current_step,
            attempt_count, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, 'running', ?, ?, ?, 0, 1, ?, ?)",
    )
    .bind(&run_id)
    .bind(input.session_id.trim())
    .bind(&agent_id)
    .bind(cwd)
    .bind(&worktree_path)
    .bind(&title)
    .bind(prompt_text)
    .bind(input.recovery_policy.as_str())
    .bind(input.isolation_mode.as_str())
    .bind(&source)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    let start_summary = sanitize_run_summary(
        if prompt_text.is_empty() {
            "Turn started"
        } else {
            prompt_text
        },
        MAX_STEP_SUMMARY_BYTES,
    );
    sqlx::query(
        "INSERT INTO run_steps (run_id, step_index, kind, summary, created_at)
         VALUES (?, 0, 'run_started', ?, ?)",
    )
    .bind(&run_id)
    .bind(&start_summary)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(AgentRunRecord {
        run_id,
        session_id: input.session_id.trim().to_owned(),
        agent_id,
        cwd: cwd.to_owned(),
        worktree_path,
        title,
        prompt_text: prompt_text.to_owned(),
        status: RunStatus::Running,
        recovery_policy: input.recovery_policy,
        isolation_mode: input.isolation_mode,
        source,
        current_step: 0,
        last_tool_title: None,
        last_plan_step: None,
        pre_turn_checkpoint_ref: None,
        pre_turn_commit_sha: None,
        post_turn_checkpoint_ref: None,
        post_turn_commit_sha: None,
        interrupt_reason: None,
        diff_summary: None,
        attempt_count: 1,
        created_at: now,
        updated_at: now,
        completed_at: None,
    })
}

/// Fetches a single durable run by `run_id`.
pub async fn get_agent_run(pool: &SqlitePool, run_id: &str) -> Result<Option<AgentRunRecord>> {
    let clean = validate_run_id(run_id)?;
    let sql = format!("SELECT {SELECT_RUN_COLS} FROM agent_runs WHERE run_id = ?");
    let row = sqlx::query(&sql).bind(&clean).fetch_optional(pool).await?;
    row.as_ref().map(row_to_run).transpose()
}

/// Fetches the most recent `running` durable run for `session_id`.
pub async fn get_active_run_for_session(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<AgentRunRecord>> {
    let sql = format!(
        "SELECT {SELECT_RUN_COLS} FROM agent_runs
         WHERE session_id = ? AND status = 'running'
         ORDER BY updated_at DESC LIMIT 1"
    );
    let row = sqlx::query(&sql)
        .bind(session_id.trim())
        .fetch_optional(pool)
        .await?;
    row.as_ref().map(row_to_run).transpose()
}

/// Lists durable runs with optional `status` and `session_id` filters.
pub async fn list_agent_runs(
    pool: &SqlitePool,
    status: Option<RunStatus>,
    session_id: Option<&str>,
    limit: usize,
) -> Result<Vec<AgentRunRecord>> {
    let cap = i64::try_from(limit.clamp(1, MAX_LIST_RUNS)).unwrap_or(64);
    let rows = match (status, session_id.map(str::trim).filter(|s| !s.is_empty())) {
        (Some(st), Some(sid)) => {
            let sql = format!(
                "SELECT {SELECT_RUN_COLS} FROM agent_runs
                 WHERE status = ? AND session_id = ?
                 ORDER BY updated_at DESC LIMIT ?"
            );
            sqlx::query(&sql)
                .bind(st.as_str())
                .bind(sid)
                .bind(cap)
                .fetch_all(pool)
                .await?
        }
        (Some(st), None) => {
            let sql = format!(
                "SELECT {SELECT_RUN_COLS} FROM agent_runs
                 WHERE status = ?
                 ORDER BY updated_at DESC LIMIT ?"
            );
            sqlx::query(&sql)
                .bind(st.as_str())
                .bind(cap)
                .fetch_all(pool)
                .await?
        }
        (None, Some(sid)) => {
            let sql = format!(
                "SELECT {SELECT_RUN_COLS} FROM agent_runs
                 WHERE session_id = ?
                 ORDER BY updated_at DESC LIMIT ?"
            );
            sqlx::query(&sql)
                .bind(sid)
                .bind(cap)
                .fetch_all(pool)
                .await?
        }
        (None, None) => {
            let sql = format!(
                "SELECT {SELECT_RUN_COLS} FROM agent_runs
                 ORDER BY updated_at DESC LIMIT ?"
            );
            sqlx::query(&sql).bind(cap).fetch_all(pool).await?
        }
    };
    rows.iter().map(row_to_run).collect()
}

/// Marks a `running` run as `completed`, `failed`, or `cancelled`.
pub async fn finish_agent_run(
    pool: &SqlitePool,
    run_id: &str,
    status: RunStatus,
    summary: &str,
) -> Result<bool> {
    finish_agent_run_for_attempt(pool, run_id, None, status, summary).await
}

/// Marks a `running` run as `completed`, `failed`, or `cancelled`, optionally fenced to a
/// specific `expected_attempt` so a stale attempt cannot overwrite a newer resumed attempt.
pub async fn finish_agent_run_for_attempt(
    pool: &SqlitePool,
    run_id: &str,
    expected_attempt: Option<i64>,
    status: RunStatus,
    summary: &str,
) -> Result<bool> {
    let clean_id = validate_run_id(run_id)?;
    let now = now_epoch_millis();
    let res = if let Some(attempt) = expected_attempt {
        sqlx::query(
            "UPDATE agent_runs
             SET status = ?, updated_at = ?, completed_at = ?
             WHERE run_id = ? AND status = 'running' AND attempt_count = ?",
        )
        .bind(status.as_str())
        .bind(now)
        .bind(now)
        .bind(&clean_id)
        .bind(attempt)
        .execute(pool)
        .await?
    } else {
        sqlx::query(
            "UPDATE agent_runs
             SET status = ?, updated_at = ?, completed_at = ?
             WHERE run_id = ? AND status = 'running'",
        )
        .bind(status.as_str())
        .bind(now)
        .bind(now)
        .bind(&clean_id)
        .execute(pool)
        .await?
    };
    if res.rows_affected() > 0 {
        let _ = append_run_step(pool, &clean_id, status.as_str(), summary, None, None).await;
        return Ok(true);
    }
    Ok(false)
}

/// Updates the `recovery_policy` for a durable run.
pub async fn set_run_recovery_policy(
    pool: &SqlitePool,
    run_id: &str,
    policy: RecoveryPolicy,
) -> Result<bool> {
    let clean_id = validate_run_id(run_id)?;
    let res =
        sqlx::query("UPDATE agent_runs SET recovery_policy = ?, updated_at = ? WHERE run_id = ?")
            .bind(policy.as_str())
            .bind(now_epoch_millis())
            .bind(&clean_id)
            .execute(pool)
            .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn prune_expired_agent_runs(
    pool: &SqlitePool,
    cutoff_ms: i64,
    max_rows: usize,
) -> Result<u64> {
    let cap = i64::try_from(max_rows.clamp(1, 2_000)).unwrap_or(500);
    let expired_ids: Vec<String> = sqlx::query_scalar(
        "SELECT run_id FROM agent_runs
         WHERE status IN ('completed', 'failed', 'cancelled')
           AND COALESCE(completed_at, updated_at) < ?
         ORDER BY updated_at ASC
         LIMIT ?",
    )
    .bind(cutoff_ms)
    .bind(cap)
    .fetch_all(pool)
    .await?;

    let mut pruned: u64 = 0;
    for chunk in expired_ids.chunks(100) {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        for run_id in chunk {
            let res = sqlx::query(
                "DELETE FROM agent_runs
                 WHERE run_id = ? AND status IN ('completed', 'failed', 'cancelled')",
            )
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
            if res.rows_affected() > 0 {
                sqlx::query("DELETE FROM run_steps WHERE run_id = ?")
                    .bind(run_id)
                    .execute(&mut *tx)
                    .await?;
                crate::run_dag_store::delete_dag_children_for_parent_tx(&mut tx, run_id).await?;
                pruned = pruned.saturating_add(res.rows_affected());
            }
        }
        tx.commit().await?;
    }

    let _ = sqlx::query(
        "DELETE FROM run_steps
         WHERE id IN (
             SELECT s.id FROM run_steps s
             WHERE NOT EXISTS (SELECT 1 FROM agent_runs a WHERE a.run_id = s.run_id)
             LIMIT ?
         )",
    )
    .bind(cap)
    .execute(pool)
    .await;
    crate::run_dag_store::prune_orphan_dag_children(pool, cap).await;

    Ok(pruned)
}

/// Cascade-deletes terminal durable runs and their steps for an expired session inside `tx`.
pub(crate) async fn delete_terminal_runs_for_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
) -> Result<()> {
    crate::run_dag_store::delete_terminal_dag_children_for_session_tx(tx, session_id).await?;
    sqlx::query(
        "DELETE FROM run_steps
         WHERE run_id IN (
             SELECT run_id FROM agent_runs
             WHERE session_id = ? AND status IN ('completed', 'failed', 'cancelled')
         )",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM agent_runs
         WHERE session_id = ? AND status IN ('completed', 'failed', 'cancelled')",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Returns distinct repo `cwd` paths (ordered by most recent activity) and protected checkpoint
/// refs for active/interrupted runs.
pub async fn list_checkpoint_pruning_context(
    pool: &SqlitePool,
) -> Result<(Vec<String>, HashSet<String>)> {
    let cwd_rows = sqlx::query(
        "SELECT cwd FROM agent_runs
         WHERE pre_turn_checkpoint_ref IS NOT NULL OR post_turn_checkpoint_ref IS NOT NULL
         GROUP BY cwd
         ORDER BY MAX(updated_at) DESC
         LIMIT 2048",
    )
    .fetch_all(pool)
    .await?;
    let cwds: Vec<String> = cwd_rows
        .iter()
        .filter_map(|r| r.try_get::<String, _>("cwd").ok())
        .filter(|s| !s.trim().is_empty())
        .collect();

    let ref_rows = sqlx::query(
        "SELECT pre_turn_checkpoint_ref, post_turn_checkpoint_ref
         FROM agent_runs
         WHERE status IN ('running', 'interrupted', 'parked', 'waiting_children')",
    )
    .fetch_all(pool)
    .await?;
    let mut protected = HashSet::new();
    for r in &ref_rows {
        if let Ok(Some(pre)) = r.try_get::<Option<String>, _>("pre_turn_checkpoint_ref") {
            protected.insert(pre);
        }
        if let Ok(Some(post)) = r.try_get::<Option<String>, _>("post_turn_checkpoint_ref") {
            protected.insert(post);
        }
    }
    Ok((cwds, protected))
}
