//! Small ACP agent helper primitives (`PendingInitGuard` and `read_bounded_line_lossy` re-export).
//!
//! Per-agent protocol caches (`InitWorldState`, `PendingRpcWorldState`, `ReplayRingWorldState`,
//! and `auto_auth_done_gen`) now live inside [`crate::agent_protocol_world::AgentProtocolWorld`]
//! under [`crate::agent_session_actor::AgentSessionActor`]'s single leaf lock.

pub(crate) use crate::agent_rpc_waiter::read_bounded_line_lossy;

/// RAII guard cancelling a coalesced `initialize` reservation if dropped before completion.
pub(crate) struct PendingInitGuard<'a> {
    agent: &'a crate::agent::AgentHandle,
    init_id: String,
    armed: bool,
}

impl<'a> PendingInitGuard<'a> {
    pub(crate) fn new(agent: &'a crate::agent::AgentHandle, init_id: String) -> Self {
        Self {
            agent,
            init_id,
            armed: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingInitGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.agent.cancel_pending_init(&self.init_id);
        }
    }
}
