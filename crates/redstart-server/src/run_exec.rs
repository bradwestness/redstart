//! Background execution, resume prompt synthesis, and workspace-overlap guards for durable runs.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::agent::AgentHandle;
use crate::db::ServerDb;
use crate::git_worktree_parse::resolve_path_best_effort;
use crate::indexer_state::broadcast_attention_changed;
use crate::mcp_context_tokens::McpCorrelationContext;
use crate::registry::AgentRegistry;
use crate::run_checkpoints::resolve_git_repo_root;
use crate::run_coord::DurableRunCoordinator;
use crate::run_rehydrate::build_wake_prompt;
use crate::run_store::{AgentRunRecord, RunStatus, finish_agent_run_for_attempt};
use crate::run_waits_types::DurableWaitRecord;
use crate::scheduler_rpc::{
    PromptCollectError, SessionLoadPolicy, prepare_agent_session, start_agent_prompt,
};

const RECOVERY_PROMPT_TIMEOUT: Duration = Duration::from_mins(20);
const AGENT_READY_TIMEOUT: Duration = Duration::from_secs(10);
const WAKE_YIELD_GRACE: Duration = Duration::from_secs(2);
const WAKE_POST_CANCEL_WAIT: Duration = Duration::from_secs(3);
const WAKE_EXTRA_IDLE_WAIT: Duration = Duration::from_secs(1);
static RECOVERY_SEQ: AtomicU64 = AtomicU64::new(1);

/// RAII guard preventing delayed `indexer::on_turn_finished` / `InboundCancel` events from a
/// yielding parked turn from prematurely finalizing a waking run owned by `execute_durable_run`.
pub(crate) struct ManagedWakeRunGuard {
    runs: Arc<Mutex<HashMap<String, usize>>>,
    run_id: String,
}

impl Drop for ManagedWakeRunGuard {
    fn drop(&mut self) {
        let mut guard = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = guard.get_mut(&self.run_id) {
            if *count <= 1 {
                guard.remove(&self.run_id);
            } else {
                *count -= 1;
            }
        }
    }
}

#[must_use]
pub(crate) fn begin_managed_wake(
    coord: &DurableRunCoordinator,
    run_id: &str,
) -> ManagedWakeRunGuard {
    let mut guard = coord
        .managed_wake_runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard.entry(run_id.to_owned()).or_insert(0) += 1;
    ManagedWakeRunGuard {
        runs: Arc::clone(&coord.managed_wake_runs),
        run_id: run_id.to_owned(),
    }
}

pub(crate) fn next_recovery_seq() -> u64 {
    RECOVERY_SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Builds a host-internal JSON-RPC ID prefix for durable background run execution that is
/// guaranteed to match `RESERVED_HOST_RPC_PREFIXES` (`rs-run-`).
#[must_use]
pub(crate) fn run_exec_rpc_prefix(run_id: &str, seq: u64) -> String {
    format!("rs-run-{run_id}-{seq}")
}

pub(crate) fn spawn_run_execution(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt: String,
) {
    tokio::spawn(async move {
        execute_durable_run(coord, db, run, RunPromptMode::Static(prompt)).await;
    });
}

pub(crate) fn spawn_woken_run_execution(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    wait: DurableWaitRecord,
    wake_guard: ManagedWakeRunGuard,
) {
    tokio::spawn(async move {
        let _wake_guard = wake_guard;
        execute_durable_run(coord, db, run, RunPromptMode::Wake(Box::new(wait))).await;
    });
}

enum RunPromptMode {
    Static(String),
    Wake(Box<DurableWaitRecord>),
}

async fn execute_durable_run(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt_mode: RunPromptMode,
) {
    let Some(agent) = coord.registry.get_or_spawn(&run.agent_id) else {
        let _ = finish_agent_run_for_attempt(
            db.pool(),
            &run.run_id,
            Some(run.attempt_count),
            RunStatus::Failed,
            &format!("Agent `{}` unavailable", run.agent_id),
        )
        .await;
        broadcast_attention_changed(
            &coord.phone_action_tx,
            Some(&run.agent_id),
            Some(&run.session_id),
        );
        return;
    };
    if !agent.wait_until_running(AGENT_READY_TIMEOUT).await {
        coord
            .on_run_interrupted(
                &db,
                &run.run_id,
                Some(run.attempt_count),
                "Agent process did not become ready",
                false,
            )
            .await;
        return;
    }
    let seq = next_recovery_seq();
    let prefix = run_exec_rpc_prefix(&run.run_id, seq);
    let is_wake = matches!(prompt_mode, RunPromptMode::Wake(_));
    let Some(prepared) = prepare_run_session(&coord, &db, &agent, &run, &prefix, is_wake).await
    else {
        return;
    };

    let loaded_existing = prepared.loaded_existing;
    let previous_sid = run.session_id.clone();
    let prompt = match prompt_mode {
        RunPromptMode::Static(p) => p,
        RunPromptMode::Wake(wait) => {
            build_wake_prompt(&db, &run, &previous_sid, &wait, loaded_existing).await
        }
    };

    match start_agent_prompt(&agent, prepared, &prompt, &prefix).await {
        Ok(started) => collect_and_finalize_run(&coord, &db, &run, started).await,
        Err(err) => {
            coord
                .on_run_interrupted(
                    &db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Failed dispatching prompt: {err}"),
                    false,
                )
                .await;
        }
    }
}

async fn prepare_run_session(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    agent: &AgentHandle,
    run: &AgentRunRecord,
    prefix: &str,
    is_wake: bool,
) -> Option<crate::scheduler_rpc::PreparedAgentSession> {
    let existing_sid = (!run.session_id.starts_with("pending-")).then_some(run.session_id.as_str());
    if is_wake && let Some(sid) = existing_sid {
        wait_for_parking_turn_idle(agent, sid).await;
    }
    let ctx_token = coord.ctx_tokens.issue(McpCorrelationContext {
        run_id: run.run_id.clone(),
        session_id: run.session_id.clone(),
        agent_id: run.agent_id.clone(),
        cwd: run.cwd.clone(),
    });
    let ctx_prefix_guard = agent.bind_rpc_prefix_ctx_token(prefix, &ctx_token);
    let prepared = match prepare_agent_session(
        agent,
        existing_sid,
        &run.cwd,
        prefix,
        SessionLoadPolicy::FallbackToNew,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            drop(ctx_prefix_guard);
            coord.ctx_tokens.revoke_token(&ctx_token);
            coord
                .on_run_interrupted(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Failed preparing session: {err}"),
                    false,
                )
                .await;
            return None;
        }
    };
    let token_used = ctx_prefix_guard.was_used();
    drop(ctx_prefix_guard);

    let actual_sid = prepared.session_id.clone();
    if token_used {
        coord.ctx_tokens.update_session_id(&run.run_id, &actual_sid);
    } else {
        coord.ctx_tokens.revoke_token(&ctx_token);
    }
    if actual_sid != run.session_id {
        let _ = sqlx::query(
            "UPDATE agent_runs SET session_id = ? WHERE run_id = ? AND status = 'running' AND attempt_count = ?",
        )
        .bind(&actual_sid)
        .bind(&run.run_id)
        .bind(run.attempt_count)
        .execute(db.pool())
        .await;
    }
    let _ = db
        .upsert_meta(
            &actual_sid,
            None,
            Some(false),
            run.title.as_deref(),
            Some(&run.cwd),
        )
        .await;
    Some(prepared)
}

fn is_session_busy_for_wake(agent: &AgentHandle, sid: &str) -> bool {
    agent.has_active_turn(sid)
        || agent.has_active_load(sid)
        || agent.interactive().has_open_background_tool(sid)
}

async fn wait_for_parking_turn_idle(agent: &AgentHandle, sid: &str) {
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow();
    // Preempt any stale post-park yield safeguard task for this session immediately.
    let (my_preempt_gen, mut preempt_rx) = agent.preempt_and_subscribe(sid);
    if !is_session_busy_for_wake(agent, sid) {
        return;
    }
    let _ = agent
        .wait_for_prompts_idle(
            sid,
            &mut gen_rx,
            start_gen,
            &mut preempt_rx,
            my_preempt_gen,
            WAKE_YIELD_GRACE,
        )
        .await;
    if agent.has_active_turn(sid) {
        let _ = agent.send_cancel_if_preempt_gen(sid, my_preempt_gen).await;
        let _ = agent
            .wait_for_prompts_idle(
                sid,
                &mut gen_rx,
                start_gen,
                &mut preempt_rx,
                my_preempt_gen,
                WAKE_POST_CANCEL_WAIT,
            )
            .await;
    }
    let extra_deadline = tokio::time::Instant::now() + WAKE_EXTRA_IDLE_WAIT;
    while is_session_busy_for_wake(agent, sid) && tokio::time::Instant::now() < extra_deadline {
        if *gen_rx.borrow() != start_gen || *preempt_rx.borrow() != my_preempt_gen {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn collect_and_finalize_run(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    run: &AgentRunRecord,
    started: crate::scheduler_rpc::StartedAgentPrompt,
) {
    match started
        .collect_detailed(RECOVERY_PROMPT_TIMEOUT, 2000)
        .await
    {
        Ok(collected) => {
            let is_cancelled = collected.stop_reason.as_deref().is_some_and(|r| {
                r.eq_ignore_ascii_case("cancelled") || r.eq_ignore_ascii_case("canceled")
            });
            let (status, summary) = if is_cancelled {
                (RunStatus::Cancelled, "Run cancelled")
            } else {
                (RunStatus::Completed, "Run completed")
            };
            coord
                .finish_run(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &run.cwd,
                    status,
                    summary,
                )
                .await;
        }
        Err(PromptCollectError::Rpc(err)) => {
            coord
                .finish_run(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &run.cwd,
                    RunStatus::Failed,
                    &err,
                )
                .await;
        }
        Err(PromptCollectError::ChildRestarted) => {
            coord
                .on_run_interrupted(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    "ACP agent process exited unexpectedly",
                    true,
                )
                .await;
        }
        Err(PromptCollectError::Other(err)) => {
            coord
                .on_run_interrupted(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Run interrupted: {err}"),
                    false,
                )
                .await;
        }
    }
}

pub(crate) fn build_resume_prompt(run: &AgentRunRecord) -> String {
    let mut out = String::from(
        "[Redstart Durable Run Recovery] The previous turn was interrupted before completion. Continue from the current workspace state.\n",
    );
    if let Some(ref tool) = run.last_tool_title {
        let _ = writeln!(out, "- Last tool step: {tool}");
    }
    if let Some(ref plan) = run.last_plan_step {
        let _ = writeln!(out, "- Last plan step: {plan}");
    }
    if let Some(ref diff) = run.diff_summary {
        let _ = writeln!(out, "- Working tree diff since turn start: {diff}");
    }
    out.push_str("\nOriginal request:\n");
    out.push_str(&run.prompt_text);
    out
}

async fn paths_share_workspace(turn_cwd: &str, canon_target: &Path, target_root: &Path) -> bool {
    let trimmed = turn_cwd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let turn_canon = resolve_path_best_effort(Path::new(trimmed));
    if turn_canon.starts_with(target_root)
        || target_root.starts_with(&turn_canon)
        || turn_canon.starts_with(canon_target)
        || canon_target.starts_with(&turn_canon)
    {
        return true;
    }
    resolve_git_repo_root(&turn_canon)
        .await
        .is_some_and(|root| resolve_path_best_effort(&root) == target_root)
}

pub(crate) async fn has_active_turn_in_workspace(
    registry: &AgentRegistry,
    db: &ServerDb,
    target: &Path,
) -> bool {
    let active_turns = registry.active_turns();
    if active_turns.is_empty() {
        return false;
    }
    let canon_target = resolve_path_best_effort(target);
    let target_root = match resolve_git_repo_root(target).await {
        Some(root) => resolve_path_best_effort(&root),
        None => canon_target.clone(),
    };
    let running = registry.running_handles_with_labels();
    for turn in &active_turns {
        for (_, _, handle) in &running {
            if let Some(cwd_str) = handle.session_cwd(&turn.session_id)
                && paths_share_workspace(&cwd_str, &canon_target, &target_root).await
            {
                return true;
            }
        }
        if let Ok(Some(cwd_str)) = sqlx::query_scalar::<_, Option<String>>(
            "SELECT cwd FROM session_meta WHERE session_id = ?",
        )
        .bind(&turn.session_id)
        .fetch_optional(db.pool())
        .await
        .map(Option::flatten)
            && paths_share_workspace(&cwd_str, &canon_target, &target_root).await
        {
            return true;
        }
        if let Ok(Some(cwd_str)) = sqlx::query_scalar::<_, String>(
            "SELECT cwd FROM agent_runs WHERE session_id = ? AND status = 'running' ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(&turn.session_id)
        .fetch_optional(db.pool())
        .await
            && paths_share_workspace(&cwd_str, &canon_target, &target_root).await
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[path = "run_exec_tests.rs"]
mod tests;
