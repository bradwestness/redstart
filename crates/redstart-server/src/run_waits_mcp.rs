//! Non-blocking park-and-yield MCP tools (`wait_for_human`, `sleep_run`, `wait_for_event`)
//! with per-session `/mcp/ctx/<token>` correlation and explicit `run_id` / `session_id` fallbacks.

use std::path::Path;

use serde_json::{Value, json};

use crate::db_attention::now_epoch_millis;
use crate::git_worktree_parse::resolve_path_best_effort;
use crate::mcp::McpContext;
use crate::run_store::{get_active_run_for_session, get_agent_run, list_agent_runs};
use crate::run_types::{AgentRunRecord, RunStatus};
use crate::run_waits_types::{
    DEFAULT_HUMAN_WAIT_TIMEOUT_SECS, HumanWaitInputKind, MAX_SLEEP_SECS, MIN_SLEEP_SECS,
    NewDurableWait, WaitKind, validate_event_topic,
};

const YIELD_INSTRUCTION: &str = "Your durable run is now parked in SQLite. Stop your current turn immediately without invoking additional tools; Redstart will automatically wake and resume this session (rehydrating context if hibernated) once the wait resolves.";

/// JSON Schema definitions for Phase 2 park-and-yield MCP tools.
#[must_use]
pub fn durable_wait_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "wait_for_human",
            "description": "Durably parks the current run to wait indefinitely (surviving restarts/reboots) for a human approval, choice, or text reply in the Needs Attention Inbox and push notification, without holding a blocking tool call open. Immediately stop your turn after calling this.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short summary shown in the Needs Attention Inbox and push notification." },
                    "prompt": { "type": "string", "description": "Full question or approval details for the human." },
                    "input_kind": { "type": "string", "enum": ["confirm", "text", "choice"], "description": "Response mode: 'confirm' (Approve/Decline, default), 'text' (freeform reply), or 'choice' (select from `options`)." },
                    "options": { "type": "array", "items": { "type": "string" }, "description": "Choice buttons when input_kind is 'choice' (max 12)." },
                    "timeout_secs": { "type": "integer", "description": "Optional timeout in seconds (default 86400 / 24h; max 2592000 / 30 days; omit or set 0 for indefinite wait)." },
                    "resume_hint": { "type": "string", "description": "Short note reminding yourself what to do when the human responds." },
                    "run_id": { "type": "string", "description": "Optional explicit durable run_id fallback when calling from a pooled global MCP connection." },
                    "session_id": { "type": "string", "description": "Optional explicit ACP session_id fallback." }
                },
                "required": ["title", "prompt"]
            }
        }),
        json!({
            "name": "sleep_run",
            "description": "Durably parks the current run for a long-horizon sleep (seconds to 30 days) backed by SQLite so it survives server restarts and lets Redstart hibernate idle session RAM. Immediately stop your turn after calling this.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "duration_secs": { "type": "integer", "description": "How many seconds to sleep (5..=2592000). Mutually exclusive with wake_at_epoch_secs." },
                    "wake_at_epoch_secs": { "type": "integer", "description": "Unix epoch seconds at which to wake (5s..=30d from now)." },
                    "reason": { "type": "string", "description": "Short reason shown in the Needs Attention Inbox while sleeping." },
                    "resume_hint": { "type": "string", "description": "Short note reminding yourself what to check when waking up." },
                    "run_id": { "type": "string", "description": "Optional explicit durable run_id fallback." },
                    "session_id": { "type": "string", "description": "Optional explicit ACP session_id fallback." }
                }
            }
        }),
        json!({
            "name": "wait_for_event",
            "description": "Durably parks the current run until a tailnet-authenticated webhook posts to `/api/runs/events/{topic}` or a `watch_threshold` alert fires (`watch/<watch_id>` or `watch/<metric>`). Survives restarts and allows session hibernation. Immediately stop your turn after calling this.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": { "type": "string", "description": "Event topic name (e.g. 'ci/pr-42', 'deploy/prod', 'watch/gpu_temp_c')." },
                    "reason": { "type": "string", "description": "Short human-readable description shown while waiting." },
                    "timeout_secs": { "type": "integer", "description": "Optional maximum wait time in seconds (max 30 days; omit for indefinite wait)." },
                    "resume_hint": { "type": "string", "description": "Short note reminding yourself what to do once the event arrives." },
                    "run_id": { "type": "string", "description": "Optional explicit durable run_id fallback." },
                    "session_id": { "type": "string", "description": "Optional explicit ACP session_id fallback." }
                },
                "required": ["topic"]
            }
        }),
    ]
}

/// Dispatches Phase 2 durable awakeable MCP tools (`wait_for_human`, `sleep_run`, `wait_for_event`).
pub async fn try_call_durable_wait_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    match name {
        "wait_for_human" => Some(handle_wait_for_human(args, cwd, ctx).await),
        "sleep_run" => Some(handle_sleep_run(args, cwd, ctx).await),
        "wait_for_event" => Some(handle_wait_for_event(args, cwd, ctx).await),
        _ => None,
    }
}

pub(crate) async fn resolve_target_running_run(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<AgentRunRecord, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for durable wait".to_owned())?;

    // 1. Authoritative per-session correlation token from `/mcp/ctx/<token>` (always fails closed).
    if let Some(ref corr) = ctx.correlation {
        if !corr.run_id.is_empty() {
            let run = get_agent_run(db.pool(), &corr.run_id)
                .await
                .map_err(|e| format!("failed reading correlated run: {e}"))?
                .ok_or_else(|| format!("correlated run `{}` not found", corr.run_id))?;
            if run.status != RunStatus::Running {
                return Err(format!(
                    "correlated run `{}` is `{}` (expected running)",
                    run.run_id,
                    run.status.as_str()
                ));
            }
            return Ok(run);
        }
        if !corr.session_id.is_empty() {
            return get_active_run_for_session(db.pool(), &corr.session_id)
                .await
                .map_err(|e| format!("failed reading correlated session run: {e}"))?
                .ok_or_else(|| {
                    format!(
                        "no running durable run found for correlated session `{}`",
                        corr.session_id
                    )
                });
        }
        return Err("correlated MCP token is not bound to an active run or session".to_owned());
    }

    // 2. Explicit `run_id` argument fallback (for CLIs pooling a shared `/mcp` connection).
    if let Some(rid) = args
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let run = get_agent_run(db.pool(), rid)
            .await
            .map_err(|e| format!("invalid run_id: {e}"))?
            .ok_or_else(|| format!("durable run `{rid}` not found"))?;
        if run.status != RunStatus::Running {
            return Err(format!(
                "durable run `{rid}` is `{}` (expected running)",
                run.status.as_str()
            ));
        }
        return Ok(run);
    }

    // 3. Explicit `session_id` argument fallback.
    if let Some(sid) = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return get_active_run_for_session(db.pool(), sid)
            .await
            .map_err(|e| format!("failed looking up session run: {e}"))?
            .ok_or_else(|| format!("no running durable run found for session `{sid}`"));
    }

    // 4. Safe unambiguous workspace-scoped single-active-run fallback (never guesses across workspaces).
    let active = list_agent_runs(db.pool(), Some(RunStatus::Running), None, 16)
        .await
        .map_err(|e| format!("failed listing active runs: {e}"))?;
    let canon_cwd = resolve_path_best_effort(cwd);
    let matching: Vec<AgentRunRecord> = active
        .into_iter()
        .filter(|r| resolve_path_best_effort(Path::new(&r.cwd)) == canon_cwd)
        .collect();
    if matching.len() == 1 {
        return Ok(matching.into_iter().next().expect("checked len == 1"));
    }
    Err(
        "cannot unambiguously identify the active durable run (multiple or zero active runs in workspace); pass `run_id` or `session_id`, or connect via `/mcp/ctx/<token>`"
            .to_owned(),
    )
}

async fn handle_wait_for_human(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let waits = ctx
        .waits
        .ok_or_else(|| "durable wait coordinator unavailable".to_owned())?;
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `title` argument".to_owned())?;
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `prompt` argument".to_owned())?;
    let input_kind = match args.get("input_kind").and_then(Value::as_str) {
        Some(raw) if !raw.trim().is_empty() => {
            HumanWaitInputKind::parse(raw).map_err(|e| e.to_string())?
        }
        _ => HumanWaitInputKind::Confirm,
    };
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        });
    if input_kind == HumanWaitInputKind::Choice && options.is_empty() {
        return Err("`input_kind: 'choice'` requires at least one entry in `options`".to_owned());
    }
    let wake_at_ms = parse_optional_timeout_ms(args, Some(DEFAULT_HUMAN_WAIT_TIMEOUT_SECS))?;
    let resume_hint = args
        .get("resume_hint")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let run = resolve_target_running_run(args, cwd, ctx).await?;
    let (wait, _) = waits
        .park_run(
            &run.run_id,
            Some(run.attempt_count),
            NewDurableWait {
                kind: WaitKind::Human,
                title: title.to_owned(),
                prompt: prompt.to_owned(),
                input_kind: Some(input_kind),
                options,
                topic: None,
                resume_hint,
                wake_at_ms,
            },
        )
        .await
        .map_err(|e| format!("{e:?}"))?;

    serde_json::to_string_pretty(&json!({
        "status": "parked",
        "wait_id": wait.wait_id,
        "run_id": wait.run_id,
        "kind": "human",
        "wake_at_ms": wait.wake_at_ms,
        "instruction": YIELD_INSTRUCTION
    }))
    .map_err(|e| e.to_string())
}

async fn handle_sleep_run(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let waits = ctx
        .waits
        .ok_or_else(|| "durable wait coordinator unavailable".to_owned())?;
    let now_ms = now_epoch_millis();
    let wake_at_ms = if let Some(dur) = args.get("duration_secs").and_then(Value::as_u64) {
        if !(MIN_SLEEP_SECS..=MAX_SLEEP_SECS).contains(&dur) {
            return Err(format!(
                "`duration_secs` must be between {MIN_SLEEP_SECS} and {MAX_SLEEP_SECS}"
            ));
        }
        now_ms.saturating_add(i64::try_from(dur).unwrap_or(0).saturating_mul(1000))
    } else if let Some(target_secs) = args.get("wake_at_epoch_secs").and_then(Value::as_i64) {
        let target_ms = target_secs.saturating_mul(1000);
        let delta_secs = target_ms.saturating_sub(now_ms) / 1000;
        let min_s = i64::try_from(MIN_SLEEP_SECS).unwrap_or(5);
        let max_s = i64::try_from(MAX_SLEEP_SECS).unwrap_or(2_592_000);
        if delta_secs < min_s || delta_secs > max_s {
            return Err(format!(
                "`wake_at_epoch_secs` must be {MIN_SLEEP_SECS}..={MAX_SLEEP_SECS} seconds in the future"
            ));
        }
        target_ms
    } else {
        return Err("missing required `duration_secs` or `wake_at_epoch_secs` argument".to_owned());
    };

    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Sleeping until scheduled wake time");
    let resume_hint = args
        .get("resume_hint")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let run = resolve_target_running_run(args, cwd, ctx).await?;
    let (wait, _) = waits
        .park_run(
            &run.run_id,
            Some(run.attempt_count),
            NewDurableWait {
                kind: WaitKind::Timer,
                title: reason.to_owned(),
                prompt: reason.to_owned(),
                input_kind: None,
                options: Vec::new(),
                topic: None,
                resume_hint,
                wake_at_ms: Some(wake_at_ms),
            },
        )
        .await
        .map_err(|e| format!("{e:?}"))?;

    serde_json::to_string_pretty(&json!({
        "status": "parked",
        "wait_id": wait.wait_id,
        "run_id": wait.run_id,
        "kind": "timer",
        "wake_at_ms": wake_at_ms,
        "instruction": YIELD_INSTRUCTION
    }))
    .map_err(|e| e.to_string())
}

async fn handle_wait_for_event(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let waits = ctx
        .waits
        .ok_or_else(|| "durable wait coordinator unavailable".to_owned())?;
    let raw_topic = args
        .get("topic")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `topic` argument".to_owned())?;
    let topic = validate_event_topic(raw_topic).map_err(|e| e.to_string())?;
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("Waiting for event `{topic}`"), ToOwned::to_owned);
    let wake_at_ms = parse_optional_timeout_ms(args, None)?;
    let resume_hint = args
        .get("resume_hint")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let run = resolve_target_running_run(args, cwd, ctx).await?;
    let (wait, _) = waits
        .park_run(
            &run.run_id,
            Some(run.attempt_count),
            NewDurableWait {
                kind: WaitKind::Event,
                title: reason.clone(),
                prompt: reason,
                input_kind: None,
                options: Vec::new(),
                topic: Some(topic.clone()),
                resume_hint,
                wake_at_ms,
            },
        )
        .await
        .map_err(|e| format!("{e:?}"))?;

    serde_json::to_string_pretty(&json!({
        "status": "parked",
        "wait_id": wait.wait_id,
        "run_id": wait.run_id,
        "kind": "event",
        "topic": topic,
        "webhook_path": format!("/api/runs/events/{topic}"),
        "wake_at_ms": wait.wake_at_ms,
        "instruction": YIELD_INSTRUCTION
    }))
    .map_err(|e| e.to_string())
}

fn parse_optional_timeout_ms(
    args: &Value,
    default_secs: Option<u64>,
) -> Result<Option<i64>, String> {
    let secs = match args.get("timeout_secs") {
        None | Some(Value::Null) => default_secs,
        Some(v) => {
            let parsed = v
                .as_u64()
                .ok_or_else(|| "`timeout_secs` must be a non-negative integer".to_owned())?;
            if parsed == 0 {
                None
            } else if !(MIN_SLEEP_SECS..=MAX_SLEEP_SECS).contains(&parsed) {
                return Err(format!(
                    "`timeout_secs` must be 0 (indefinite) or {MIN_SLEEP_SECS}..={MAX_SLEEP_SECS}"
                ));
            } else {
                Some(parsed)
            }
        }
    };
    Ok(secs.map(|s| {
        now_epoch_millis().saturating_add(i64::try_from(s).unwrap_or(0).saturating_mul(1000))
    }))
}
