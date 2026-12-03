use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, TimeZone, Timelike};
use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast};
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::db::{ScheduledTask, ServerDb};
use crate::registry::AgentRegistry;

const TICK_INTERVAL: Duration = Duration::from_secs(15);
const RPC_SETUP_TIMEOUT: Duration = Duration::from_secs(30);
const PROMPT_EXEC_TIMEOUT: Duration = Duration::from_mins(15);
const MAX_REPLY_PREVIEW_CHARS: usize = 2000;

/// Parsed 5-field cron schedule (`minute hour day-of-month month day-of-week`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days_of_month: Vec<u32>,
    months: Vec<u32>,
    days_of_week: Vec<u32>,
    dom_is_wildcard: bool,
    dow_is_wildcard: bool,
}

impl CronSchedule {
    /// Parses standard 5-field cron expressions and common `@` aliases (`@hourly`, `@daily`,
    /// `@midnight`, `@weekly`, `@monthly`).
    pub fn parse(expr: &str) -> Result<Self, String> {
        let trimmed = expr.trim();
        let expanded = match trimmed.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            _ => trimmed,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(
                "cron expression must have 5 fields: minute hour day-of-month month day-of-week"
                    .to_owned(),
            );
        }
        let minutes = parse_cron_field(fields[0], 0, 59, false)?;
        let hours = parse_cron_field(fields[1], 0, 23, false)?;
        let days_of_month = parse_cron_field(fields[2], 1, 31, false)?;
        let months = parse_cron_field(fields[3], 1, 12, false)?;
        let days_of_week = parse_cron_field(fields[4], 0, 7, true)?;

        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_is_wildcard: fields[2] == "*",
            dow_is_wildcard: fields[4] == "*",
        })
    }

    /// Computes the next local wall-clock occurrence strictly after `after_unix_secs`, returned as
    /// a UTC Unix timestamp.
    #[must_use]
    pub fn next_after(&self, after_unix_secs: i64) -> Option<i64> {
        let start_utc = after_unix_secs - after_unix_secs.rem_euclid(60) + 60;
        let max_minutes: i64 = 366 * 24 * 60;
        let mut ts = start_utc;
        for _ in 0..max_minutes {
            if let Some(dt) = Local.timestamp_opt(ts, 0).single() {
                let month = dt.month();
                let dom = dt.day();
                let dow = dt.weekday().num_days_from_sunday();
                let hour = dt.hour();
                let minute = dt.minute();

                if !self.months.contains(&month) {
                    // Advance by roughly a day when month doesn't match.
                    ts += 24 * 60 * 60;
                    ts -= ts.rem_euclid(60);
                    continue;
                }
                let day_of_month_ok = self.days_of_month.contains(&dom);
                let weekday_ok = self.days_of_week.contains(&dow);
                let day_matches = match (self.dom_is_wildcard, self.dow_is_wildcard) {
                    (true, true) => true,
                    (true, false) => weekday_ok,
                    (false, true) => day_of_month_ok,
                    (false, false) => day_of_month_ok || weekday_ok,
                };
                if !day_matches {
                    let secs_left_in_day =
                        i64::from((23 - hour) * 3600 + (60 - minute) * 60).max(60);
                    ts += secs_left_in_day;
                    continue;
                }
                if !self.hours.contains(&hour) {
                    let secs_left_in_hour = i64::from((60 - minute) * 60).max(60);
                    ts += secs_left_in_hour;
                    continue;
                }
                if self.minutes.contains(&minute) {
                    return Some(ts);
                }
            }
            ts += 60;
        }
        None
    }
}

fn parse_cron_field(
    field: &str,
    min: u32,
    max: u32,
    wrap_sunday: bool,
) -> Result<Vec<u32>, String> {
    let mut values = Vec::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("empty segment in cron field `{field}`"));
        }
        let (range_part, step) = if let Some((lhs, rhs)) = part.split_once('/') {
            let s: u32 = rhs
                .parse()
                .map_err(|_| format!("invalid step `{rhs}` in `{field}`"))?;
            if s == 0 {
                return Err(format!("step cannot be zero in `{field}`"));
            }
            (lhs, s)
        } else {
            (part, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, if wrap_sunday { 6 } else { max })
        } else if let Some((a, b)) = range_part.split_once('-') {
            let lo: u32 = a
                .parse()
                .map_err(|_| format!("invalid range start `{a}` in `{field}`"))?;
            let hi: u32 = b
                .parse()
                .map_err(|_| format!("invalid range end `{b}` in `{field}`"))?;
            if lo < min || hi > max || lo > hi {
                return Err(format!(
                    "range `{range_part}` out of bounds ({min}..={max}) in `{field}`"
                ));
            }
            (lo, hi)
        } else {
            let single: u32 = range_part
                .parse()
                .map_err(|_| format!("invalid value `{range_part}` in `{field}`"))?;
            if single < min || single > max {
                return Err(format!(
                    "value `{single}` out of bounds ({min}..={max}) in `{field}`"
                ));
            }
            if part.contains('/') {
                (single, if wrap_sunday { 6 } else { max })
            } else {
                (single, single)
            }
        };

        let mut v = start;
        while v <= end {
            let normalized = if wrap_sunday && v == 7 { 0 } else { v };
            if !values.contains(&normalized) {
                values.push(normalized);
            }
            match v.checked_add(step) {
                Some(next) => v = next,
                None => break,
            }
        }
    }
    values.sort_unstable();
    if values.is_empty() {
        return Err(format!("cron field `{field}` matched no values"));
    }
    Ok(values)
}

/// Validates a cron expression and returns the next local run timestamp (UTC Unix seconds).
pub fn compute_next_run(expr: &str, now_unix: i64) -> Result<i64, String> {
    let parsed = CronSchedule::parse(expr)?;
    parsed
        .next_after(now_unix)
        .ok_or_else(|| format!("cron expression `{expr}` has no upcoming run within 1 year"))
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
        {
            let mut running = self
                .running_ids
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !running.insert(task.id.clone()) {
                return Err("schedule is already running".to_owned());
            }
        }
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
            handle.execute_task(db, task, run_seq).await;
        });
        Ok(())
    }

    async fn execute_task(&self, db: ServerDb, task: ScheduledTask, run_seq: u64) {
        let task_id = task.id.clone();
        let agent_label = task
            .agent_id
            .clone()
            .unwrap_or_else(|| "default".to_owned());
        info!(task_id = %task_id, name = %task.name, agent = %agent_label, "Executing scheduled prompt");

        let agent = match task.agent_id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => self.registry.get_or_spawn(id),
            _ => Some(self.registry.default_agent()),
        };

        let outcome = if let Some(agent_handle) = agent {
            run_acp_prompt(&agent_handle, &task, run_seq).await
        } else {
            Err(format!("unknown ACP agent `{agent_label}`"))
        };

        let next_run = if task.enabled {
            compute_next_run(&task.cron_expr, unix_now()).ok()
        } else {
            None
        };

        match outcome {
            Ok((session_id, reply_preview)) => {
                let clean_snippet = clean_preview_snippet(&reply_preview);
                let _ = db
                    .upsert_meta(&session_id, None, None, Some(&task.name), Some(&task.cwd))
                    .await;
                let _ = db
                    .record_schedule_result(
                        &task_id,
                        "ok",
                        None,
                        Some(&session_id),
                        Some(&clean_snippet),
                        next_run,
                    )
                    .await;
                let notify = json!({
                    "jsonrpc": "2.0",
                    "method": "redstart/phone_action",
                    "params": {
                        "action": "notify",
                        "title": task.name,
                        "body": clean_snippet,
                        "sessionId": session_id,
                        "scheduleId": task_id,
                    }
                });
                let _ = self.phone_action_tx.send(notify.to_string());
                info!(task_id = %task_id, session_id = %session_id, "Scheduled prompt completed");
            }
            Err(err) => {
                warn!(task_id = %task_id, error = %err, "Scheduled prompt failed");
                let _ = db
                    .record_schedule_result(&task_id, "error", Some(&err), None, None, next_run)
                    .await;
                let notify = json!({
                    "jsonrpc": "2.0",
                    "method": "redstart/phone_action",
                    "params": {
                        "action": "notify",
                        "title": format!("{} (failed)", task.name),
                        "body": err,
                        "scheduleId": task_id,
                    }
                });
                let _ = self.phone_action_tx.send(notify.to_string());
            }
        }

        let mut running = self
            .running_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.remove(&task_id);
    }
}

pub(crate) async fn prepare_agent_session(
    agent: &AgentHandle,
    existing_session_id: Option<&str>,
    cwd: &str,
    prefix: &str,
) -> Result<(String, broadcast::Receiver<crate::agent::OutboundFrame>), String> {
    let mut rx = agent.subscribe();

    // 1. Ensure ACP initialize has completed (reuses cached response if already initialized).
    let init_id = format!("{prefix}-init");
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": init_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "redstart-server", "version": env!("CARGO_PKG_VERSION") }
        }
    })
    .to_string();
    if agent.try_handle_initialize(&init_req).is_none() {
        agent
            .send_line(init_req)
            .await
            .map_err(|err| format!("failed sending initialize: {err}"))?;
        let _ = wait_for_rpc_response(&mut rx, &init_id, None, RPC_SETUP_TIMEOUT).await?;
    }

    // 2. Reuse previous session if requested, otherwise open a fresh session.
    let mut session_id = None;
    if let Some(prev_sid) = existing_session_id.filter(|s| !s.is_empty()) {
        let load_id = format!("{prefix}-load");
        let load_req = json!({
            "jsonrpc": "2.0",
            "id": load_id,
            "method": "session/load",
            "params": {
                "sessionId": prev_sid,
                "cwd": cwd,
                "mcpServers": []
            }
        })
        .to_string();
        let loaded_ok = agent.try_handle_active_session_load(&load_req).is_some()
            || (agent.send_line(load_req).await.is_ok()
                && wait_for_rpc_response(&mut rx, &load_id, None, RPC_SETUP_TIMEOUT)
                    .await
                    .is_ok());
        if loaded_ok {
            session_id = Some(prev_sid.to_owned());
        }
    }

    let session_id = if let Some(sid) = session_id {
        sid
    } else {
        let new_id = format!("{prefix}-new");
        let new_req = json!({
            "jsonrpc": "2.0",
            "id": new_id,
            "method": "session/new",
            "params": {
                "cwd": cwd,
                "mcpServers": []
            }
        })
        .to_string();
        agent
            .send_line(new_req)
            .await
            .map_err(|err| format!("failed sending session/new: {err}"))?;
        let session_reply =
            wait_for_rpc_response(&mut rx, &new_id, None, RPC_SETUP_TIMEOUT).await?;
        session_reply
            .get("sessionId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "session/new response missing sessionId".to_owned())?
    };

    Ok((session_id, rx))
}

pub(crate) async fn send_and_collect_prompt(
    agent: &AgentHandle,
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    session_id: &str,
    prompt: &str,
    prefix: &str,
    timeout: Duration,
) -> Result<String, String> {
    let prompt_id = format!("{prefix}-prompt");
    let prompt_req = json!({
        "jsonrpc": "2.0",
        "id": prompt_id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": prompt }]
        }
    })
    .to_string();
    agent
        .send_line(prompt_req)
        .await
        .map_err(|err| format!("failed sending session/prompt: {err}"))?;

    let mut reply_buf = String::new();
    let _ =
        wait_for_rpc_response(rx, &prompt_id, Some((session_id, &mut reply_buf)), timeout).await?;
    Ok(reply_buf)
}

async fn run_acp_prompt(
    agent: &AgentHandle,
    task: &ScheduledTask,
    run_seq: u64,
) -> Result<(String, String), String> {
    let prefix = format!("sched-{run_seq}");
    let existing = if task.reuse_session {
        task.last_session_id.as_deref()
    } else {
        None
    };
    let (session_id, mut rx) = prepare_agent_session(agent, existing, &task.cwd, &prefix).await?;
    let reply_buf = send_and_collect_prompt(
        agent,
        &mut rx,
        &session_id,
        &task.prompt,
        &prefix,
        PROMPT_EXEC_TIMEOUT,
    )
    .await?;
    Ok((session_id, reply_buf))
}

async fn wait_for_rpc_response(
    rx: &mut broadcast::Receiver<crate::agent::OutboundFrame>,
    expected_id: &str,
    mut capture_text: Option<(&str, &mut String)>,
    timeout: Duration,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for `{expected_id}` response"));
        }
        let frame = match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(f)) => f,
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return Err("agent stream closed before response".to_owned());
            }
            Err(_) => return Err(format!("timed out waiting for `{expected_id}` response")),
        };

        let Ok(val) = serde_json::from_str::<Value>(&frame.line) else {
            continue;
        };

        if let Some((target_sid, buf)) = capture_text.as_mut()
            && buf.len() < MAX_REPLY_PREVIEW_CHARS
            && let Some((sid, delta)) = redstart_protocol::parse_session_text_delta(&val)
            && sid == *target_sid
        {
            buf.push_str(&delta);
        }

        if val.get("id").and_then(Value::as_str) == Some(expected_id) {
            if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
                let msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .map_or_else(|| err.to_string(), ToOwned::to_owned);
                return Err(msg);
            }
            return Ok(val.get("result").cloned().unwrap_or(Value::Null));
        }
    }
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

    #[test]
    fn parses_standard_cron_expressions_and_aliases() {
        let hourly = CronSchedule::parse("@hourly").expect("@hourly");
        assert_eq!(hourly.minutes, vec![0]);
        assert_eq!(hourly.hours.len(), 24);

        let weekdays = CronSchedule::parse("30 8 * * 1-5").expect("weekdays");
        assert_eq!(weekdays.minutes, vec![30]);
        assert_eq!(weekdays.hours, vec![8]);
        assert_eq!(weekdays.days_of_week, vec![1, 2, 3, 4, 5]);

        let stepped = CronSchedule::parse("*/15 * * * 0,7").expect("stepped + sunday 7");
        assert_eq!(stepped.minutes, vec![0, 15, 30, 45]);
        assert_eq!(stepped.days_of_week, vec![0]);

        assert!(CronSchedule::parse("invalid").is_err());
        assert!(CronSchedule::parse("60 * * * *").is_err());
        assert!(CronSchedule::parse("*/0 * * * *").is_err());
    }

    #[test]
    fn computes_upcoming_local_run_timestamp() {
        let now = unix_now();
        let next = compute_next_run("*/5 * * * *", now).expect("next run");
        assert!(next > now);
        assert!(next <= now + 6 * 60);
        assert_eq!(next.rem_euclid(60), 0);
    }
}
