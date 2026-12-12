//! Wake prompt synthesis, synthetic inbox wait adapter, and post-park yield safeguard
//! for Durable Multi-Agent Run DAGs (`waiting_children`).

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::db::{ServerDb, truncate_utf8_bytes};
use crate::indexer_state::broadcast_attention_changed;
use crate::mcp_blackboard::list_blackboard_entries_by_prefix;
use crate::registry::AgentRegistry;
use crate::run_coord::{DurableRunCoordinator, RunActionError};
use crate::run_dag_store::{
    DagChildRecord, claim_waiting_dag_parent_early, list_stranded_remote_dag_children_before,
    record_child_settlement_and_check_join,
};
use crate::run_recovery::{begin_managed_wake, spawn_dag_woken_run_execution};
use crate::run_rehydrate::append_handoff_context;
use crate::run_store::get_agent_run;
use crate::run_types::{
    AgentRunRecord, MAX_DAG_AGENT_ID_BYTES, MAX_DAG_BLACKBOARD_KEY_BYTES, MAX_DAG_ROLE_BYTES,
    RunStatus, sanitize_dag_label, sanitize_run_summary,
};
use crate::run_waits_types::{DurableWaitRecord, WaitKind, WaitStatus};

const MAX_WAKE_CHILD_EXCERPT_BYTES: usize = 1500;
const MAX_WAKE_BLACKBOARD_BYTES: usize = 4096;
const DAG_POST_CANCEL_WAIT: Duration = Duration::from_secs(2);

/// Builds the wake prompt injected into a parent run when its durable DAG children join.
pub async fn build_dag_wake_prompt(
    db: &ServerDb,
    run: &AgentRunRecord,
    previous_session_id: &str,
    children: &[DagChildRecord],
    blackboard_prefix: Option<&str>,
    loaded_existing: bool,
) -> String {
    let mut out = String::new();
    let completed = children.iter().filter(|c| c.status == "completed").count();
    let settled = children.iter().filter(|c| c.status != "running").count();
    let _ = writeln!(
        out,
        "[Redstart Durable DAG Joined] Parent run `{}` is resuming ({settled}/{} child runs settled, {completed} succeeded).",
        run.run_id,
        children.len()
    );
    for child in children {
        let host = child
            .host_id
            .as_deref()
            .map(|h| sanitize_dag_label(h, 64))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "local".to_owned());
        let agent = sanitize_dag_label(&child.agent_id, MAX_DAG_AGENT_ID_BYTES);
        let role_part = child
            .role
            .as_deref()
            .map(|r| sanitize_dag_label(r, MAX_DAG_ROLE_BYTES))
            .filter(|s| !s.is_empty())
            .map_or(String::new(), |r| format!(" role={r}"));
        let _ = writeln!(
            out,
            "\n### Child `{}` (agent=`{agent}` host=`{host}`{role_part}) — status: {}",
            child.child_id, child.status
        );
        if let Some(ref wt) = child.worktree_path {
            let clean_wt = sanitize_dag_label(wt, 512);
            if !clean_wt.is_empty() {
                let _ = writeln!(out, "- Worktree: `{clean_wt}`");
            }
        }
        if let Some(ref sum) = child.summary {
            let clean_sum = sanitize_run_summary(sum, 256);
            if !clean_sum.is_empty() {
                let _ = writeln!(out, "- Summary: {clean_sum}");
            }
        }
        if let Some(ref key) = child.blackboard_key {
            let clean_key = sanitize_dag_label(key, MAX_DAG_BLACKBOARD_KEY_BYTES);
            if !clean_key.is_empty() {
                let _ = writeln!(out, "- Blackboard key: `{clean_key}`");
            }
        }
        if let Some(ref excerpt) = child.reply_excerpt
            && !excerpt.trim().is_empty()
        {
            let clipped = truncate_utf8_bytes(excerpt.trim(), MAX_WAKE_CHILD_EXCERPT_BYTES);
            let _ = writeln!(out, "- Output excerpt:\n{clipped}");
        }
    }

    if let Some(prefix) = blackboard_prefix
        && let Ok(entries) = list_blackboard_entries_by_prefix(db.pool(), prefix, 16).await
        && !entries.is_empty()
    {
        out.push_str("\n### Shared Blackboard Artifacts\n");
        let mut budget = MAX_WAKE_BLACKBOARD_BYTES;
        for entry in entries {
            let block = format!(
                "- [{}/{}] (by {}): {}\n",
                entry.board, entry.key, entry.author, entry.content
            );
            if block.len() > budget {
                break;
            }
            budget -= block.len();
            out.push_str(&block);
        }
    }

    if !loaded_existing {
        append_handoff_context(&mut out, db, run, previous_session_id).await;
    }
    out.push_str("\nSynthesize the child outcomes above and continue the task.");
    out
}

/// Builds a lightweight synthetic `DurableWaitRecord` when a `dag-<run_id>` virtual wait
/// is woken or cancelled via the unified `/api/runs/waits/{wait_id}/{wake|cancel}` endpoints.
#[must_use]
pub(crate) fn synthetic_dag_wait(
    wait_id: &str,
    run: &AgentRunRecord,
    status: WaitStatus,
) -> DurableWaitRecord {
    DurableWaitRecord {
        wait_id: wait_id.to_owned(),
        run_id: run.run_id.clone(),
        session_id: run.session_id.clone(),
        agent_id: run.agent_id.clone(),
        kind: WaitKind::Event,
        status,
        title: run
            .title
            .clone()
            .unwrap_or_else(|| "Waiting on sub-agents".to_owned()),
        prompt: String::new(),
        input_kind: None,
        options: Vec::new(),
        topic: None,
        resume_hint: None,
        wake_at_ms: None,
        hibernated: false,
        resolved_payload_json: None,
        created_at: run.created_at,
        updated_at: run.updated_at,
        resolved_at: Some(run.updated_at),
    }
}

/// Yield safeguard + idle hibernation for a parent run parked in `waiting_children`.
pub(crate) fn spawn_dag_yield_safeguard(
    registry: AgentRegistry,
    connected_clients: Arc<AtomicUsize>,
    phone_action_tx: broadcast::Sender<String>,
    yield_grace: Duration,
    db: ServerDb,
    run: AgentRunRecord,
) {
    tokio::spawn(async move {
        let Some(agent) = registry.get_running(&run.agent_id) else {
            return;
        };
        let mut child_gen_rx = agent.child_generation();
        let start_child_gen = *child_gen_rx.borrow();
        let (start_gen, mut preempt_rx) = agent.subscribe_preempt(&run.session_id);
        let became_idle = agent
            .wait_for_prompts_idle(
                &run.session_id,
                &mut child_gen_rx,
                start_child_gen,
                &mut preempt_rx,
                start_gen,
                yield_grace,
            )
            .await;
        if *child_gen_rx.borrow() != start_child_gen || preempt_rx.borrow().generation != start_gen
        {
            return;
        }
        let still_waiting = get_agent_run(db.pool(), &run.run_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|r| {
                r.status == RunStatus::WaitingChildren && r.attempt_count == run.attempt_count
            });
        if !still_waiting {
            return;
        }
        if !became_idle && agent.has_active_turn(&run.session_id) {
            let sent = agent
                .send_cancel_if_preempt_gen(&run.session_id, start_gen)
                .await;
            if sent {
                info!(
                    run_id = %run.run_id,
                    session_id = %run.session_id,
                    "Sent ACP session/cancel safeguard to non-yielding waiting_children parent run"
                );
            }
            let _ = agent
                .wait_for_prompts_idle(
                    &run.session_id,
                    &mut child_gen_rx,
                    start_child_gen,
                    &mut preempt_rx,
                    start_gen,
                    DAG_POST_CANCEL_WAIT,
                )
                .await;
        }
        let has_clients = connected_clients.load(Ordering::Relaxed) > 0;
        if agent
            .try_hibernate_parked_session(&run.session_id, has_clients)
            .await
        {
            broadcast_attention_changed(
                &phone_action_tx,
                Some(&run.agent_id),
                Some(&run.session_id),
            );
        }
    });
}

/// Settles a local or remote DAG child run and automatically wakes its parent when joined.
pub async fn on_child_run_settled(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    child_id: &str,
    status: RunStatus,
    summary: Option<&str>,
    reply_excerpt: Option<&str>,
    blackboard_key: Option<&str>,
) -> bool {
    coord.ensure_boot_reconciled().await;
    on_child_run_settled_inner(
        coord,
        db,
        child_id,
        status,
        summary,
        reply_excerpt,
        blackboard_key,
    )
    .await
}

/// Settles stranded in-memory remote DAG children (`run_dag_children` without local `agent_runs`)
/// during boot reconciliation after `mark_running_runs_interrupted_before` has completed.
pub(crate) async fn reconcile_stranded_remote_children(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    boot_started_at_ms: i64,
) {
    let Ok(stranded) =
        list_stranded_remote_dag_children_before(db.pool(), boot_started_at_ms).await
    else {
        return;
    };
    for child_id in stranded {
        on_child_run_settled_inner(
            coord,
            db,
            &child_id,
            RunStatus::Failed,
            Some("Server restarted while remote child call was in progress"),
            None,
            None,
        )
        .await;
    }
}

async fn on_child_run_settled_inner(
    coord: &DurableRunCoordinator,
    db: &ServerDb,
    child_id: &str,
    status: RunStatus,
    summary: Option<&str>,
    reply_excerpt: Option<&str>,
    blackboard_key: Option<&str>,
) -> bool {
    let Ok(Some(parent_run_id)) = sqlx::query_scalar::<_, String>(
        "SELECT parent_run_id FROM run_dag_children WHERE child_id = ? AND status = 'running'",
    )
    .bind(child_id)
    .fetch_optional(db.pool())
    .await
    else {
        return false;
    };

    let wake_guard = begin_managed_wake(coord, &parent_run_id);
    match record_child_settlement_and_check_join(
        db.pool(),
        child_id,
        status,
        summary,
        reply_excerpt,
        blackboard_key,
    )
    .await
    {
        Ok(Some((parent, children, blackboard_prefix))) => {
            if let Some(agent) = coord.registry.get_running(&parent.agent_id) {
                let _ = agent.preempt_session(&parent.session_id);
            }
            broadcast_attention_changed(
                &coord.phone_action_tx,
                Some(&parent.agent_id),
                Some(&parent.session_id),
            );
            spawn_dag_woken_run_execution(
                coord.clone(),
                db.clone(),
                parent,
                children,
                blackboard_prefix,
                wake_guard,
            );
            true
        }
        Ok(None) => {
            drop(wake_guard);
            // Notify inbox so child progress pill ("1/3 children settled") updates promptly.
            broadcast_attention_changed(&coord.phone_action_tx, None, None);
            false
        }
        Err(err) => {
            drop(wake_guard);
            warn!(child_id, error = %err, "Failed recording DAG child settlement");
            false
        }
    }
}

/// Manually wakes a `waiting_children` parent run early with whatever child outcomes are available.
pub async fn wake_parent_dag_early(
    coord: &DurableRunCoordinator,
    parent_run_id: &str,
) -> Result<AgentRunRecord, RunActionError> {
    coord.ensure_boot_reconciled().await;
    let db = coord
        .db()
        .await
        .ok_or_else(|| RunActionError::Unavailable("database unavailable".to_owned()))?;
    let wake_guard = begin_managed_wake(coord, parent_run_id);
    let Some((parent, children, blackboard_prefix)) =
        claim_waiting_dag_parent_early(db.pool(), parent_run_id)
            .await
            .map_err(|e| RunActionError::Conflict(e.to_string()))?
    else {
        return Err(RunActionError::NotFound(format!(
            "run `{parent_run_id}` not found"
        )));
    };
    if let Some(agent) = coord.registry.get_running(&parent.agent_id) {
        let _ = agent.preempt_session(&parent.session_id);
    }
    broadcast_attention_changed(
        &coord.phone_action_tx,
        Some(&parent.agent_id),
        Some(&parent.session_id),
    );
    spawn_dag_woken_run_execution(
        coord.clone(),
        db,
        parent.clone(),
        children,
        blackboard_prefix,
        wake_guard,
    );
    Ok(parent)
}
