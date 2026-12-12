//! Host A deterministic multiplexed tunnel state machine ([`ClientTunnelCore`]).
//!
//! Handles monotonic `AcpOut` deduplication, at-most-once execution for mutating reverse
//! `ws_*` RPCs (including lost-reply recovery via a bounded result cache and attaching to
//! still-running calls across reconnects), and cooperative `WsRpcCancel` propagation.

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::remote_tunnel_host_core::{MAX_PENDING_WS_RPCS, WsRpcOutcome};
use crate::remote_tunnel_proto::TunnelFrame;

/// Maximum completed mutating `WsRpcRes` entries cached on Host A for replay dedup.
pub const MAX_COMPLETED_MUTATING_CACHE: usize = 256;

/// Deterministic error returned when a mutating reverse RPC was lost before reaching Host A.
pub const CONNECTION_INTERRUPTED_ERROR: &str = "connection_interrupted: workspace tunnel reconnected during mutating operation; verify workspace state before retrying";

/// Async handler implemented on Host A to execute jailed `ws_*` tool calls against a local repo.
pub trait WsRpcHandler: Send + Sync + 'static {
    fn execute(
        &self,
        session_id: Option<String>,
        tool: String,
        args: Value,
        cancel_rx: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = WsRpcOutcome> + Send>>;
}

struct InFlightClientRpc {
    cancel_tx: watch::Sender<bool>,
    result_rx: watch::Receiver<Option<TunnelFrame>>,
}

struct ClientTunnelInner {
    epoch: u64,
    last_received_seq: u64,
    outbound_tx: Option<mpsc::Sender<TunnelFrame>>,
    completed_mutating: HashMap<String, TunnelFrame>,
    completed_order: VecDeque<String>,
    in_flight: HashMap<String, InFlightClientRpc>,
}

/// Host A side of a multiplexed remote-agent tunnel.
#[derive(Clone)]
pub struct ClientTunnelCore {
    inner: Arc<Mutex<ClientTunnelInner>>,
    handler: Arc<dyn WsRpcHandler>,
}

impl ClientTunnelCore {
    #[must_use]
    pub fn new(handler: Arc<dyn WsRpcHandler>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ClientTunnelInner {
                epoch: 0,
                last_received_seq: 0,
                outbound_tx: None,
                completed_mutating: HashMap::new(),
                completed_order: VecDeque::new(),
                in_flight: HashMap::new(),
            })),
            handler,
        }
    }

    #[must_use]
    pub fn last_received_seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_received_seq
    }

    pub fn set_outbound(&self, outbound_tx: Option<mpsc::Sender<TunnelFrame>>) {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .outbound_tx = outbound_tx;
    }

    /// Cancels all currently running reverse `ws_*` tool calls (e.g. on permanent shutdown).
    pub fn cancel_all_in_flight(&self) {
        let cancels: Vec<watch::Sender<bool>> = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .in_flight
                .values()
                .map(|entry| entry.cancel_tx.clone())
                .collect()
        };
        for tx in cancels {
            tx.send_replace(true);
        }
    }

    /// Resets sequence tracking and cached/in-flight state (used when Host B replies
    /// `HelloAck { resumed: false }` after a peer restart or grace-period expiry).
    pub fn reset(&self) {
        let cancels: Vec<watch::Sender<bool>> = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.epoch = guard.epoch.wrapping_add(1);
            guard.last_received_seq = 0;
            guard.completed_mutating.clear();
            guard.completed_order.clear();
            guard
                .in_flight
                .drain()
                .map(|(_, entry)| entry.cancel_tx)
                .collect()
        };
        for tx in cancels {
            tx.send_replace(true);
        }
    }

    /// Deduplicates inbound `AcpOut` frames by monotonic `seq`.
    pub fn accept_acp_out(&self, seq: u64, line: String) -> Option<String> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if seq <= guard.last_received_seq {
            return None;
        }
        let expected = guard.last_received_seq.saturating_add(1);
        if seq > expected {
            tracing::warn!(
                expected_seq = expected,
                received_seq = seq,
                skipped = seq - expected,
                "Remote tunnel client observed AcpOut sequence gap"
            );
        }
        guard.last_received_seq = seq;
        Some(line)
    }

    /// Cancels an in-flight reverse `ws_*` call identified by `rpc_id`.
    pub fn handle_ws_rpc_cancel(&self, rpc_id: &str) -> bool {
        let tx = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .in_flight
            .get(rpc_id)
            .map(|e| e.cancel_tx.clone());
        if let Some(tx) = tx {
            tx.send_replace(true);
            true
        } else {
            false
        }
    }

    /// Plans handling of an inbound `WsRpcReq` without spawning tasks directly.
    /// Used by both [`Self::handle_ws_rpc_req`] (Tokio) and deterministic `madsim` tests.
    #[must_use]
    pub fn plan_ws_rpc_req(&self, rpc_id: &str, idempotent: bool, replay: bool) -> ClientWsRpcPlan {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if let Some(cached) = guard.completed_mutating.get(rpc_id).cloned() {
            ClientWsRpcPlan::SendImmediate(cached, guard.outbound_tx.clone())
        } else if let Some(existing) = guard.in_flight.get(rpc_id) {
            ClientWsRpcPlan::AttachExisting {
                epoch: guard.epoch,
                result_rx: existing.result_rx.clone(),
            }
        } else if replay && !idempotent {
            let err_frame = TunnelFrame::WsRpcRes {
                rpc_id: rpc_id.to_owned(),
                ok: false,
                content: Value::Null,
                error: Some(CONNECTION_INTERRUPTED_ERROR.to_owned()),
            };
            ClientWsRpcPlan::SendImmediate(err_frame, guard.outbound_tx.clone())
        } else if guard.in_flight.len() >= MAX_PENDING_WS_RPCS {
            let err_frame = TunnelFrame::WsRpcRes {
                rpc_id: rpc_id.to_owned(),
                ok: false,
                content: Value::Null,
                error: Some("too many concurrent remote workspace tool calls on host".to_owned()),
            };
            ClientWsRpcPlan::SendImmediate(err_frame, guard.outbound_tx.clone())
        } else {
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let (result_tx, result_rx) = watch::channel(None);
            guard.in_flight.insert(
                rpc_id.to_owned(),
                InFlightClientRpc {
                    cancel_tx,
                    result_rx,
                },
            );
            ClientWsRpcPlan::Execute {
                epoch: guard.epoch,
                handler: Arc::clone(&self.handler),
                cancel_rx,
                result_tx,
            }
        }
    }

    /// Records completion of an executed reverse RPC (caching mutating results for replay dedup)
    /// and returns the currently active outbound sender plus encoded `WsRpcRes` frame.
    pub fn finish_ws_rpc_req(
        &self,
        rpc_id: String,
        idempotent: bool,
        task_epoch: u64,
        outcome: WsRpcOutcome,
        result_tx: &watch::Sender<Option<TunnelFrame>>,
    ) -> (Option<mpsc::Sender<TunnelFrame>>, TunnelFrame) {
        let frame = TunnelFrame::WsRpcRes {
            rpc_id: rpc_id.clone(),
            ok: outcome.ok,
            content: outcome.content,
            error: outcome.error,
        };
        let out = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.epoch != task_epoch {
                return (None, frame);
            }
            guard.in_flight.remove(&rpc_id);
            if !idempotent {
                if guard.completed_mutating.len() >= MAX_COMPLETED_MUTATING_CACHE
                    && let Some(oldest) = guard.completed_order.pop_front()
                {
                    guard.completed_mutating.remove(&oldest);
                }
                guard.completed_order.push_back(rpc_id.clone());
                guard.completed_mutating.insert(rpc_id, frame.clone());
            }
            guard.outbound_tx.clone()
        };
        let _ = result_tx.send(Some(frame.clone()));
        (out, frame)
    }

    /// Returns the currently attached outbound frame sender, if connected.
    #[must_use]
    pub fn current_outbound(&self) -> Option<mpsc::Sender<TunnelFrame>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .outbound_tx
            .clone()
    }

    /// Returns the attached outbound frame sender only when `expected_epoch` still matches.
    #[must_use]
    pub fn current_outbound_for_epoch(
        &self,
        expected_epoch: u64,
    ) -> Option<mpsc::Sender<TunnelFrame>> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (guard.epoch == expected_epoch)
            .then(|| guard.outbound_tx.clone())
            .flatten()
    }

    /// Handles an inbound `WsRpcReq` from Host B, enforcing at-most-once execution for
    /// mutating tools across reconnects and forwarding the result on the active outbound link.
    pub fn handle_ws_rpc_req(
        &self,
        rpc_id: String,
        session_id: Option<String>,
        tool: String,
        args: Value,
        idempotent: bool,
        replay: bool,
    ) {
        match self.plan_ws_rpc_req(&rpc_id, idempotent, replay) {
            ClientWsRpcPlan::SendImmediate(frame, Some(out)) => {
                tokio::spawn(async move {
                    let _ = out.send(frame).await;
                });
            }
            ClientWsRpcPlan::SendImmediate(_, None) => {}
            ClientWsRpcPlan::AttachExisting {
                epoch,
                result_rx: mut rx,
            } => {
                let this = self.clone();
                tokio::spawn(async move {
                    let frame = loop {
                        if let Some(done) = rx.borrow().clone() {
                            break done;
                        }
                        if rx.changed().await.is_err() {
                            return;
                        }
                    };
                    if let Some(out) = this.current_outbound_for_epoch(epoch) {
                        let _ = out.send(frame).await;
                    }
                });
            }
            ClientWsRpcPlan::Execute {
                epoch,
                handler,
                cancel_rx,
                result_tx,
            } => {
                let this = self.clone();
                tokio::spawn(async move {
                    let outcome = handler.execute(session_id, tool, args, cancel_rx).await;
                    let (out, frame) =
                        this.finish_ws_rpc_req(rpc_id, idempotent, epoch, outcome, &result_tx);
                    if let Some(out) = out {
                        let _ = out.send(frame).await;
                    }
                });
            }
        }
    }
}

/// Executor-agnostic action produced by [`ClientTunnelCore::plan_ws_rpc_req`].
pub enum ClientWsRpcPlan {
    SendImmediate(TunnelFrame, Option<mpsc::Sender<TunnelFrame>>),
    AttachExisting {
        epoch: u64,
        result_rx: watch::Receiver<Option<TunnelFrame>>,
    },
    Execute {
        epoch: u64,
        handler: Arc<dyn WsRpcHandler>,
        cancel_rx: watch::Receiver<bool>,
        result_tx: watch::Sender<Option<TunnelFrame>>,
    },
}
