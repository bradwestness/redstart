use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::warn;

use crate::agent::AgentHandle;
use crate::mcp::{McpContext, broadcast_client_refresh, truncate_mcp_text};
use crate::run_coord::StartDurableRunRequest;
use crate::run_dag::{DagChildLaunchSpec, DagFanoutRequest, fanout_durable_dag};
use crate::run_types::{
    DagJoinPolicy, MAX_DAG_AGENT_ID_BYTES, MAX_DAG_BLACKBOARD_KEY_BYTES, sanitize_dag_label,
};
use crate::run_waits_mcp::resolve_target_running_run;
use crate::scheduler_rpc::{SessionLoadPolicy, prepare_agent_session, start_agent_prompt};

const MAX_CONCURRENT_DELEGATIONS: usize = 12;
const MAX_CONCURRENT_SYNC_DELEGATIONS: usize = 4;
const MAX_DELEGATE_REPLY_CHARS: usize = 16_000;

static DELEGATE_SEQ: AtomicU64 = AtomicU64::new(1);
static DELEGATE_SEMAPHORE: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_DELEGATIONS)));
static SYNC_DELEGATE_SEMAPHORE: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_SYNC_DELEGATIONS)));

struct DelegateRequest<'a> {
    prompt: String,
    agent_id: String,
    agent_handle: AgentHandle,
    existing_sid: Option<&'a str>,
    title: Option<String>,
    wait: bool,
    timeout: Duration,
}

struct DelegatePermits {
    _delegate: OwnedSemaphorePermit,
    _sync: Option<OwnedSemaphorePermit>,
    _prompt: OwnedSemaphorePermit,
}

fn parse_delegate_request<'a>(
    args: &'a Value,
    ctx: &McpContext<'_>,
) -> Result<DelegateRequest<'a>, String> {
    let registry = ctx
        .registry
        .ok_or_else(|| "agent registry unavailable for delegate_prompt".to_owned())?;
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `prompt` argument".to_owned())?
        .to_owned();
    let requested_agent = args
        .get("agent_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (agent_id, agent_handle) = if let Some(aid) = requested_agent {
        let handle = registry.get_or_spawn(aid).ok_or_else(|| {
            format!("unknown ACP agent `{aid}` (call `list_agents` to see available agents)")
        })?;
        (aid.to_owned(), handle)
    } else {
        let handle = registry
            .try_default_agent()
            .ok_or_else(|| "default ACP agent is unavailable".to_owned())?;
        (registry.list_agents().default, handle)
    };
    let existing_sid = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_mcp_text(s, 120));
    let wait = args.get("wait").and_then(Value::as_bool).unwrap_or(true);
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(180)
        .clamp(10, 600);
    Ok(DelegateRequest {
        prompt,
        agent_id,
        agent_handle,
        existing_sid,
        title,
        wait,
        timeout: Duration::from_secs(timeout_secs),
    })
}

/// Acquires one synchronous delegation slot (used to bound recursive sync fan-out in `delegate_prompt`
/// and `ask_council` without letting a 5-6 member council self-exhaust its own permits).
pub(crate) fn acquire_sync_delegate_permit() -> Result<OwnedSemaphorePermit, String> {
    Arc::clone(&SYNC_DELEGATE_SEMAPHORE)
        .try_acquire_owned()
        .map_err(|_| {
            format!(
                "too many concurrent synchronous delegated prompts (limit {MAX_CONCURRENT_SYNC_DELEGATIONS}); use wait=false or retry shortly"
            )
        })
}

fn acquire_delegate_permits(
    agent_id: &str,
    agent_handle: &AgentHandle,
    wait: bool,
    acquire_sync_permit: bool,
) -> Result<DelegatePermits, String> {
    let delegate = Arc::clone(&DELEGATE_SEMAPHORE)
        .try_acquire_owned()
        .map_err(|_| {
            format!(
                "too many concurrent delegated prompts (limit {MAX_CONCURRENT_DELEGATIONS}); retry shortly"
            )
        })?;
    let sync = if wait && acquire_sync_permit {
        Some(acquire_sync_delegate_permit()?)
    } else {
        None
    };
    let prompt = agent_handle
        .try_acquire_client_prompt_permit()
        .ok_or_else(|| {
            format!("agent `{agent_id}` is at maximum concurrent prompt capacity; retry shortly")
        })?;
    Ok(DelegatePermits {
        _delegate: delegate,
        _sync: sync,
        _prompt: prompt,
    })
}

/// Handles the MCP `delegate_prompt` tool with concurrency bounds, sync recursion bounds,
/// active-session deadlock rejection, and lossless prompt execution.
pub(crate) async fn handle_delegate_prompt(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    if args
        .get("durable")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return execute_durable_delegate_prompt(args, cwd, ctx).await;
    }
    execute_delegate_prompt(args, cwd, ctx, true).await
}

fn opt_str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

async fn execute_durable_delegate_prompt(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let host = opt_str_arg(args, "host");
    let wait_for_child = args
        .get("wait_for_child")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !wait_for_child
        && let Some(target_host) = host.as_deref()
        && !crate::mcp_fleet::is_local_host_target(target_host)
    {
        return crate::mcp_fleet::forward_tool_to_host_name(
            target_host,
            "delegate_prompt",
            args,
            ctx,
        )
        .await;
    }
    let waits = ctx.waits.ok_or_else(|| {
        "durable run coordinator unavailable for durable delegate_prompt".to_owned()
    })?;
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for durable delegate_prompt".to_owned())?;
    let prompt = opt_str_arg(args, "prompt")
        .ok_or_else(|| "missing required `prompt` argument".to_owned())?;
    let agent_id = opt_str_arg(args, "agent_id")
        .map(|s| sanitize_dag_label(&s, MAX_DAG_AGENT_ID_BYTES).to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| waits.runs().registry.default_id().to_owned());
    let title = opt_str_arg(args, "title").map(|s| truncate_mcp_text(&s, 120));
    let isolate_worktree = args
        .get("isolate_worktree")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let branch = opt_str_arg(args, "branch");
    let base_ref = opt_str_arg(args, "base_ref");
    let blackboard_prefix = opt_str_arg(args, "blackboard_prefix");
    let blackboard_key = opt_str_arg(args, "blackboard_key")
        .map(|s| sanitize_dag_label(&s, MAX_DAG_BLACKBOARD_KEY_BYTES))
        .filter(|s| !s.is_empty());

    if !wait_for_child {
        let start_req = StartDurableRunRequest {
            prompt,
            agent_id: Some(agent_id),
            cwd: Some(cwd.to_string_lossy().into_owned()),
            title,
            recovery_policy: None,
            isolate_worktree,
            branch,
            base_ref,
        };
        let run = waits
            .runs()
            .start_background_run(&start_req, cwd)
            .await
            .map_err(|e| format!("{e:?}"))?;
        return serde_json::to_string_pretty(&json!({
            "status": "started",
            "durable": true,
            "run_id": run.run_id,
            "agent_id": run.agent_id,
            "cwd": run.cwd,
            "worktree_path": run.worktree_path
        }))
        .map_err(|e| e.to_string());
    }

    let parent_run = resolve_target_running_run(args, cwd, ctx).await?;
    fanout_durable_dag(
        waits,
        db,
        ctx.mesh,
        &parent_run,
        DagFanoutRequest {
            join_policy: DagJoinPolicy::All,
            quorum_count: None,
            blackboard_prefix,
            cwd: cwd.to_path_buf(),
            fleet_hop: ctx.fleet_hop,
            children: vec![DagChildLaunchSpec {
                agent_id,
                host,
                role: None,
                prompt,
                title,
                cwd: None,
                isolate_worktree,
                branch,
                base_ref,
                blackboard_key,
            }],
        },
    )
    .await
}

/// Handles a single local `ask_council` member prompt where the parent council call already holds
/// one shared synchronous delegation permit.
pub(crate) async fn handle_council_delegate_prompt(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    execute_delegate_prompt(args, cwd, ctx, false).await
}

async fn execute_delegate_prompt(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
    acquire_sync_permit: bool,
) -> Result<String, String> {
    let req = parse_delegate_request(args, ctx)?;
    let permits = acquire_delegate_permits(
        &req.agent_id,
        &req.agent_handle,
        req.wait,
        acquire_sync_permit,
    )?;

    let seq = DELEGATE_SEQ.fetch_add(1, Ordering::Relaxed);
    let prefix = format!("delegate-{seq}");
    let cwd_str = cwd.to_string_lossy().into_owned();
    let prepared = prepare_agent_session(
        &req.agent_handle,
        req.existing_sid,
        &cwd_str,
        &prefix,
        SessionLoadPolicy::RequireExisting,
    )
    .await?;
    let session_id = prepared.session_id.clone();

    if let Some(db) = ctx.db
        && (req.existing_sid.is_none() || req.title.is_some())
    {
        let _ = db
            .upsert_meta(
                &session_id,
                None,
                None,
                req.title.as_deref(),
                Some(&cwd_str),
            )
            .await;
    }

    // Commit `session/prompt` to stdin BEFORE returning `"status": "started"` on `wait=false` so
    // immediate follow-up `list_agents` / `read_session_history` calls observe the live turn.
    let started = start_agent_prompt(&req.agent_handle, prepared, &req.prompt, &prefix).await?;
    broadcast_client_refresh(ctx.phone_action_tx, "refresh_sessions");

    if !req.wait {
        let bg_sid = session_id.clone();
        let bg_agent_id = req.agent_id.clone();
        let bg_tx = ctx.phone_action_tx.clone();
        tokio::spawn(async move {
            let _permits = permits;
            match started.collect(req.timeout, MAX_DELEGATE_REPLY_CHARS).await {
                Ok(_) => broadcast_client_refresh(&bg_tx, "refresh_sessions"),
                Err(err) => {
                    warn!(agent = %bg_agent_id, session_id = %bg_sid, error = %err, "Async delegated prompt failed");
                }
            }
        });
        return serde_json::to_string_pretty(&json!({
            "status": "started",
            "agent_id": req.agent_id,
            "session_id": session_id,
            "cwd": cwd_str
        }))
        .map_err(|e| e.to_string());
    }

    let reply = started
        .collect(req.timeout, MAX_DELEGATE_REPLY_CHARS)
        .await?;
    drop(permits);

    broadcast_client_refresh(ctx.phone_action_tx, "refresh_sessions");
    serde_json::to_string_pretty(&json!({
        "status": "completed",
        "agent_id": req.agent_id,
        "session_id": session_id,
        "cwd": cwd_str,
        "reply": truncate_mcp_text(&reply, MAX_DELEGATE_REPLY_CHARS)
    }))
    .map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "mcp_delegate_tests.rs"]
mod tests;
