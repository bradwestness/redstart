//! Background execution, resume prompt synthesis, and workspace-overlap guards for durable runs.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::agent::AgentHandle;
use crate::db::ServerDb;
use crate::indexer_state::broadcast_attention_changed;
use crate::mcp_context_tokens::McpCorrelationContext;
use crate::run_coord::DurableRunCoordinator;
use crate::run_dag::build_dag_wake_prompt;
use crate::run_dag_store::DagChildRecord;
use crate::run_rehydrate::build_wake_prompt;
use crate::run_store::{AgentRunRecord, RunStatus, get_agent_run};
use crate::run_waits_types::DurableWaitRecord;
use crate::scheduler_rpc::{
    PromptCollectError, SessionLoadPolicy, StartPromptError, prepare_agent_session,
    start_agent_prompt_if_preempt_gen,
};

const RECOVERY_PROMPT_TIMEOUT: Duration = Duration::from_mins(20);
const AGENT_READY_TIMEOUT: Duration = Duration::from_secs(10);
static RECOVERY_SEQ: AtomicU64 = AtomicU64::new(1);

/// RAII guard preventing `indexer::on_turn_finished` / `InboundCancel` events from prematurely
/// finalizing a run whose lifecycle and reply excerpt are owned by `execute_durable_run`.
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

fn spawn_with_mode(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt_mode: RunPromptMode,
    wake_guard: ManagedWakeRunGuard,
) {
    tokio::spawn(async move {
        let _wake_guard = wake_guard;
        execute_durable_run(coord, db, run, prompt_mode).await;
    });
}

pub(crate) fn spawn_run_execution(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt: String,
    wake_guard: ManagedWakeRunGuard,
) {
    spawn_with_mode(coord, db, run, RunPromptMode::Static(prompt), wake_guard);
}

pub(crate) fn spawn_woken_run_execution(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    wait: DurableWaitRecord,
    wake_guard: ManagedWakeRunGuard,
) {
    spawn_with_mode(
        coord,
        db,
        run,
        RunPromptMode::Wake(Box::new(wait)),
        wake_guard,
    );
}

pub(crate) fn spawn_dag_woken_run_execution(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    children: Vec<DagChildRecord>,
    blackboard_prefix: Option<String>,
    wake_guard: ManagedWakeRunGuard,
) {
    spawn_with_mode(
        coord,
        db,
        run,
        RunPromptMode::DagWake {
            children,
            blackboard_prefix,
        },
        wake_guard,
    );
}

enum RunPromptMode {
    Static(String),
    Wake(Box<DurableWaitRecord>),
    DagWake {
        children: Vec<DagChildRecord>,
        blackboard_prefix: Option<String>,
    },
}

async fn execute_durable_run(
    coord: DurableRunCoordinator,
    db: ServerDb,
    run: AgentRunRecord,
    prompt_mode: RunPromptMode,
) {
    let Some(agent) = coord.registry.get_or_spawn(&run.agent_id) else {
        coord
            .finish_run_with_reply(
                &db,
                &run.run_id,
                Some(run.attempt_count),
                &run.cwd,
                RunStatus::Failed,
                &format!("Agent `{}` unavailable", run.agent_id),
                None,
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
    let is_wake = matches!(
        prompt_mode,
        RunPromptMode::Wake(_) | RunPromptMode::DagWake { .. }
    );
    let Some(prepared_run) = prepare_run_session(&coord, &db, &agent, &run, &prefix, is_wake).await
    else {
        return;
    };

    let loaded_existing = prepared_run.session.loaded_existing;
    let previous_sid = run.session_id.clone();
    let prompt = match prompt_mode {
        RunPromptMode::Static(p) => p,
        RunPromptMode::Wake(wait) => {
            build_wake_prompt(&db, &run, &previous_sid, &wait, loaded_existing).await
        }
        RunPromptMode::DagWake {
            children,
            blackboard_prefix,
        } => {
            build_dag_wake_prompt(
                &db,
                &run,
                &previous_sid,
                &children,
                blackboard_prefix.as_deref(),
                loaded_existing,
            )
            .await
        }
    };
    dispatch_prepared_run(&coord, &db, &agent, &run, prepared_run, &prompt, &prefix).await;
}

struct PreparedRunSession {
    session: crate::scheduler_rpc::PreparedAgentSession,
    active_ctx_token: Option<String>,
}

async fn dispatch_prepared_run(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    agent: &AgentHandle,
    run: &AgentRunRecord,
    prepared_run: PreparedRunSession,
    prompt: &str,
    prefix: &str,
) {
    let PreparedRunSession {
        session,
        active_ctx_token,
    } = prepared_run;
    let tok = active_ctx_token.as_deref();
    let (preempt_gen, preempt_rx) = agent.subscribe_preempt(&session.session_id);
    let still_active = is_run_attempt_active(db, run).await;
    if !still_active || preempt_rx.borrow().generation != preempt_gen {
        abort_preempted_run(coord, db, run, tok, still_active).await;
        return;
    }

    match start_agent_prompt_if_preempt_gen(agent, session, prompt, prefix, preempt_gen).await {
        Ok(started) => {
            if is_run_attempt_cancelled_or_superseded(db, run).await {
                if let Some(tok) = tok {
                    coord.ctx_tokens.revoke_token(tok);
                }
                started.cancel().await;
                return;
            }
            collect_and_finalize_run(coord, db, run, started).await;
        }
        Err(StartPromptError::Preempted) => {
            let still_active = is_run_attempt_active(db, run).await;
            abort_preempted_run(coord, db, run, tok, still_active).await;
        }
        Err(StartPromptError::Failed(err)) => {
            if !is_run_attempt_active(db, run).await
                && let Some(tok) = tok
            {
                coord.ctx_tokens.revoke_token(tok);
            }
            coord
                .on_run_interrupted(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &format!("Failed dispatching prompt: {err}"),
                    false,
                )
                .await;
        }
    }
}

async fn abort_preempted_run(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    run: &AgentRunRecord,
    active_ctx_token: Option<&str>,
    mark_cancelled_if_active: bool,
) {
    if let Some(tok) = active_ctx_token {
        coord.ctx_tokens.revoke_token(tok);
    }
    if mark_cancelled_if_active {
        coord
            .finish_run_with_reply(
                db,
                &run.run_id,
                Some(run.attempt_count),
                &run.cwd,
                RunStatus::Cancelled,
                "Run cancelled before prompt dispatch",
                None,
            )
            .await;
    }
}

async fn is_run_attempt_active(db: &ServerDb, run: &AgentRunRecord) -> bool {
    matches!(
        get_agent_run(db.pool(), &run.run_id).await,
        Ok(Some(current))
            if current.status == RunStatus::Running && current.attempt_count == run.attempt_count
    )
}

async fn is_run_attempt_cancelled_or_superseded(db: &ServerDb, run: &AgentRunRecord) -> bool {
    match get_agent_run(db.pool(), &run.run_id).await {
        Ok(Some(current)) => {
            current.attempt_count != run.attempt_count
                || matches!(
                    current.status,
                    RunStatus::Cancelled | RunStatus::Completed | RunStatus::Failed
                )
        }
        Ok(None) => true,
        Err(_) => false,
    }
}

async fn prepare_run_session(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    agent: &AgentHandle,
    run: &AgentRunRecord,
    prefix: &str,
    is_wake: bool,
) -> Option<PreparedRunSession> {
    let existing_sid = (!run.session_id.starts_with("pending-")).then_some(run.session_id.as_str());
    if is_wake && let Some(sid) = existing_sid {
        crate::run_waits_wake::wait_for_parking_turn_idle(agent, sid).await;
    }
    if !is_run_attempt_active(db, run).await {
        return None;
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
    // Unconditionally verify `status = 'running' AND attempt_count = ?` even when `session/load`
    // kept `actual_sid == run.session_id`, so a run cancelled while loading never dispatches a turn.
    let updated = sqlx::query(
        "UPDATE agent_runs SET session_id = ? WHERE run_id = ? AND status = 'running' AND attempt_count = ?",
    )
    .bind(&actual_sid)
    .bind(&run.run_id)
    .bind(run.attempt_count)
    .execute(db.pool())
    .await
    .map_or(0, |r| r.rows_affected());
    if updated == 0 {
        coord.ctx_tokens.revoke_token(&ctx_token);
        return None;
    }
    let active_ctx_token = if token_used {
        coord.ctx_tokens.update_session_id(&run.run_id, &actual_sid);
        Some(ctx_token)
    } else {
        coord.ctx_tokens.revoke_token(&ctx_token);
        None
    };
    let _ = db
        .upsert_meta(
            &actual_sid,
            None,
            Some(false),
            run.title.as_deref(),
            Some(&run.cwd),
        )
        .await;
    Some(PreparedRunSession {
        session: prepared,
        active_ctx_token,
    })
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
                .finish_run_with_reply(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &run.cwd,
                    status,
                    summary,
                    Some(collected.text.as_str()),
                )
                .await;
        }
        Err(PromptCollectError::Rpc(err)) => {
            coord
                .finish_run_with_reply(
                    db,
                    &run.run_id,
                    Some(run.attempt_count),
                    &run.cwd,
                    RunStatus::Failed,
                    &err,
                    None,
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

#[cfg(test)]
#[path = "run_exec_tests.rs"]
mod tests;
