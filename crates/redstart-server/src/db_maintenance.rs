use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use sqlx::Row;
use tokio::sync::OnceCell;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::db::{ServerDb, now_epoch_secs};
use crate::registry::AgentRegistry;
pub use crate::uploads_retention::prune_expired_uploads;
use crate::uploads_retention::{days_to_i64_secs, parse_env_days};

/// Default retention window (days) for heavy `raw_json` blobs on completed tool events.
pub const DEFAULT_RAW_JSON_RETENTION_DAYS: u64 = 30;
/// Default retention window (days) for inactive, unpinned session transcripts and FTS entries.
pub const DEFAULT_SESSION_RETENTION_DAYS: u64 = 90;
/// Default retention window (days) for uploaded attachment files in `uploads/`.
pub const DEFAULT_UPLOAD_RETENTION_DAYS: u64 = 30;
/// Default background maintenance sweep cadence (24 hours).
pub const DEFAULT_SWEEP_INTERVAL_SECS: u64 = 86_400;

const INITIAL_SWEEP_DELAY_SECS: u64 = 60;
const COMPACT_BATCH_LIMIT: i64 = 500;
const MAX_COMPACT_BATCHES: usize = 40;
const PRUNE_SESSION_BATCH_LIMIT: usize = 25;
const MAX_PRUNE_SESSIONS_PER_SWEEP: usize = 500;
const INCREMENTAL_VACUUM_PAGES: i64 = 512;
const LEGACY_VACUUM_FREELIST_THRESHOLD: i64 = 512;

/// Configurable retention windows for SQLite maintenance and uploaded attachment rolloff.
///
/// Any retention field set to `0` disables that specific cleanup tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub raw_json_retention_days: u64,
    pub session_retention_days: u64,
    pub upload_retention_days: u64,
    pub sweep_interval_secs: u64,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            raw_json_retention_days: DEFAULT_RAW_JSON_RETENTION_DAYS,
            session_retention_days: DEFAULT_SESSION_RETENTION_DAYS,
            upload_retention_days: DEFAULT_UPLOAD_RETENTION_DAYS,
            sweep_interval_secs: DEFAULT_SWEEP_INTERVAL_SECS,
        }
    }
}

impl RetentionPolicy {
    /// Reads retention overrides from environment variables (`REDSTART_RAW_JSON_RETENTION_DAYS`,
    /// `REDSTART_RETENTION_DAYS`, `REDSTART_UPLOAD_RETENTION_DAYS`), falling back to safe defaults.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            raw_json_retention_days: parse_env_days(
                "REDSTART_RAW_JSON_RETENTION_DAYS",
                DEFAULT_RAW_JSON_RETENTION_DAYS,
            ),
            session_retention_days: parse_env_days(
                "REDSTART_RETENTION_DAYS",
                DEFAULT_SESSION_RETENTION_DAYS,
            ),
            upload_retention_days: parse_env_days(
                "REDSTART_UPLOAD_RETENTION_DAYS",
                DEFAULT_UPLOAD_RETENTION_DAYS,
            ),
            sweep_interval_secs: DEFAULT_SWEEP_INTERVAL_SECS,
        }
    }
}

/// Summary counters returned by a single maintenance sweep.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceReport {
    pub compacted_tool_rows: u64,
    pub pruned_sessions: u64,
    pub pruned_events: u64,
    pub pruned_runs: u64,
    pub pruned_uploads: u64,
    pub reclaimed_pages: bool,
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Clonable handle owning the background DB + uploads maintenance task.
#[derive(Clone)]
pub struct MaintenanceHandle {
    _guard: Arc<AbortOnDrop>,
}

impl MaintenanceHandle {
    /// Spawns a periodic background maintenance task that aborts cleanly when all handles drop.
    #[must_use]
    pub fn spawn(
        db: Arc<OnceCell<ServerDb>>,
        registry: AgentRegistry,
        uploads_dir: Option<PathBuf>,
        policy: RetentionPolicy,
    ) -> Self {
        let interval_secs = policy.sweep_interval_secs.max(60);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(INITIAL_SWEEP_DELAY_SECS)).await;
            let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                run_scheduled_sweep(&db, &registry, uploads_dir.as_deref(), policy).await;
            }
        });
        Self {
            _guard: Arc::new(AbortOnDrop(handle)),
        }
    }
}

async fn run_db_sweep_step(db_ref: &ServerDb, registry: &AgentRegistry, policy: RetentionPolicy) {
    let active_sids: HashSet<String> = registry
        .active_turns()
        .into_iter()
        .map(|t| t.session_id)
        .collect();
    match run_db_maintenance_with_live_check(
        db_ref,
        &policy,
        &active_sids,
        now_epoch_secs(),
        |sid| registry.is_session_live(sid),
    )
    .await
    {
        Ok(r)
            if r.compacted_tool_rows > 0
                || r.pruned_sessions > 0
                || r.pruned_runs > 0
                || r.reclaimed_pages =>
        {
            info!(
                compacted_tool_rows = r.compacted_tool_rows,
                pruned_sessions = r.pruned_sessions,
                pruned_events = r.pruned_events,
                pruned_runs = r.pruned_runs,
                reclaimed_pages = r.reclaimed_pages,
                "Completed SQLite retention maintenance sweep"
            );
        }
        Ok(_) => debug!("SQLite retention maintenance sweep found nothing to prune"),
        Err(err) => warn!(error = %err, "SQLite retention maintenance sweep failed"),
    }
    let pruned_ckpts = crate::run_checkpoints::prune_all_checkpoints(db_ref).await;
    if pruned_ckpts > 0 {
        info!(
            pruned_checkpoints = pruned_ckpts,
            "Pruned expired Git checkpoint refs"
        );
    }
    let wait_cutoff_ms = crate::db_attention::now_epoch_millis()
        .saturating_sub(i64::try_from(policy.session_retention_days).unwrap_or(90) * 86_400_000);
    let _ = crate::run_waits_store::prune_terminal_waits(db_ref.pool(), wait_cutoff_ms, 200).await;
    let _ = crate::mcp_hub_ledger::prune_mcp_tool_ledger(db_ref.pool(), wait_cutoff_ms, 500).await;
    let _ = crate::session_auto_archive::run_auto_archive_pass(db_ref, registry).await;
}

async fn run_scheduled_sweep(
    db: &OnceCell<ServerDb>,
    registry: &AgentRegistry,
    uploads_dir: Option<&Path>,
    policy: RetentionPolicy,
) {
    if let Some(db_ref) = db.get() {
        run_db_sweep_step(db_ref, registry, policy).await;
    }
    if let Some(dir) = uploads_dir {
        let pruned =
            prune_expired_uploads(dir, policy.upload_retention_days, SystemTime::now()).await;
        if pruned > 0 {
            info!(pruned_uploads = pruned, dir = %dir.display(), "Pruned expired uploads");
        }
    }
}

/// Runs one bounded SQLite retention and space-reclamation sweep.
///
/// Preserves all pinned sessions, active turns, `client_state`-referenced sessions, reusable
/// scheduled-task sessions, sessions with queued prompts, `agent_memories`, and `scheduled_tasks`.
#[allow(clippy::implicit_hasher)]
pub async fn run_db_maintenance(
    db: &ServerDb,
    policy: &RetentionPolicy,
    active_session_ids: &HashSet<String>,
    now_secs: i64,
) -> Result<MaintenanceReport> {
    run_db_maintenance_with_live_check(db, policy, active_session_ids, now_secs, |_| false).await
}

/// Runs one bounded SQLite retention sweep while re-checking `is_session_live` inside each write
/// transaction so newly started turns, active `session/load`s, or open background tools cannot race
/// with compaction or deletion.
#[allow(clippy::implicit_hasher)]
pub async fn run_db_maintenance_with_live_check(
    db: &ServerDb,
    policy: &RetentionPolicy,
    active_session_ids: &HashSet<String>,
    now_secs: i64,
    is_session_live: impl Fn(&str) -> bool,
) -> Result<MaintenanceReport> {
    let mut report = MaintenanceReport::default();
    let protected = collect_protected_sessions(db, active_session_ids).await?;

    if policy.raw_json_retention_days > 0 {
        let cutoff = now_secs.saturating_sub(days_to_i64_secs(policy.raw_json_retention_days));
        report.compacted_tool_rows =
            compact_old_tool_raw_json(db, cutoff, &protected, &is_session_live).await?;
    }

    if policy.session_retention_days > 0 {
        let cutoff = now_secs.saturating_sub(days_to_i64_secs(policy.session_retention_days));
        let (sessions, events) =
            prune_expired_sessions(db, cutoff, &protected, &is_session_live).await?;
        report.pruned_sessions = sessions;
        report.pruned_events = events;
        report.pruned_runs = crate::run_store::prune_expired_agent_runs(
            db.pool(),
            cutoff.saturating_mul(1_000),
            MAX_PRUNE_SESSIONS_PER_SWEEP,
        )
        .await?;
    }

    report.reclaimed_pages = reclaim_sqlite_space(db).await;
    Ok(report)
}

pub(crate) async fn collect_protected_sessions(
    db: &ServerDb,
    active_session_ids: &HashSet<String>,
) -> Result<HashSet<String>> {
    let mut protected = active_session_ids.clone();
    let queries = [
        "SELECT session_id FROM session_meta WHERE pinned = 1",
        "SELECT value FROM client_state WHERE key = 'active_session_id' OR key LIKE 'last_session:%'",
        "SELECT last_session_id FROM scheduled_tasks WHERE reuse_session = 1 AND last_session_id IS NOT NULL",
        "SELECT DISTINCT session_id FROM queued_prompts",
        "SELECT DISTINCT session_id FROM agent_runs WHERE status IN ('running', 'interrupted', 'parked', 'waiting_children')",
    ];
    for q in queries {
        let rows: Vec<String> = sqlx::query_scalar(q).fetch_all(db.pool()).await?;
        for sid in rows {
            let trimmed = sid.trim();
            if !trimmed.is_empty() {
                protected.insert(trimmed.to_owned());
            }
        }
    }
    Ok(protected)
}

async fn compact_old_tool_raw_json(
    db: &ServerDb,
    cutoff: i64,
    protected: &HashSet<String>,
    is_session_live: &impl Fn(&str) -> bool,
) -> Result<u64> {
    let mut total_compacted: u64 = 0;
    let mut last_seen_id: i64 = 0;

    for _ in 0..MAX_COMPACT_BATCHES {
        let candidates = sqlx::query(
            "SELECT e.id, e.session_id
             FROM session_events e
             WHERE e.id > ?
               AND e.raw_json IS NOT NULL
               AND e.kind = 'tool'
               AND e.status IN ('completed', 'failed', 'error', 'cancelled')
               AND e.updated_at < ?
               AND NOT EXISTS (SELECT 1 FROM session_meta m WHERE m.session_id = e.session_id AND m.pinned = 1)
               AND NOT EXISTS (SELECT 1 FROM queued_prompts q WHERE q.session_id = e.session_id)
               AND NOT EXISTS (SELECT 1 FROM scheduled_tasks t WHERE t.last_session_id = e.session_id AND t.reuse_session = 1)
               AND NOT EXISTS (SELECT 1 FROM client_state c WHERE (c.key = 'active_session_id' OR c.key LIKE 'last_session:%') AND c.value = e.session_id)
             ORDER BY e.id ASC
             LIMIT ?",
        )
        .bind(last_seen_id)
        .bind(cutoff)
        .bind(COMPACT_BATCH_LIMIT)
        .fetch_all(db.pool())
        .await?;

        if candidates.is_empty() {
            break;
        }

        let mut rows_to_compact = Vec::with_capacity(candidates.len());
        for row in &candidates {
            let id: i64 = row.get("id");
            let sid: String = row.get("session_id");
            last_seen_id = last_seen_id.max(id);
            if !protected.contains(&sid) && !is_session_live(&sid) {
                rows_to_compact.push((id, sid));
            }
        }

        if !rows_to_compact.is_empty() {
            let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
            for (id, sid) in rows_to_compact {
                if is_session_live(&sid) {
                    continue;
                }
                let res = sqlx::query(
                    "UPDATE session_events
                     SET raw_json = NULL
                     WHERE id = ?
                       AND raw_json IS NOT NULL
                       AND kind = 'tool'
                       AND status IN ('completed', 'failed', 'error', 'cancelled')
                       AND updated_at < ?
                       AND NOT EXISTS (SELECT 1 FROM session_meta m WHERE m.session_id = session_events.session_id AND m.pinned = 1)
                       AND NOT EXISTS (SELECT 1 FROM queued_prompts q WHERE q.session_id = session_events.session_id)
                       AND NOT EXISTS (SELECT 1 FROM scheduled_tasks t WHERE t.last_session_id = session_events.session_id AND t.reuse_session = 1)
                       AND NOT EXISTS (SELECT 1 FROM client_state c WHERE (c.key = 'active_session_id' OR c.key LIKE 'last_session:%') AND c.value = session_events.session_id)
                       AND NOT EXISTS (SELECT 1 FROM agent_runs a WHERE a.session_id = session_events.session_id AND a.status IN ('running', 'interrupted', 'parked', 'waiting_children'))",
                )
                .bind(id)
                .bind(cutoff)
                .execute(&mut *tx)
                .await?;
                total_compacted = total_compacted.saturating_add(res.rows_affected());
            }
            tx.commit().await?;
        }

        if candidates.len() < usize::try_from(COMPACT_BATCH_LIMIT).unwrap_or(500) {
            break;
        }
    }

    Ok(total_compacted)
}

async fn prune_expired_sessions(
    db: &ServerDb,
    cutoff: i64,
    protected: &HashSet<String>,
    is_session_live: &impl Fn(&str) -> bool,
) -> Result<(u64, u64)> {
    // Candidate sessions whose latest known activity across both session_events and session_meta
    // is strictly older than `cutoff`.
    let candidate_sids: Vec<String> = sqlx::query_scalar(
        "SELECT sid FROM (
             SELECT session_id AS sid, MAX(updated_at) AS last_ts
             FROM session_events
             GROUP BY session_id
             UNION
             SELECT session_id AS sid, updated_at AS last_ts
             FROM session_meta
         ) s
         WHERE NOT EXISTS (SELECT 1 FROM session_meta m WHERE m.session_id = s.sid AND m.pinned = 1)
           AND NOT EXISTS (SELECT 1 FROM queued_prompts q WHERE q.session_id = s.sid)
           AND NOT EXISTS (SELECT 1 FROM scheduled_tasks t WHERE t.last_session_id = s.sid AND t.reuse_session = 1)
           AND NOT EXISTS (SELECT 1 FROM client_state c WHERE (c.key = 'active_session_id' OR c.key LIKE 'last_session:%') AND c.value = s.sid)
         GROUP BY sid
         HAVING MAX(last_ts) < ?
         LIMIT ?",
    )
    .bind(cutoff)
    .bind(i64::try_from(MAX_PRUNE_SESSIONS_PER_SWEEP).unwrap_or(500))
    .fetch_all(db.pool())
    .await?;

    let eligible: Vec<String> = candidate_sids
        .into_iter()
        .filter(|sid| !protected.contains(sid) && !is_session_live(sid))
        .collect();
    if eligible.is_empty() {
        return Ok((0, 0));
    }

    let mut pruned_sessions: u64 = 0;
    let mut pruned_events: u64 = 0;

    for chunk in eligible.chunks(PRUNE_SESSION_BATCH_LIMIT) {
        let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
        for sid in chunk {
            // Re-verify inside the write lock so concurrent pins, activity, or queued prompts
            // can never race with deletion.
            let still_protected: i64 = sqlx::query_scalar(
                "SELECT (
                     EXISTS (SELECT 1 FROM session_meta WHERE session_id = ?1 AND (pinned = 1 OR updated_at >= ?2))
                     OR EXISTS (SELECT 1 FROM session_events WHERE session_id = ?1 AND updated_at >= ?2)
                     OR EXISTS (SELECT 1 FROM queued_prompts WHERE session_id = ?1)
                     OR EXISTS (SELECT 1 FROM scheduled_tasks WHERE last_session_id = ?1 AND reuse_session = 1)
                     OR EXISTS (SELECT 1 FROM client_state WHERE (key = 'active_session_id' OR key LIKE 'last_session:%') AND value = ?1)
                     OR EXISTS (SELECT 1 FROM agent_runs WHERE session_id = ?1 AND status IN ('running', 'interrupted', 'parked', 'waiting_children'))
                 )",
            )
            .bind(sid)
            .bind(cutoff)
            .fetch_one(&mut *tx)
            .await?;

            if still_protected != 0 || is_session_live(sid) {
                continue;
            }

            let ev_res = sqlx::query("DELETE FROM session_events WHERE session_id = ?")
                .bind(sid)
                .execute(&mut *tx)
                .await?;
            let fts_res = sqlx::query("DELETE FROM session_turns_fts WHERE session_id = ?")
                .bind(sid)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM session_fts_sessions WHERE session_id = ?")
                .bind(sid)
                .execute(&mut *tx)
                .await?;
            let meta_res =
                sqlx::query("DELETE FROM session_meta WHERE session_id = ? AND pinned = 0")
                    .bind(sid)
                    .execute(&mut *tx)
                    .await?;
            crate::run_store::delete_terminal_runs_for_session(&mut tx, sid).await?;
            crate::turn_telemetry_store::delete_turn_telemetry_for_session(&mut tx, sid).await?;

            if ev_res.rows_affected() > 0
                || fts_res.rows_affected() > 0
                || meta_res.rows_affected() > 0
            {
                pruned_sessions = pruned_sessions.saturating_add(1);
                pruned_events = pruned_events.saturating_add(ev_res.rows_affected());
            }
        }
        tx.commit().await?;
    }

    Ok((pruned_sessions, pruned_events))
}

async fn reclaim_sqlite_space(db: &ServerDb) -> bool {
    let Ok(mut conn) = db.pool().acquire().await else {
        return false;
    };
    let auto_vacuum: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&mut *conn)
        .await
        .unwrap_or(0);
    let freelist: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(&mut *conn)
        .await
        .unwrap_or(0);

    let mut reclaimed = false;
    if auto_vacuum == 2 && freelist > 0 {
        let query = format!("PRAGMA incremental_vacuum({INCREMENTAL_VACUUM_PAGES})");
        if let Err(err) = sqlx::query(sqlx::AssertSqlSafe(query))
            .execute(&mut *conn)
            .await
        {
            warn!(error = %err, "SQLite incremental_vacuum failed");
        } else {
            reclaimed = true;
        }
    } else if auto_vacuum == 0
        && freelist >= LEGACY_VACUUM_FREELIST_THRESHOLD
        && sqlx::query("PRAGMA auto_vacuum = INCREMENTAL")
            .execute(&mut *conn)
            .await
            .is_ok()
    {
        if let Err(err) = sqlx::query("VACUUM").execute(&mut *conn).await {
            warn!(error = %err, "SQLite one-time VACUUM failed");
            let _ = sqlx::query("PRAGMA auto_vacuum = NONE")
                .execute(&mut *conn)
                .await;
        } else {
            reclaimed = true;
        }
    }

    if let Err(err) = sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
        .execute(&mut *conn)
        .await
    {
        debug!(error = %err, "SQLite passive WAL checkpoint returned warning");
    }
    let _ = sqlx::query("PRAGMA optimize").execute(&mut *conn).await;
    reclaimed
}
