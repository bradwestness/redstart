//! Host B deterministic multiplexed tunnel state machine ([`HostTunnelCore`]).
//!
//! Manages monotonic `AcpOut` sequencing + bounded reconnect replay and parks reverse
//! `ws_*` MCP tool calls across transient disconnects without depending on raw sockets.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::remote_tunnel_proto::{REMOTE_TUNNEL_PROTOCOL_VERSION, TunnelFrame};

/// Maximum sequenced `AcpOut` frames retained for reconnect replay per tunnel.
pub const MAX_TUNNEL_REPLAY_FRAMES: usize = 1024;

/// Maximum concurrent reverse `ws_*` RPCs per tunnel.
pub const MAX_PENDING_WS_RPCS: usize = 64;

/// Default grace window Host B waits for Host A to reconnect before failing parked calls.
pub const DEFAULT_RECONNECT_GRACE: Duration = Duration::from_secs(45);

/// Default application-level `Ping` interval (keeps `tailscale serve` WebSocket links alive).
pub const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(25);

/// Default liveness deadline if no inbound traffic / `Pong` arrives.
pub const DEFAULT_KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(75);

/// Result of a reverse `ws_*` workspace tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsRpcOutcome {
    pub ok: bool,
    pub content: Value,
    pub error: Option<String>,
}

impl WsRpcOutcome {
    #[must_use]
    pub fn ok(content: Value) -> Self {
        Self {
            ok: true,
            content,
            error: None,
        }
    }

    #[must_use]
    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            content: Value::Null,
            error: Some(message.into()),
        }
    }
}

struct PendingHostWsRpc {
    session_id: Option<String>,
    tool: String,
    args: Value,
    idempotent: bool,
    ever_sent: bool,
    responder: oneshot::Sender<WsRpcOutcome>,
}

struct HostTunnelInner {
    tunnel_id: String,
    agent_id: String,
    link_gen: u64,
    has_ever_attached: bool,
    outbound_tx: Option<mpsc::Sender<TunnelFrame>>,
    next_seq: u64,
    replay_ring: VecDeque<(u64, String)>,
    pending_ws_rpcs: HashMap<String, PendingHostWsRpc>,
    pending_order: VecDeque<String>,
    disconnected: bool,
    closed: bool,
}

/// Host B side of a multiplexed remote-agent tunnel.
#[derive(Clone)]
pub struct HostTunnelCore {
    inner: Arc<Mutex<HostTunnelInner>>,
    rpc_seq: Arc<AtomicU64>,
}

impl HostTunnelCore {
    #[must_use]
    pub fn new(tunnel_id: impl Into<String>, agent_id: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HostTunnelInner {
                tunnel_id: tunnel_id.into(),
                agent_id: agent_id.into(),
                link_gen: 0,
                has_ever_attached: false,
                outbound_tx: None,
                next_seq: 1,
                replay_ring: VecDeque::new(),
                pending_ws_rpcs: HashMap::new(),
                pending_order: VecDeque::new(),
                disconnected: true,
                closed: false,
            })),
            rpc_seq: Arc::new(AtomicU64::new(1)),
        }
    }

    #[must_use]
    pub fn tunnel_id(&self) -> String {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tunnel_id
            .clone()
    }

    #[must_use]
    pub fn agent_id(&self) -> String {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .agent_id
            .clone()
    }

    #[must_use]
    pub fn latest_seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_seq
            .saturating_sub(1)
    }

    #[must_use]
    pub fn is_connected(&self) -> bool {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.outbound_tx.is_some() && !guard.closed
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed
    }

    /// Attaches a fresh or reconnected transport link, returning `(link_gen, frames_to_send)`
    /// containing `HelloAck`, replayed `AcpOut` frames with `seq > after_seq`, and any parked
    /// reverse `WsRpcReq` calls.
    #[must_use]
    pub fn attach_link(
        &self,
        after_seq: u64,
        outbound_tx: mpsc::Sender<TunnelFrame>,
    ) -> Option<(u64, Vec<TunnelFrame>)> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed {
            return None;
        }
        guard.link_gen = guard.link_gen.wrapping_add(1).max(1);
        let link_gen = guard.link_gen;
        let resumed = guard.has_ever_attached;
        guard.has_ever_attached = true;
        guard.disconnected = false;
        guard.outbound_tx = Some(outbound_tx);

        let latest_seq = guard.next_seq.saturating_sub(1);
        let mut initial = vec![TunnelFrame::HelloAck {
            tunnel_id: guard.tunnel_id.clone(),
            resumed,
            agent_id: guard.agent_id.clone(),
            latest_seq,
            protocol_version: REMOTE_TUNNEL_PROTOCOL_VERSION,
        }];

        for (seq, line) in &guard.replay_ring {
            if *seq > after_seq {
                initial.push(TunnelFrame::AcpOut {
                    seq: *seq,
                    line: line.clone(),
                });
            }
        }

        let ordered_ids: Vec<String> = guard.pending_order.iter().cloned().collect();
        for rpc_id in ordered_ids {
            if let Some(entry) = guard.pending_ws_rpcs.get_mut(&rpc_id) {
                let replay = entry.ever_sent && !entry.idempotent;
                entry.ever_sent = true;
                initial.push(TunnelFrame::WsRpcReq {
                    rpc_id: rpc_id.clone(),
                    session_id: entry.session_id.clone(),
                    tool: entry.tool.clone(),
                    args: entry.args.clone(),
                    idempotent: entry.idempotent,
                    replay,
                });
            }
        }

        Some((link_gen, initial))
    }
    /// Detaches the link if `expected_gen` still matches the active link generation.
    pub fn detach_link(&self, expected_gen: u64) -> bool {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.link_gen != expected_gen {
            return false;
        }
        guard.outbound_tx = None;
        guard.disconnected = true;
        true
    }

    /// Permanently closes the tunnel and fails all parked reverse RPCs.
    pub fn close_and_fail_pending(&self, reason: &str) {
        let waiters = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.closed = true;
            guard.outbound_tx = None;
            guard.disconnected = true;
            guard.pending_order.clear();
            guard
                .pending_ws_rpcs
                .drain()
                .map(|(_, entry)| entry.responder)
                .collect::<Vec<_>>()
        };
        for tx in waiters {
            let _ = tx.send(WsRpcOutcome::err(reason));
        }
    }

    /// Fails parked reverse RPCs only if still disconnected at `expected_gen`.
    pub fn expire_if_still_disconnected(&self, expected_gen: u64, reason: &str) -> bool {
        let waiters = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.link_gen != expected_gen || guard.outbound_tx.is_some() {
                return false;
            }
            guard.closed = true;
            guard.pending_order.clear();
            guard
                .pending_ws_rpcs
                .drain()
                .map(|(_, entry)| entry.responder)
                .collect::<Vec<_>>()
        };
        for tx in waiters {
            let _ = tx.send(WsRpcOutcome::err(reason));
        }
        true
    }

    /// Records and forwards an outbound ACP line from Host B's agent to Host A.
    pub fn push_acp_out(&self, line: String) -> u64 {
        let (seq, link_gen, tx_opt, frame) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let seq = guard.next_seq;
            guard.next_seq = guard.next_seq.saturating_add(1);
            if guard.replay_ring.len() >= MAX_TUNNEL_REPLAY_FRAMES {
                guard.replay_ring.pop_front();
            }
            guard.replay_ring.push_back((seq, line.clone()));
            let frame = TunnelFrame::AcpOut { seq, line };
            (seq, guard.link_gen, guard.outbound_tx.clone(), frame)
        };
        if let Some(tx) = tx_opt
            && tx.try_send(frame).is_err()
        {
            // Never silently skip a sequenced `AcpOut` frame on backpressure: detach the
            // stalled link so Host A reconnects and replays in strict monotonic order.
            let _ = self.detach_link(link_gen);
        }
        seq
    }

    /// Trims acknowledged `AcpOut` entries up to `ack_seq` from the replay ring.
    pub fn handle_acp_ack(&self, ack_seq: u64) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while guard
            .replay_ring
            .front()
            .is_some_and(|(seq, _)| *seq <= ack_seq)
        {
            guard.replay_ring.pop_front();
        }
    }

    /// Resolves a pending reverse `ws_*` RPC when Host A sends `WsRpcRes`.
    pub fn handle_ws_rpc_res(&self, rpc_id: &str, outcome: WsRpcOutcome) -> bool {
        let responder = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.pending_order.retain(|id| id != rpc_id);
            guard.pending_ws_rpcs.remove(rpc_id).map(|e| e.responder)
        };
        if let Some(tx) = responder {
            let _ = tx.send(outcome);
            true
        } else {
            false
        }
    }

    /// Registers a reverse `ws_*` RPC and returns `(rpc_id, outcome_rx, immediate_send)`.
    ///
    /// Executor-agnostic primitive used by both [`Self::call_ws_rpc`] and deterministic
    /// `madsim` simulations.
    ///
    /// # Errors
    /// Returns an error message if the tunnel is closed or at its pending RPC cap.
    #[allow(clippy::type_complexity)]
    pub fn begin_ws_rpc(
        &self,
        session_id: Option<String>,
        tool: String,
        args: Value,
        idempotent: bool,
    ) -> Result<
        (
            String,
            oneshot::Receiver<WsRpcOutcome>,
            Option<(mpsc::Sender<TunnelFrame>, TunnelFrame)>,
        ),
        String,
    > {
        let seq = self.rpc_seq.fetch_add(1, Ordering::Relaxed);
        let rpc_id = format!("wsrpc-{seq}");
        let (tx, rx) = oneshot::channel::<WsRpcOutcome>();

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed {
            return Err("remote workspace tunnel is closed".to_owned());
        }
        if guard.pending_ws_rpcs.len() >= MAX_PENDING_WS_RPCS {
            return Err("too many concurrent remote workspace tool calls".to_owned());
        }
        let outbound = guard.outbound_tx.clone();
        let ever_sent = outbound.is_some();
        guard.pending_order.push_back(rpc_id.clone());
        guard.pending_ws_rpcs.insert(
            rpc_id.clone(),
            PendingHostWsRpc {
                session_id: session_id.clone(),
                tool: tool.clone(),
                args: args.clone(),
                idempotent,
                ever_sent,
                responder: tx,
            },
        );
        let send_now = outbound.map(|out| {
            (
                out,
                TunnelFrame::WsRpcReq {
                    rpc_id: rpc_id.clone(),
                    session_id,
                    tool,
                    args,
                    idempotent,
                    replay: false,
                },
            )
        });
        Ok((rpc_id, rx, send_now))
    }

    /// Removes a timed-out/aborted reverse RPC and emits `WsRpcCancel` if a link is attached.
    pub fn cancel_ws_rpc(&self, rpc_id: &str) {
        let cancel_tx = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.pending_order.retain(|id| id != rpc_id);
            guard.pending_ws_rpcs.remove(rpc_id);
            guard.outbound_tx.clone()
        };
        if let Some(out) = cancel_tx {
            let _ = out.try_send(TunnelFrame::WsRpcCancel {
                rpc_id: rpc_id.to_owned(),
            });
        }
    }

    /// Invokes a reverse `ws_*` tool call on Host A, parking across transient disconnects
    /// and sending `WsRpcCancel` on timeout.
    pub async fn call_ws_rpc(
        &self,
        session_id: Option<String>,
        tool: String,
        args: Value,
        idempotent: bool,
        timeout: Duration,
    ) -> WsRpcOutcome {
        let (rpc_id, rx, send_now) = match self.begin_ws_rpc(session_id, tool, args, idempotent) {
            Ok(v) => v,
            Err(msg) => return WsRpcOutcome::err(msg),
        };
        if let Some((out, frame)) = send_now {
            let _ = out.send(frame).await;
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => WsRpcOutcome::err("remote workspace tool call cancelled"),
            Err(_) => {
                self.cancel_ws_rpc(&rpc_id);
                WsRpcOutcome::err("remote workspace tool call timed out")
            }
        }
    }
}
