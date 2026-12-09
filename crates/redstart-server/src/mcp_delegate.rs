use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::warn;

use crate::agent::AgentHandle;
use crate::mcp::{McpContext, broadcast_client_refresh, truncate_mcp_text};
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
        (registry.list_agents().default, registry.default_agent())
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
    execute_delegate_prompt(args, cwd, ctx, true).await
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
mod tests {
    use super::*;
    use crate::agent::AgentHandle;
    use crate::registry::AgentRegistry;
    use tokio::sync::broadcast;

    #[cfg(unix)]
    fn test_registry_with_script(script: &str) -> AgentRegistry {
        let handle = AgentHandle::spawn(
            "sh".to_owned(),
            vec!["-c".to_owned(), script.to_owned()],
            None,
        );
        AgentRegistry::single("mock", "Mock", handle)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delegate_prompt_rejects_active_session_and_wait_false_commits_prompt_first() {
        let script = r#"while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"protocolVersion":1}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":"%s","result":{"sessionId":"sess-bg-1"}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      sleep 0.25
      printf '{"jsonrpc":"2.0","id":"%s","result":{"stopReason":"end_turn"}}\n' "$id"
      ;;
  esac
done"#;
        let registry = test_registry_with_script(script);
        let (tx, _rx) = broadcast::channel(8);
        let cwd = std::env::temp_dir();
        let ctx = McpContext {
            default_cwd: &cwd,
            running_agents: vec!["Mock".to_owned()],
            phone_action_tx: &tx,
            db: None,
            scheduler: None,
            registry: Some(&registry),
            host_metrics: None,
            fleet_hop: 0,
            pending_ops: None,
            waits: None,
            correlation: None,
        };

        // Start async delegated turn: prompt must already be in flight on return.
        let started_json = handle_delegate_prompt(
            &json!({"agent_id": "mock", "prompt": "do work", "wait": false}),
            &cwd,
            &ctx,
        )
        .await
        .expect("async delegate start");
        let parsed: Value = serde_json::from_str(&started_json).expect("json");
        assert_eq!(parsed["status"], "started");
        let sid = parsed["session_id"].as_str().expect("sid");
        assert!(
            registry.default_agent().has_active_turn(sid),
            "wait=false must have active turn recorded before returning started"
        );

        // Delegating to that same active session must be rejected immediately (no deadlock!).
        let err = handle_delegate_prompt(
            &json!({"agent_id": "mock", "session_id": sid, "prompt": "re-enter", "wait": true}),
            &cwd,
            &ctx,
        )
        .await
        .expect_err("must reject busy session");
        assert!(err.contains("busy"), "got: {err}");

        // Wait for background turn to finish cleanly before shutting down.
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(!registry.default_agent().has_active_turn(sid));
        registry.shutdown_all();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delegate_prompt_rejects_when_sync_semaphore_is_saturated() {
        let script = "cat >/dev/null";
        let registry = test_registry_with_script(script);
        let (tx, _rx) = broadcast::channel(8);
        let cwd = std::env::temp_dir();
        let ctx = McpContext {
            default_cwd: &cwd,
            running_agents: vec!["Mock".to_owned()],
            phone_action_tx: &tx,
            db: None,
            scheduler: None,
            registry: Some(&registry),
            host_metrics: None,
            fleet_hop: 0,
            pending_ops: None,
            waits: None,
            correlation: None,
        };

        let mut held = Vec::new();
        while let Ok(p) = Arc::clone(&SYNC_DELEGATE_SEMAPHORE).try_acquire_owned() {
            held.push(p);
        }
        let err = handle_delegate_prompt(
            &json!({"agent_id": "mock", "prompt": "blocked", "wait": true}),
            &cwd,
            &ctx,
        )
        .await
        .expect_err("must reject when sync semaphore saturated");
        assert!(err.contains("too many concurrent synchronous delegated prompts"));
        drop(held);
        registry.shutdown_all();
    }
}
