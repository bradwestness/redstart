use tokio::sync::{broadcast, watch};
use tracing::warn;

use crate::agent::{AgentHandle, SteerTransitionGuard};
use crate::agent_rpc_waiter::{PreemptKind, PreemptRx};
use crate::db::{QueuedPromptRecord, ServerDb};
use crate::prompt_queue_dispatch::{LoadSessionOutcome, load_session_for_queued_prompt};
use crate::prompt_queue_routes::broadcast_steer_error;

/// Early-exit reason from queue dispatch preparation or retry backoff.
#[derive(Clone, Copy)]
pub(crate) enum QueueEarlyExit {
    Preempted(PreemptKind),
    RequeueFailure,
}

pub(crate) enum DispatchOutcome {
    Done,
    Preempted,
    CancelledBeforeSend,
    Requeue { count_failure: bool },
}

pub(crate) enum AttemptResult {
    Done,
    Preempted,
    PreemptedBeforeSend,
    RetryBusy,
    CancelSwept,
    SessionNotFound,
    Requeue,
}

pub(crate) fn early_to_outcome(early: QueueEarlyExit, cancel_first: bool) -> DispatchOutcome {
    match early {
        QueueEarlyExit::Preempted(kind) => {
            if !cancel_first || kind == PreemptKind::Steer {
                DispatchOutcome::Requeue {
                    count_failure: false,
                }
            } else {
                DispatchOutcome::CancelledBeforeSend
            }
        }
        QueueEarlyExit::RequeueFailure => DispatchOutcome::Requeue {
            count_failure: true,
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn resolve_attempt_result(
    phone_action_tx: &broadcast::Sender<String>,
    db: &ServerDb,
    agent: &AgentHandle,
    item: &QueuedPromptRecord,
    cancel_first: bool,
    transition_guard: &SteerTransitionGuard,
    preempt: &mut (u64, PreemptRx),
    gen_state: &mut (u64, watch::Receiver<u64>),
    seq: u64,
    reloaded_missing: &mut bool,
    cancel_sweeps: &mut u8,
    res: AttemptResult,
) -> Option<DispatchOutcome> {
    let (my_preempt_gen, preempt_rx) = preempt;
    let (start_gen, gen_rx) = gen_state;
    let preempt_outcome =
        |kind: PreemptKind| early_to_outcome(QueueEarlyExit::Preempted(kind), cancel_first);
    let requeue = DispatchOutcome::Requeue {
        count_failure: true,
    };
    match res {
        AttemptResult::Done => Some(DispatchOutcome::Done),
        AttemptResult::Preempted => Some(DispatchOutcome::Preempted),
        AttemptResult::PreemptedBeforeSend => Some(preempt_outcome(
            preempt_rx.borrow().kind_since(*my_preempt_gen),
        )),
        AttemptResult::Requeue => Some(requeue),
        AttemptResult::RetryBusy => None,
        AttemptResult::CancelSwept => {
            *cancel_sweeps += 1;
            (*cancel_sweeps > 2).then(|| {
                warn!(queue_id = %item.id, "Prompt cancelled repeatedly after steer");
                DispatchOutcome::Done
            })
        }
        AttemptResult::SessionNotFound => {
            let preempt_state = *preempt_rx.borrow();
            if preempt_state.generation != *my_preempt_gen {
                return Some(preempt_outcome(preempt_state.kind_since(*my_preempt_gen)));
            }
            if *reloaded_missing {
                warn!(
                    queue_id = %item.id,
                    session_id = %item.session_id,
                    "Queued prompt session still not found after reload"
                );
                broadcast_steer_error(phone_action_tx, item, "Session not found after reload");
                return Some(DispatchOutcome::Done);
            }
            *reloaded_missing = true;
            match load_session_for_queued_prompt(
                db,
                agent,
                gen_rx,
                preempt_rx,
                item,
                seq,
                *start_gen,
                *my_preempt_gen,
            )
            .await
            {
                LoadSessionOutcome::Ready => None,
                LoadSessionOutcome::Preempted => Some(preempt_outcome(
                    preempt_rx.borrow().kind_since(*my_preempt_gen),
                )),
                LoadSessionOutcome::ChildRestarted => Some(requeue),
                LoadSessionOutcome::Failed(msg) => {
                    transition_guard.set_suppressed_finish("error", true);
                    broadcast_steer_error(
                        phone_action_tx,
                        item,
                        &format!("Failed reloading session: {msg}"),
                    );
                    Some(DispatchOutcome::Done)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_rpc_waiter::PreemptKind;

    #[test]
    fn early_to_outcome_requeues_steer_preempted_by_steer_and_notifies_on_cancel() {
        assert!(matches!(
            early_to_outcome(QueueEarlyExit::Preempted(PreemptKind::Steer), true),
            DispatchOutcome::Requeue {
                count_failure: false
            }
        ));
        assert!(matches!(
            early_to_outcome(QueueEarlyExit::Preempted(PreemptKind::Cancel), true),
            DispatchOutcome::CancelledBeforeSend
        ));
        assert!(matches!(
            early_to_outcome(QueueEarlyExit::Preempted(PreemptKind::Cancel), false),
            DispatchOutcome::Requeue {
                count_failure: false
            }
        ));
        assert!(matches!(
            early_to_outcome(QueueEarlyExit::Preempted(PreemptKind::Steer), false),
            DispatchOutcome::Requeue {
                count_failure: false
            }
        ));
    }
}
