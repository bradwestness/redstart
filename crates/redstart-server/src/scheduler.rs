use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;
use tokio::sync::{OnceCell, broadcast};
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::db::{ScheduledTask, ServerDb};
use crate::registry::AgentRegistry;
pub use crate::scheduler_cron::{CronSchedule, compute_next_run};
use crate::scheduler_rpc::{
    MAX_SCHEDULER_PREVIEW_CHARS, SessionLoadPolicy, prepare_agent_session, send_and_collect_prompt,
};

const TICK_INTERVAL: Duration = Duration::from_secs(15);
const PROMPT_EXEC_TIMEOUT: Duration = Duration::from_mins(15);

/// RAII guard owning membership in `SchedulerHandle::running_ids` so future cancellation before
/// spawning or panics during execution can never permanently strand a schedule ID.
struct RunningTaskGuard {
    running_ids: Arc<Mutex<HashSet<String>>>,
    task_id: String,
}

impl RunningTaskGuard {
    fn try_acquire(running_ids: &Arc<Mutex<HashSet<String>>>, task_id: &str) -> Option<Self> {
        let mut guard = running_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.insert(task_id.to_owned()) {
            return None;
        }
        Some(Self {
            running_ids: Arc::clone(running_ids),
            task_id: task_id.to_owned(),
        })
    }
}

impl Drop for RunningTaskGuard {
    fn drop(&mut self) {
        let mut running = self
            .running_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.remove(&self.task_id);
    }
}

/// Computes the post-run `next_run_at` value from the *current* SQLite schedule row so concurrent
/// pauses, re-enables, cron edits, or manual `run_now` runs are never clobbered by stale state.
fn compute_post_run_next_run(
    current: &ScheduledTask,
    advance_schedule: bool,
    now: i64,
) -> Option<i64> {
    if !current.enabled {
        return None;
    }
    if !advance_schedule {
        return current
            .next_run_at
            .or_else(|| compute_next_run(&current.cron_expr, now).ok());
    }
    current
        .next_run_at
        .filter(|&ts| ts > now)
        .or_else(|| compute_next_run(&current.cron_expr, now).ok())
}

/// Background cron scheduler supervising scheduled ACP prompts and pushing completion alerts.
#[derive(Clone)]
pub struct SchedulerHandle {
    registry: AgentRegistry,
    phone_action_tx: broadcast::Sender<String>,
    db_cell: Arc<OnceCell<ServerDb>>,
    running_ids: Arc<Mutex<HashSet<String>>>,
    run_counter: Arc<AtomicU64>,
}

impl SchedulerHandle {
    /// Creates and spawns the background cron loop if running inside a Tokio runtime.
    #[must_use]
    pub fn spawn(
        registry: AgentRegistry,
        phone_action_tx: broadcast::Sender<String>,
        db_cell: Arc<OnceCell<ServerDb>>,
    ) -> Self {
        let handle = Self {
            registry,
            phone_action_tx,
            db_cell,
            running_ids: Arc::new(Mutex::new(HashSet::new())),
            run_counter: Arc::new(AtomicU64::new(1)),
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let bg = handle.clone();
            rt.spawn(async move {
                bg.tick_loop().await;
            });
        }
        handle
    }

    /// Triggers an existing scheduled task immediately in the background.
    pub async fn run_now(&self, task_id: &str) -> Result<ScheduledTask, String> {
        let db = self
            .get_db()
            .await
            .ok_or_else(|| "database unavailable".to_owned())?;
        let task = db
            .get_scheduled_task(task_id)
            .await
            .map_err(|err| format!("failed loading schedule: {err}"))?
            .ok_or_else(|| format!("unknown schedule `{task_id}`"))?;
        self.trigger_task(db, task.clone(), false).await?;
        Ok(task)
    }

    async fn get_db(&self) -> Option<ServerDb> {
        self.db_cell
            .get_or_try_init(|| async {
                let path = ServerDb::default_path();
                match ServerDb::open(&path).await {
                    Ok(db) => Ok(db),
                    Err(err) => {
                        warn!(error = %err, "Scheduler failed opening persistent DB; using in-memory");
                        ServerDb::open_in_memory().await
                    }
                }
            })
            .await
            .ok()
            .cloned()
    }

    async fn tick_loop(self) {
        let mut interval = tokio::time::interval(TICK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Skip the immediate startup tick so the server finishes binding first.
        interval.tick().await;
        loop {
            interval.tick().await;
            let Some(db) = self.get_db().await else {
                continue;
            };
            let Ok(tasks) = db.list_scheduled_tasks().await else {
                continue;
            };
            let now = unix_now();
            for task in tasks {
                if !task.enabled {
                    continue;
                }
                let due = match task.next_run_at {
                    Some(ts) => ts <= now,
                    None => false,
                };
                if due && let Err(err) = self.trigger_task(db.clone(), task.clone(), true).await {
                    warn!(task_id = %task.id, error = %err, "Skipping due scheduled task");
                }
            }
        }
    }

    async fn trigger_task(
        &self,
        db: ServerDb,
        task: ScheduledTask,
        advance_schedule: bool,
    ) -> Result<(), String> {
        let running_guard = RunningTaskGuard::try_acquire(&self.running_ids, &task.id)
            .ok_or_else(|| "schedule is already running".to_owned())?;
        let now = unix_now();
        let next_run = if task.enabled {
            if advance_schedule {
                compute_next_run(&task.cron_expr, now).ok()
            } else {
                task.next_run_at
                    .or_else(|| compute_next_run(&task.cron_expr, now).ok())
            }
        } else {
            None
        };
        let _ = db.mark_schedule_running(&task.id, next_run).await;

        let handle = self.clone();
        let run_seq = self.run_counter.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            handle
                .execute_task(db, task, run_seq, advance_schedule, running_guard)
                .await;
        });
        Ok(())
    }

    async fn execute_task(
        &self,
        db: ServerDb,
        task: ScheduledTask,
        run_seq: u64,
        advance_schedule: bool,
        _running_guard: RunningTaskGuard,
    ) {
        let task_id = task.id.clone();
        let agent_label = task
            .agent_id
            .clone()
            .unwrap_or_else(|| "default".to_owned());
        info!(task_id = %task_id, name = %task.name, agent = %agent_label, "Executing scheduled prompt");

        let resolved_agent_id = match task.agent_id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => id.to_ascii_lowercase(),
            _ => self.registry.default_id().to_owned(),
        };
        let agent = match task.agent_id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => self.registry.get_or_spawn(id),
            _ => Some(self.registry.default_agent()),
        };

        let outcome = if let Some(agent_handle) = agent {
            run_acp_prompt(&db, &agent_handle, &task, run_seq).await
        } else {
            Err(format!("unknown ACP agent `{agent_label}`"))
        };

        // Re-read the latest DB row so concurrent edits/pauses/enables/deletes are respected.
        let latest = db.get_scheduled_task(&task_id).await.ok().flatten();
        let display_name = latest
            .as_ref()
            .map_or_else(|| task.name.clone(), |t| t.name.clone());
        let next_run = latest
            .as_ref()
            .and_then(|cur| compute_post_run_next_run(cur, advance_schedule, unix_now()));

        match outcome {
            Ok((session_id, reply_preview)) => {
                self.record_schedule_success(
                    &db,
                    &task,
                    &resolved_agent_id,
                    &display_name,
                    &session_id,
                    &reply_preview,
                    latest.is_some(),
                    next_run,
                )
                .await;
            }
            Err(err) => {
                self.record_schedule_failure(
                    &db,
                    &task,
                    &resolved_agent_id,
                    &display_name,
                    &err,
                    latest.is_some(),
                    next_run,
                )
                .await;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_schedule_success(
        &self,
        db: &ServerDb,
        task: &ScheduledTask,
        resolved_agent_id: &str,
        display_name: &str,
        session_id: &str,
        reply_preview: &str,
        task_exists: bool,
        next_run: Option<i64>,
    ) {
        let clean_snippet = clean_preview_snippet(reply_preview);
        let _ = db
            .upsert_meta(
                session_id,
                None,
                Some(false),
                Some(display_name),
                Some(&task.cwd),
            )
            .await;
        let _ = db
            .record_turn_completed(
                session_id,
                Some(resolved_agent_id),
                "ok",
                Some(&clean_snippet),
                crate::db_attention::now_epoch_millis(),
            )
            .await;
        if task_exists {
            let _ = db
                .record_schedule_result(
                    &task.id,
                    "ok",
                    None,
                    Some(session_id),
                    Some(&clean_snippet),
                    next_run,
                )
                .await;
        }
        let notify = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "notify",
                "title": display_name,
                "body": clean_snippet,
                "agentId": resolved_agent_id,
                "sessionId": session_id,
                "scheduleId": task.id,
            }
        });
        let _ = self.phone_action_tx.send(notify.to_string());
        crate::indexer_state::broadcast_attention_changed(
            &self.phone_action_tx,
            Some(resolved_agent_id),
            Some(session_id),
        );
        info!(task_id = %task.id, session_id = %session_id, "Scheduled prompt completed");
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_schedule_failure(
        &self,
        db: &ServerDb,
        task: &ScheduledTask,
        resolved_agent_id: &str,
        display_name: &str,
        err: &str,
        task_exists: bool,
        next_run: Option<i64>,
    ) {
        warn!(task_id = %task.id, error = %err, "Scheduled prompt failed");
        if let Some(ref sid) = task.last_session_id {
            let _ = db
                .record_turn_completed(
                    sid,
                    Some(resolved_agent_id),
                    "error",
                    Some(err),
                    crate::db_attention::now_epoch_millis(),
                )
                .await;
        }
        if task_exists {
            let _ = db
                .record_schedule_result(&task.id, "error", Some(err), None, None, next_run)
                .await;
        }
        let notify = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "notify",
                "title": format!("{display_name} (failed)"),
                "body": err,
                "agentId": resolved_agent_id,
                "sessionId": task.last_session_id,
                "scheduleId": task.id,
            }
        });
        let _ = self.phone_action_tx.send(notify.to_string());
        crate::indexer_state::broadcast_attention_changed(
            &self.phone_action_tx,
            Some(resolved_agent_id),
            task.last_session_id.as_deref(),
        );
    }
}

async fn resolve_reusable_session_id(db: &ServerDb, task: &ScheduledTask) -> Option<String> {
    if !task.reuse_session {
        return None;
    }
    let sid = task.last_session_id.as_deref()?.trim();
    if sid.is_empty() {
        return None;
    }
    if db.is_session_archived(sid).await.unwrap_or(false) {
        info!(
            task_id = %task.id,
            archived_session_id = %sid,
            "Scheduled task last session is archived; starting a fresh unarchived session"
        );
        return None;
    }
    Some(sid.to_owned())
}

async fn run_acp_prompt(
    db: &ServerDb,
    agent: &AgentHandle,
    task: &ScheduledTask,
    run_seq: u64,
) -> Result<(String, String), String> {
    let prefix = format!("sched-{run_seq}");
    let existing = resolve_reusable_session_id(db, task).await;
    let prepared = prepare_agent_session(
        agent,
        existing.as_deref(),
        &task.cwd,
        &prefix,
        SessionLoadPolicy::FallbackToNew,
    )
    .await?;
    let session_id = prepared.session_id.clone();
    let reply_buf = send_and_collect_prompt(
        agent,
        prepared,
        &task.prompt,
        &prefix,
        PROMPT_EXEC_TIMEOUT,
        MAX_SCHEDULER_PREVIEW_CHARS,
    )
    .await?;
    Ok((session_id, reply_buf))
}

fn clean_preview_snippet(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Scheduled task finished.".to_owned();
    }
    let collapsed: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for ch in collapsed.chars().take(200) {
        out.push(ch);
    }
    if collapsed.chars().count() > 200 {
        out.push('…');
    }
    out
}

fn unix_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_task(enabled: bool, cron_expr: &str, next_run_at: Option<i64>) -> ScheduledTask {
        ScheduledTask {
            id: "sched-test".to_owned(),
            name: "Test".to_owned(),
            prompt: "ping".to_owned(),
            cron_expr: cron_expr.to_owned(),
            agent_id: None,
            cwd: "/tmp".to_owned(),
            reuse_session: false,
            enabled,
            last_run_at: None,
            last_status: None,
            last_error: None,
            last_session_id: None,
            last_preview: None,
            next_run_at,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000,
        }
    }

    #[test]
    fn computes_upcoming_local_run_timestamp() {
        let now = unix_now();
        let next = compute_next_run("*/5 * * * *", now).expect("next run");
        assert!(next > now);
        assert!(next <= now + 6 * 60);
        assert_eq!(next.rem_euclid(60), 0);
    }

    #[test]
    fn running_task_guard_releases_id_on_drop_or_unwind() {
        let running = Arc::new(Mutex::new(HashSet::new()));
        let g1 = RunningTaskGuard::try_acquire(&running, "sched-1").expect("first acquire");
        assert!(
            RunningTaskGuard::try_acquire(&running, "sched-1").is_none(),
            "duplicate acquire must fail while guard is held"
        );
        drop(g1);
        assert!(
            RunningTaskGuard::try_acquire(&running, "sched-1").is_some(),
            "dropping guard must release task id"
        );
    }

    #[test]
    fn post_run_next_run_respects_concurrent_pause_enable_edit_and_manual_run() {
        let now = 1_700_000_000;
        let future = now + 3600;

        // Paused mid-run -> None.
        let paused = sample_task(false, "*/5 * * * *", Some(future));
        assert_eq!(compute_post_run_next_run(&paused, true, now), None);

        // Re-enabled mid-run (or edited to a new future time) -> preserves future next_run_at.
        let reenabled = sample_task(true, "0 9 * * 1-5", Some(future));
        assert_eq!(
            compute_post_run_next_run(&reenabled, false, now),
            Some(future)
        );
        assert_eq!(
            compute_post_run_next_run(&reenabled, true, now),
            Some(future)
        );

        // Manual run (`advance_schedule = false`) crossing a due timestamp preserves it.
        let due_manual = sample_task(true, "*/5 * * * *", Some(now - 10));
        assert_eq!(
            compute_post_run_next_run(&due_manual, false, now),
            Some(now - 10)
        );

        // Scheduled run (`advance_schedule = true`) whose stored next_run_at already passed
        // recomputes strictly after `now`.
        let overdue_sched = sample_task(true, "*/5 * * * *", Some(now - 10));
        let recomputed = compute_post_run_next_run(&overdue_sched, true, now).expect("recompute");
        assert!(recomputed > now);
    }

    #[tokio::test]
    async fn resolve_reusable_session_id_skips_archived_sessions() {
        let db = ServerDb::open_in_memory().await.expect("open db");

        let mut task = sample_task(true, "0 18 * * 2", None);
        task.reuse_session = true;
        task.last_session_id = Some("sess-roundup".to_owned());

        // Active / unarchived session is reused.
        db.upsert_meta(
            "sess-roundup",
            None,
            Some(false),
            Some("Weekly Roundup"),
            Some("/tmp"),
        )
        .await
        .expect("upsert unarchived");
        assert!(!db.is_session_archived("sess-roundup").await.expect("check"));
        assert_eq!(
            resolve_reusable_session_id(&db, &task).await.as_deref(),
            Some("sess-roundup")
        );

        // Archiving the session forces the next run to start a fresh session instead of reviving it.
        db.upsert_meta("sess-roundup", None, Some(true), None, None)
            .await
            .expect("archive session");
        assert!(db.is_session_archived("sess-roundup").await.expect("check"));
        assert_eq!(resolve_reusable_session_id(&db, &task).await, None);

        // Non-reusing task always starts fresh.
        task.reuse_session = false;
        db.upsert_meta("sess-roundup", None, Some(false), None, None)
            .await
            .expect("unarchive");
        assert_eq!(resolve_reusable_session_id(&db, &task).await, None);
    }
}
