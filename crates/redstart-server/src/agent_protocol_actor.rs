//! Zero-lock borrowed view (`AgentProtocolView`) over [`AgentSessionActor`] exposing unified
//! `initialize` caching, lossless internal RPC waiters, `session/update` replay buffering,
//! per-generation auto-auth claiming, and generation-fenced stdout frame observation.

use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::oneshot;
use tokio::time::Instant as TokioInstant;

use crate::agent_protocol_world::{InitAttempt, is_jsonrpc_response_value};
use crate::agent_session_actor::AgentSessionActor;

/// Outcome of observing one outbound ACP stdout frame's session/init state under
/// [`AgentSessionActor`]'s single world lock (before `emit_index` and `replay_ring` commit).
#[derive(Default)]
pub(crate) struct StdoutStateOutcome {
    /// `true` when the child generation changed before observation, so callers MUST drop the
    /// stale frame without indexing or broadcasting it.
    pub(crate) dropped_stale_gen: bool,
    pub(crate) finished_session_id: Option<String>,
    pub(crate) loading_session_id: Option<String>,
    pub(crate) created_user_sessions: Vec<(String, Option<String>)>,
}

/// Outcome of finalizing an outbound stdout frame after `emit_index`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FinishFrameOutcome {
    StaleGen,
    Broadcast { seq: Option<u64> },
}

/// Outcome of committing an optional canonical sidecar frame under `expected_gen`.
#[derive(Default)]
pub(crate) struct SidecarCommitOutcome {
    pub(crate) should_broadcast: bool,
    pub(crate) seq: Option<u64>,
}

#[derive(Default)]
struct StateLockResult {
    dropped_stale_gen: bool,
    notify_init: bool,
    finished_session_id: Option<String>,
    loading_session_id: Option<String>,
}

/// Borrowed protocol cache facade over [`AgentSessionActor`] (zero additional locks).
#[derive(Clone, Copy)]
pub(crate) struct AgentProtocolView<'a> {
    sessions: &'a AgentSessionActor,
}

/// Cancellation-safe RAII guard removing an unfulfilled internal RPC waiter on drop.
pub(crate) struct RpcWaiterGuard<'a> {
    sessions: &'a AgentSessionActor,
    req_id: String,
    armed: bool,
}

impl RpcWaiterGuard<'_> {
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RpcWaiterGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.sessions.protocol().remove_rpc(&self.req_id);
        }
    }
}

impl<'a> AgentProtocolView<'a> {
    #[must_use]
    pub(crate) const fn new(sessions: &'a AgentSessionActor) -> Self {
        Self { sessions }
    }

    // --- Initialize cache & single-flight coalescing ---

    #[must_use]
    pub(crate) fn cached_init_value(self) -> Option<Value> {
        self.sessions
            .lock_world()
            .protocol
            .init
            .cached_result_value()
    }

    #[must_use]
    pub(crate) fn try_handle_initialize(self, line: &str) -> Option<String> {
        self.sessions
            .lock_world()
            .protocol
            .init
            .try_handle_initialize(line)
    }

    /// Checks whether an inbound `initialize` request can be answered directly from cache,
    /// coalescing behind an in-flight `initialize` up to `timeout` without thundering-herd
    /// wakeups or clearing live `pending_ids` on timeout.
    pub(crate) async fn try_handle_initialize_coalesced(
        self,
        line: &str,
        timeout: Duration,
    ) -> Option<String> {
        let deadline = TokioInstant::now() + timeout;
        loop {
            let notified = self.sessions.init_settled().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let timed_out = TokioInstant::now() >= deadline;
            let attempt = self
                .sessions
                .lock_world()
                .protocol
                .init
                .step_coalesced_initialize(line, timed_out);
            match attempt {
                InitAttempt::Cached(resp) => return Some(resp),
                InitAttempt::SendToAgent => return None,
                InitAttempt::WaitInFlight => {
                    let _ = tokio::time::timeout_at(deadline, notified).await;
                }
            }
        }
    }

    pub(crate) fn cancel_pending_init(self, id: &Value) {
        let settled = self.sessions.lock_world().protocol.init.cancel_pending(id);
        if settled {
            self.sessions.notify_init_settled();
        }
    }

    // --- Auto-auth per-generation claim ---

    #[must_use]
    pub(crate) fn try_claim_auto_auth(self, expected_gen: u64) -> bool {
        let mut world = self.sessions.lock_world();
        if world.child_gen() != expected_gen {
            return false;
        }
        world.protocol.try_claim_auto_auth(expected_gen)
    }

    // --- Lossless internal RPC waiters ---

    pub(crate) fn register_rpc(self, req_id: &str) -> oneshot::Receiver<Value> {
        let (_, rx, mut guard) = self.register_rpc_with_gen(req_id);
        guard.disarm();
        rx
    }

    /// Registers an internal RPC waiter and returns `(child_gen, rx, guard)` read under the same
    /// world lock acquisition so callers can generation-fence the matching stdin send and clean up
    /// automatically on timeout or cancellation.
    pub(crate) fn register_rpc_with_gen(
        self,
        req_id: &str,
    ) -> (u64, oneshot::Receiver<Value>, RpcWaiterGuard<'a>) {
        let now = TokioInstant::now();
        let (child_gen, rx, evicted) = {
            let mut world = self.sessions.lock_world();
            let g = world.child_gen();
            let (rx, evicted) = world.protocol.pending_rpcs.register(req_id, now);
            (g, rx, evicted)
        };
        drop(evicted);
        let guard = RpcWaiterGuard {
            sessions: self.sessions,
            req_id: req_id.to_owned(),
            armed: true,
        };
        (child_gen, rx, guard)
    }

    /// Registers an internal RPC waiter iff the current child generation still matches
    /// `expected_gen`, preventing stale tasks from leaking waiters into a newer child.
    #[must_use]
    pub(crate) fn register_rpc_if_gen(
        self,
        req_id: &str,
        expected_gen: u64,
    ) -> Option<(oneshot::Receiver<Value>, RpcWaiterGuard<'a>)> {
        let now = TokioInstant::now();
        let (rx_opt, evicted) = {
            let mut world = self.sessions.lock_world();
            if world.child_gen() == expected_gen {
                let (rx, evicted) = world.protocol.pending_rpcs.register(req_id, now);
                (Some(rx), evicted)
            } else {
                (None, Vec::new())
            }
        };
        drop(evicted);
        rx_opt.map(|rx| {
            (
                rx,
                RpcWaiterGuard {
                    sessions: self.sessions,
                    req_id: req_id.to_owned(),
                    armed: true,
                },
            )
        })
    }

    pub(crate) fn remove_rpc(self, req_id: &str) {
        let removed = self
            .sessions
            .lock_world()
            .protocol
            .pending_rpcs
            .remove(req_id);
        drop(removed);
    }

    pub(crate) fn try_resolve_rpc(self, line: &str) {
        let matched = self
            .sessions
            .lock_world()
            .protocol
            .pending_rpcs
            .take_matching_line(line);
        if let Some((sender, val)) = matched {
            let _ = sender.send(val);
        }
    }

    pub(crate) fn try_resolve_rpc_if_gen(self, expected_gen: u64, line: &str) {
        let matched = {
            let mut world = self.sessions.lock_world();
            if world.child_gen() == expected_gen {
                world.protocol.pending_rpcs.take_matching_line(line)
            } else {
                None
            }
        };
        if let Some((sender, val)) = matched {
            let _ = sender.send(val);
        }
    }

    // --- Replay ring buffer ---

    pub(crate) fn record_session_update(self, line: &str) -> Option<u64> {
        self.sessions
            .lock_world()
            .protocol
            .replay_ring
            .record_if_session_update_line(line)
    }

    #[must_use]
    pub(crate) fn replay_since(self, after_seq: u64) -> Vec<(u64, String)> {
        self.sessions
            .lock_world()
            .protocol
            .replay_ring
            .replay_since(after_seq)
    }

    #[must_use]
    pub(crate) fn latest_seq(self) -> u64 {
        self.sessions.lock_world().protocol.replay_ring.latest_seq()
    }

    // --- Generation-fenced stdout frame observation & replay/RPC commit ---

    /// Observes a host-synthesized JSON-RPC error response (e.g. failed remote tunnel dispatch)
    /// across `init`, `turns`, `loads`, `live_empty`, `interactive`, and `pending`.
    pub(crate) fn observe_synthetic_error_response(self, line: &str) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let now = Instant::now();
        let (notify_init, effects) = self.sessions.mutate_with_effects(|w| {
            let notify_init = w.protocol.init.observe_stdout_value(&val);
            let out = w.observe_stdout_value(&val, false, now);
            (notify_init, out.snapshot_changed, out.effects)
        });
        if notify_init {
            self.sessions.notify_init_settled();
        }
        let _ = self.sessions.apply_effects(effects);
    }

    /// Stage 1 of stdout frame delivery: verifies `expected_gen`, updates `init` cache and
    /// session/turn lifecycle world under a single leaf lock, then wakes `init_settled` and
    /// dispatches world effects strictly outside the lock.
    #[must_use]
    pub(crate) fn observe_stdout_state_if_gen(
        self,
        expected_gen: u64,
        line: &str,
        is_loading_hint: bool,
    ) -> StdoutStateOutcome {
        let parsed_line = serde_json::from_str::<Value>(line).ok();
        let now = Instant::now();
        let (res, effects) = self.sessions.mutate_with_effects(|w| {
            if w.child_gen() != expected_gen {
                return (
                    StateLockResult {
                        dropped_stale_gen: true,
                        ..StateLockResult::default()
                    },
                    false,
                    Vec::new(),
                );
            }
            let Some(ref val) = parsed_line else {
                return (StateLockResult::default(), false, Vec::new());
            };
            let notify_init = w.protocol.init.observe_stdout_value(val);
            let out = w.observe_stdout_value(val, is_loading_hint, now);
            (
                StateLockResult {
                    dropped_stale_gen: false,
                    notify_init,
                    finished_session_id: out.finished_session_id,
                    loading_session_id: out.loading_session_id,
                },
                out.snapshot_changed,
                out.effects,
            )
        });
        if res.dropped_stale_gen {
            return StdoutStateOutcome {
                dropped_stale_gen: true,
                ..StdoutStateOutcome::default()
            };
        }
        if res.notify_init {
            self.sessions.notify_init_settled();
        }
        let created_user_sessions = self.sessions.apply_effects(effects);
        StdoutStateOutcome {
            dropped_stale_gen: false,
            finished_session_id: res.finished_session_id,
            loading_session_id: res.loading_session_id,
            created_user_sessions,
        }
    }

    /// Commits an optional canonical sidecar under `expected_gen`. JSON-RPC **response** sidecars
    /// (such as parked async-steer completion) are always resolved & broadcast even if a concurrent
    /// `session/load` flipped `is_loading`; notification sidecars are suppressed during loads.
    #[must_use]
    pub(crate) fn commit_sidecar_if_gen(
        self,
        expected_gen: u64,
        sidecar: &str,
        is_loading: bool,
    ) -> SidecarCommitOutcome {
        let Ok(val) = serde_json::from_str::<Value>(sidecar) else {
            return SidecarCommitOutcome::default();
        };
        let is_response = is_jsonrpc_response_value(&val);
        if is_loading && !is_response {
            return SidecarCommitOutcome::default();
        }
        let (should_broadcast, seq, matched_rpc) = {
            let mut world = self.sessions.lock_world();
            if world.child_gen() == expected_gen {
                let rpc = world.protocol.pending_rpcs.take_matching_value(&val);
                let seq = (!is_loading)
                    .then(|| {
                        world
                            .protocol
                            .replay_ring
                            .record_if_session_update_value(sidecar, &val)
                    })
                    .flatten();
                (true, seq, rpc)
            } else {
                (false, None, None)
            }
        };
        if let Some((sender, resolved_val)) = matched_rpc {
            let _ = sender.send(resolved_val);
        }
        SidecarCommitOutcome {
            should_broadcast,
            seq,
        }
    }

    /// Stage 2 of stdout frame delivery (MUST run AFTER `emit_index` so `latest_seq()` never
    /// advances ahead of the FIFO indexer queue): verifies `expected_gen`, records `line` in
    /// `replay_ring` when `!is_loading`, resolves any matching internal RPC waiter outside the
    /// lock, and returns `Some(seq)` (or `None` if `child_gen` moved, cancelling broadcast).
    #[must_use]
    pub(crate) fn finish_stdout_frame_if_gen(
        self,
        expected_gen: u64,
        line: &str,
        is_loading: bool,
    ) -> FinishFrameOutcome {
        let parsed = serde_json::from_str::<Value>(line).ok();
        let (still_current, seq, matched_rpc) = {
            let mut world = self.sessions.lock_world();
            if world.child_gen() == expected_gen {
                if let Some(ref val) = parsed {
                    let seq = (!is_loading)
                        .then(|| {
                            world
                                .protocol
                                .replay_ring
                                .record_if_session_update_value(line, val)
                        })
                        .flatten();
                    let rpc = world.protocol.pending_rpcs.take_matching_value(val);
                    (true, seq, rpc)
                } else {
                    (true, None, None)
                }
            } else {
                (false, None, None)
            }
        };
        if !still_current {
            return FinishFrameOutcome::StaleGen;
        }
        if let Some((sender, resolved_val)) = matched_rpc {
            let _ = sender.send(resolved_val);
        }
        FinishFrameOutcome::Broadcast { seq }
    }
}
