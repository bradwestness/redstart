//! Pure synchronous single-writer state machines for Host B remote-agent tunnels:
//! - [`TunnelRegistryWorld`]: owns active tunnels, per-tunnel and global MCP token bindings, and
//!   per-tunnel + global FIFO-bounded `session_id -> tunnel_id` ownership under one leaf lock
//!   (zero lock nesting, zero blocking I/O).
//! - [`TunnelRoutingState`]: owns a tunnel session's per-wire-request table, outbound sequence
//!   counter, and forwarded agent-to-client request IDs under one leaf lock.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;

pub(crate) const MAX_ACTIVE_HOST_TUNNELS: usize = 32;
pub(crate) const MAX_PENDING_TUNNEL_REQS: usize = 128;
pub(crate) const MAX_FORWARDED_AGENT_REQS: usize = 256;
pub(crate) const MAX_MCP_TOKENS_PER_TUNNEL: usize = 64;
pub(crate) const MAX_GLOBAL_SESSION_OWNERS: usize = 512;
pub(crate) const MAX_OWNED_SESSIONS_PER_TUNNEL: usize = 64;
pub(crate) const REMOTE_TUNNEL_RPC_PREFIX: &str = "rt-";

pub(crate) struct PendingTunnelReq {
    pub(crate) orig_id: Value,
    pub(crate) create_mcp_token: Option<String>,
    pub(crate) is_session_list: bool,
}

#[derive(Default)]
struct ForwardedAgentReqs {
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl ForwardedAgentReqs {
    fn insert(&mut self, id: &Value) {
        if id.is_null() {
            return;
        }
        let key = canonical_rpc_id_key(id);
        if self.set.contains(&key) {
            return;
        }
        while self.order.len() >= MAX_FORWARDED_AGENT_REQS {
            if let Some(evict) = self.order.pop_front() {
                self.set.remove(&evict);
            }
        }
        self.set.insert(key.clone());
        self.order.push_back(key);
    }

    fn take(&mut self, id: &Value) -> bool {
        if id.is_null() {
            return false;
        }
        let key = canonical_rpc_id_key(id);
        if self.set.remove(&key) {
            self.order.retain(|k| k != &key);
            true
        } else {
            false
        }
    }

    fn clear(&mut self) {
        self.order.clear();
        self.set.clear();
    }
}

fn canonical_rpc_id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

/// Consolidated per-tunnel ACP routing state (replaces separate request-map mutexes + atomic seq).
pub(crate) struct TunnelRoutingState {
    req_seq: u64,
    pending_order: VecDeque<String>,
    pending_reqs: HashMap<String, PendingTunnelReq>,
    forwarded_agent_reqs: ForwardedAgentReqs,
}

impl Default for TunnelRoutingState {
    fn default() -> Self {
        Self {
            req_seq: 1,
            pending_order: VecDeque::new(),
            pending_reqs: HashMap::new(),
            forwarded_agent_reqs: ForwardedAgentReqs::default(),
        }
    }
}

impl TunnelRoutingState {
    /// Allocates the next unique wire request ID (`rt-<prefix>-<seq>`) and records the pending
    /// request with deterministic FIFO eviction when `MAX_PENDING_TUNNEL_REQS` is reached.
    pub(crate) fn register_pending_req(
        &mut self,
        wire_prefix: &str,
        orig_id: Value,
        create_mcp_token: Option<String>,
        is_session_list: bool,
    ) -> String {
        let seq = self.req_seq;
        self.req_seq = self.req_seq.wrapping_add(1);
        let wire_id = format!("{REMOTE_TUNNEL_RPC_PREFIX}{wire_prefix}-{seq}");
        while self.pending_reqs.len() >= MAX_PENDING_TUNNEL_REQS {
            if let Some(evict) = self.pending_order.pop_front() {
                self.pending_reqs.remove(&evict);
            } else {
                break;
            }
        }
        self.pending_order.push_back(wire_id.clone());
        self.pending_reqs.insert(
            wire_id.clone(),
            PendingTunnelReq {
                orig_id,
                create_mcp_token,
                is_session_list,
            },
        );
        wire_id
    }

    /// Removes and returns a pending request by wire ID (keeping `pending_order` consistent).
    pub(crate) fn remove_pending_req(&mut self, wire_id: &str) -> Option<PendingTunnelReq> {
        let removed = self.pending_reqs.remove(wire_id)?;
        self.pending_order.retain(|id| id != wire_id);
        Some(removed)
    }

    pub(crate) fn insert_forwarded_agent_req(&mut self, id: &Value) {
        self.forwarded_agent_reqs.insert(id);
    }

    pub(crate) fn take_forwarded_agent_req(&mut self, id: &Value) -> bool {
        self.forwarded_agent_reqs.take(id)
    }

    pub(crate) fn clear(&mut self) {
        self.pending_order.clear();
        self.pending_reqs.clear();
        self.forwarded_agent_reqs.clear();
    }
}

struct RegisteredTunnel<S> {
    instance_id: u64,
    session: S,
    mcp_tokens: VecDeque<String>,
    owned_sessions: VecDeque<String>,
}

struct McpTokenBinding {
    tunnel: String,
    instance: u64,
    session: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InsertTunnelResult {
    Inserted,
    AlreadyExists,
    CapacityFull,
}

/// Single-writer pure state machine owning all active Host B remote tunnels, per-tunnel MCP
/// token bindings, and FIFO-bounded global `session_id -> tunnel_id` ownership.
pub(crate) struct TunnelRegistryWorld<S> {
    next_instance_id: u64,
    max_tunnels: usize,
    tunnels: HashMap<String, RegisteredTunnel<S>>,
    by_mcp_token: HashMap<String, McpTokenBinding>,
    session_owners: HashMap<String, String>,
    session_owner_order: VecDeque<String>,
}

impl<S> Default for TunnelRegistryWorld<S> {
    fn default() -> Self {
        Self::new(MAX_ACTIVE_HOST_TUNNELS)
    }
}

impl<S> TunnelRegistryWorld<S> {
    #[must_use]
    pub(crate) fn new(max_tunnels: usize) -> Self {
        Self {
            next_instance_id: 0,
            max_tunnels,
            tunnels: HashMap::new(),
            by_mcp_token: HashMap::new(),
            session_owners: HashMap::new(),
            session_owner_order: VecDeque::new(),
        }
    }

    pub(crate) fn allocate_instance_id(&mut self) -> u64 {
        self.next_instance_id = self.next_instance_id.wrapping_add(1).max(1);
        self.next_instance_id
    }

    #[must_use]
    pub(crate) fn has_capacity_for_new(&self) -> bool {
        self.tunnels.len() < self.max_tunnels
    }

    #[must_use]
    pub(crate) fn is_current_instance(&self, tunnel_id: &str, instance_id: u64) -> bool {
        self.tunnels
            .get(tunnel_id)
            .is_some_and(|entry| entry.instance_id == instance_id)
    }

    /// Atomically binds a newly generated MCP token to an active tunnel instance.
    /// Returns `false` (leaving `by_mcp_token` untouched) if the tunnel was already expired or
    /// replaced, preventing orphaned tokens after teardown.
    pub(crate) fn issue_mcp_token(
        &mut self,
        tunnel_id: &str,
        instance_id: u64,
        token: String,
        session_id: Option<String>,
    ) -> bool {
        let Some(entry) = self.tunnels.get_mut(tunnel_id) else {
            return false;
        };
        if entry.instance_id != instance_id {
            return false;
        }
        while entry.mcp_tokens.len() >= MAX_MCP_TOKENS_PER_TUNNEL {
            if let Some(evicted) = entry.mcp_tokens.pop_front() {
                self.by_mcp_token.remove(&evicted);
            }
        }
        entry.mcp_tokens.push_back(token.clone());
        self.by_mcp_token.insert(
            token,
            McpTokenBinding {
                tunnel: tunnel_id.to_owned(),
                instance: instance_id,
                session: session_id,
            },
        );
        true
    }

    pub(crate) fn bind_mcp_token_session(&mut self, token: &str, session_id: String) {
        if let Some(binding) = self.by_mcp_token.get_mut(token) {
            binding.session = Some(session_id);
        }
    }

    /// Claims ownership of `session_id` for an active tunnel instance with consistent FIFO
    /// eviction at both `MAX_OWNED_SESSIONS_PER_TUNNEL` and `MAX_GLOBAL_SESSION_OWNERS`.
    pub(crate) fn claim_session_owner(
        &mut self,
        tunnel_id: &str,
        instance_id: u64,
        session_id: &str,
    ) -> bool {
        if !self.is_current_instance(tunnel_id, instance_id) {
            return false;
        }
        if let Some(existing) = self.session_owners.get(session_id) {
            return existing == tunnel_id;
        }
        if let Some(entry) = self.tunnels.get_mut(tunnel_id) {
            while entry.owned_sessions.len() >= MAX_OWNED_SESSIONS_PER_TUNNEL {
                let Some(evict) = entry.owned_sessions.pop_front() else {
                    break;
                };
                if self
                    .session_owners
                    .get(&evict)
                    .is_some_and(|tid| tid == tunnel_id)
                {
                    self.session_owners.remove(&evict);
                    self.session_owner_order.retain(|sid| sid != &evict);
                }
            }
        }
        while self.session_owners.len() >= MAX_GLOBAL_SESSION_OWNERS {
            let Some(evict) = self.session_owner_order.pop_front() else {
                break;
            };
            if let Some(old_tid) = self.session_owners.remove(&evict)
                && let Some(old_entry) = self.tunnels.get_mut(&old_tid)
            {
                old_entry.owned_sessions.retain(|sid| sid != &evict);
            }
        }
        if let Some(entry) = self.tunnels.get_mut(tunnel_id) {
            entry.owned_sessions.push_back(session_id.to_owned());
        }
        self.session_owners
            .insert(session_id.to_owned(), tunnel_id.to_owned());
        self.session_owner_order.push_back(session_id.to_owned());
        true
    }

    #[must_use]
    pub(crate) fn is_session_owned_by(
        &self,
        tunnel_id: &str,
        instance_id: u64,
        session_id: &str,
    ) -> bool {
        self.is_current_instance(tunnel_id, instance_id)
            && self
                .session_owners
                .get(session_id)
                .is_some_and(|owner| owner == tunnel_id)
    }

    /// Filters a `session/list` response in place so a remote tunnel only sees sessions owned by
    /// its active `(tunnel_id, instance_id)`.
    pub(crate) fn filter_session_list_response(
        &self,
        tunnel_id: &str,
        instance_id: u64,
        val: &mut Value,
    ) {
        let Some(res_obj) = val.get_mut("result").and_then(Value::as_object_mut) else {
            return;
        };
        let has_owned = self.tunnels.get(tunnel_id).is_some_and(|entry| {
            entry.instance_id == instance_id && !entry.owned_sessions.is_empty()
        });
        let mut filtered = false;
        if let Some(sessions) = res_obj.get_mut("sessions").and_then(Value::as_array_mut) {
            let before = sessions.len();
            sessions.retain(|entry| {
                entry
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .is_some_and(|sid| self.is_session_owned_by(tunnel_id, instance_id, sid))
            });
            filtered = sessions.len() != before;
        }
        if filtered || !has_owned {
            res_obj.remove("nextCursor");
        }
    }

    /// Atomically removes the tunnel matching `(tunnel_id, instance_id)` along with all of its
    /// MCP token bindings and global session ownership entries.
    pub(crate) fn remove_if_instance(&mut self, tunnel_id: &str, instance_id: u64) -> Option<S> {
        if !self.is_current_instance(tunnel_id, instance_id) {
            return None;
        }
        let removed = self.tunnels.remove(tunnel_id)?;
        for tok in removed.mcp_tokens {
            self.by_mcp_token.remove(&tok);
        }
        self.session_owners.retain(|_, tid| tid != tunnel_id);
        self.session_owner_order
            .retain(|sid| self.session_owners.contains_key(sid));
        Some(removed.session)
    }
}

impl<S: Clone> TunnelRegistryWorld<S> {
    #[must_use]
    pub(crate) fn lookup_tunnel(&self, tunnel_id: &str) -> Option<(u64, S)> {
        self.tunnels
            .get(tunnel_id)
            .map(|entry| (entry.instance_id, entry.session.clone()))
    }

    pub(crate) fn insert_if_absent(
        &mut self,
        tunnel_id: &str,
        instance_id: u64,
        session: S,
    ) -> InsertTunnelResult {
        if self.tunnels.contains_key(tunnel_id) {
            return InsertTunnelResult::AlreadyExists;
        }
        if !self.has_capacity_for_new() {
            return InsertTunnelResult::CapacityFull;
        }
        self.tunnels.insert(
            tunnel_id.to_owned(),
            RegisteredTunnel {
                instance_id,
                session,
                mcp_tokens: VecDeque::new(),
                owned_sessions: VecDeque::new(),
            },
        );
        InsertTunnelResult::Inserted
    }

    /// Atomically resolves an MCP token to its live tunnel session and optional bound session ID
    /// under a single lock, rejecting tokens belonging to expired or replaced tunnel instances.
    #[must_use]
    pub(crate) fn resolve_mcp_token(&self, token: &str) -> Option<(S, Option<String>)> {
        let binding = self.by_mcp_token.get(token)?;
        let entry = self.tunnels.get(&binding.tunnel)?;
        if entry.instance_id != binding.instance {
            return None;
        }
        Some((entry.session.clone(), binding.session.clone()))
    }
}

#[cfg(test)]
#[path = "remote_tunnel_registry_world_tests.rs"]
mod tests;
