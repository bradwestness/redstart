//! Background due-wait sweep, yield `session/cancel` safeguard, and idle session hibernation.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::broadcast;
use tracing::{info, warn};

use crate::agent::AgentHandle;
use crate::db::ServerDb;
use crate::db_attention::now_epoch_millis;
use crate::indexer_state::broadcast_attention_changed;
use crate::registry::AgentRegistry;
use crate::run_coord::DurableRunCoordinator;
use crate::run_recovery::{begin_managed_wake, spawn_woken_run_execution};
use crate::run_store::get_agent_run;
use crate::run_types::{AgentRunRecord, RunStatus};
use crate::run_waits_store::{
    claim_wait_for_wake, get_durable_wait, list_due_waits, mark_wait_hibernated,
};
use crate::run_waits_types::{DurableWaitRecord, WaitKind, WaitStatus, WaitWakePayload};

const POST_CANCEL_WAIT: Duration = Duration::from_secs(2);
const WAKE_YIELD_GRACE: Duration = Duration::from_secs(2);
const WAKE_POST_CANCEL_WAIT: Duration = Duration::from_secs(3);
const WAKE_EXTRA_IDLE_WAIT: Duration = Duration::from_secs(1);

fn is_session_busy_for_wake(agent: &AgentHandle, sid: &str) -> bool {
    agent.has_active_turn(sid)
        || agent.has_active_load(sid)
        || agent.interactive().has_open_background_tool(sid)
}

/// Preempts any stale yield-safeguard task for `sid` and waits for any in-flight parking turn
/// (or load / background tool) to settle before a woken durable run reloads and dispatches.
pub(crate) async fn wait_for_parking_turn_idle(agent: &AgentHandle, sid: &str) {
    let mut gen_rx = agent.child_generation();
    let start_gen = *gen_rx.borrow();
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
        if *gen_rx.borrow() != start_gen || preempt_rx.borrow().generation != my_preempt_gen {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn is_wait_still_pending_for_attempt(
    db: &ServerDb,
    wait_id: &str,
    run_id: &str,
    expected_attempt: i64,
) -> bool {
    let wait_pending = get_durable_wait(db.pool(), wait_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|w| w.status == WaitStatus::Pending);
    if !wait_pending {
        return false;
    }
    get_agent_run(db.pool(), run_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|r| r.status == RunStatus::Parked && r.attempt_count == expected_attempt)
}

/// Spawns the post-park yield safeguard: if the agent fails to stop its turn within `yield_grace`,
/// sends ACP `session/cancel` (preemption-generation-fenced and DB-verified), then evicts the
/// idle session from RAM via `AutoCloseCoordinator` if no client is pinning it.
pub(crate) fn spawn_yield_safeguard_and_hibernate(
    registry: AgentRegistry,
    connected_clients: Arc<AtomicUsize>,
    phone_action_tx: broadcast::Sender<String>,
    yield_grace: Duration,
    db: ServerDb,
    wait: DurableWaitRecord,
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
        if !is_wait_still_pending_for_attempt(&db, &wait.wait_id, &run.run_id, run.attempt_count)
            .await
        {
            return;
        }
        if !became_idle && agent.has_active_turn(&run.session_id) {
            let sent = agent
                .send_cancel_if_preempt_gen(&run.session_id, start_gen)
                .await;
            if sent {
                info!(
                    run_id = %run.run_id,
                    wait_id = %wait.wait_id,
                    session_id = %run.session_id,
                    "Sent ACP session/cancel safeguard to non-yielding parked run"
                );
            }
            let _ = agent
                .wait_for_prompts_idle(
                    &run.session_id,
                    &mut child_gen_rx,
                    start_child_gen,
                    &mut preempt_rx,
                    start_gen,
                    POST_CANCEL_WAIT,
                )
                .await;
            if *child_gen_rx.borrow() != start_child_gen
                || preempt_rx.borrow().generation != start_gen
                || !is_wait_still_pending_for_attempt(
                    &db,
                    &wait.wait_id,
                    &run.run_id,
                    run.attempt_count,
                )
                .await
            {
                return;
            }
        }
        let has_clients = connected_clients.load(Ordering::Relaxed) > 0;
        if agent
            .try_hibernate_parked_session(&run.session_id, has_clients)
            .await
            && mark_wait_hibernated(db.pool(), &wait.wait_id, &run.run_id)
                .await
                .unwrap_or(false)
        {
            info!(
                run_id = %run.run_id,
                wait_id = %wait.wait_id,
                session_id = %run.session_id,
                "Hibernated idle ACP session for parked durable run"
            );
            broadcast_attention_changed(
                &phone_action_tx,
                Some(&run.agent_id),
                Some(&run.session_id),
            );
        }
    });
}

/// Sweeps due timers (`WaitStatus::Resolved`) and timed-out human/event waits (`WaitStatus::Expired`).
pub(crate) async fn sweep_due_waits_inner(
    db: &ServerDb,
    runs: &DurableRunCoordinator,
    phone_action_tx: &broadcast::Sender<String>,
) -> usize {
    runs.ensure_boot_reconciled().await;
    let now_ms = now_epoch_millis();
    let Ok(due) = list_due_waits(db.pool(), now_ms, 16).await else {
        return 0;
    };
    let mut woken = 0usize;
    for wait in due {
        let (target_status, source, summary) = if wait.kind == WaitKind::Timer {
            (
                WaitStatus::Resolved,
                "timer",
                format!("Sleep timer elapsed: {}", wait.title),
            )
        } else {
            (
                WaitStatus::Expired,
                "timeout",
                format!("Wait timed out: {}", wait.title),
            )
        };
        let payload = WaitWakePayload {
            source: source.to_owned(),
            approved: None,
            text: None,
            selected_option: None,
            event_topic: wait.topic.clone(),
            event_payload: None,
        };
        let payload_json = serde_json::to_string(&payload).ok();
        let wake_guard = begin_managed_wake(runs, &wait.run_id);
        match claim_wait_for_wake(
            db.pool(),
            &wait.wait_id,
            target_status,
            payload_json.as_deref(),
            &summary,
        )
        .await
        {
            Ok(Some((claimed_wait, claimed_run))) => {
                woken += 1;
                if let Some(agent) = runs.registry.get_running(&claimed_run.agent_id) {
                    let _ = agent.preempt_session(&claimed_run.session_id);
                }
                broadcast_attention_changed(
                    phone_action_tx,
                    Some(&claimed_run.agent_id),
                    Some(&claimed_run.session_id),
                );
                spawn_woken_run_execution(
                    runs.clone(),
                    db.clone(),
                    claimed_run,
                    claimed_wait,
                    wake_guard,
                );
            }
            Ok(None) => {}
            Err(err) => {
                warn!(wait_id = %wait.wait_id, error = %err, "Skipping wait already claimed during sweep");
            }
        }
    }
    woken
}
