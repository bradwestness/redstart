//! Host B remote-agent tunnel registry (`RemoteTunnelHostRegistry`), per-session MCP token
//! bindings, global session ownership table, and `0o700` isolated scratch directory lifecycle.
//!
//! All registry indexes live inside [`TunnelRegistryWorld`] behind a single leaf mutex (never
//! nested with [`HostTunnelCore`] or held across filesystem I/O), and all per-session ACP routing
//! tables live inside [`TunnelRoutingState`] behind one per-session leaf mutex.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::task::JoinHandle;

use crate::agent::AgentHandle;
use crate::remote_tunnel_host_core::HostTunnelCore;
use crate::remote_tunnel_host_mcp::spawn_agent_stdout_forwarder;
use crate::remote_tunnel_proto::REMOTE_WS_SYSTEM_PROMPT;
use crate::remote_tunnel_registry_world::{
    InsertTunnelResult, PendingTunnelReq, TunnelRegistryWorld, TunnelRoutingState,
};

enum ForwarderSlot {
    Unset,
    Running(JoinHandle<()>),
    Closed,
}

pub(crate) struct ForwarderContext {
    pub(crate) agent: AgentHandle,
    pub(crate) core: HostTunnelCore,
    pub(crate) registry: RemoteTunnelHostRegistry,
    pub(crate) tunnel_id: String,
    pub(crate) instance_id: u64,
    routing: Arc<Mutex<TunnelRoutingState>>,
}

impl ForwarderContext {
    pub(crate) fn take_pending_req(&self, wire_id: &str) -> Option<PendingTunnelReq> {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_pending_req(wire_id)
    }

    pub(crate) fn insert_forwarded_agent_req(&self, id: &Value) {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert_forwarded_agent_req(id);
    }

    pub(crate) fn clear_routing(&self) {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

pub(crate) struct HostTunnelSession {
    pub(crate) instance_id: u64,
    pub(crate) tunnel_id: String,
    pub(crate) agent_id: String,
    pub(crate) wire_prefix: String,
    pub(crate) owner_principal: String,
    pub(crate) core: HostTunnelCore,
    pub(crate) agent: AgentHandle,
    pub(crate) scratch_dir: PathBuf,
    routing: Arc<Mutex<TunnelRoutingState>>,
    forwarder: Mutex<ForwarderSlot>,
}

impl HostTunnelSession {
    pub(crate) fn register_pending_req(
        &self,
        orig_id: Value,
        create_mcp_token: Option<String>,
        is_session_list: bool,
    ) -> String {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .register_pending_req(
                &self.wire_prefix,
                orig_id,
                create_mcp_token,
                is_session_list,
            )
    }

    pub(crate) fn remove_pending_req(&self, wire_id: &str) -> Option<PendingTunnelReq> {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_pending_req(wire_id)
    }

    pub(crate) fn take_forwarded_agent_req(&self, id: &Value) -> bool {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_forwarded_agent_req(id)
    }

    fn install_forwarder(&self, handle: JoinHandle<()>) {
        let abort_handle = {
            let mut slot = self
                .forwarder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match *slot {
                ForwarderSlot::Unset => {
                    *slot = ForwarderSlot::Running(handle);
                    None
                }
                ForwarderSlot::Running(_) | ForwarderSlot::Closed => Some(handle),
            }
        };
        if let Some(handle) = abort_handle {
            handle.abort();
        }
    }

    fn abort_forwarder(&self) {
        let prev = {
            let mut slot = self
                .forwarder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::replace(&mut *slot, ForwarderSlot::Closed)
        };
        if let ForwarderSlot::Running(handle) = prev {
            handle.abort();
        }
    }

    pub(crate) fn teardown(&self) {
        self.teardown_inner(true);
    }

    fn teardown_after_core_closed(&self) {
        self.teardown_inner(false);
    }

    fn teardown_inner(&self, close_core: bool) {
        if close_core {
            self.core.close_and_fail_pending("remote tunnel closed");
        }
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.abort_forwarder();
        let _ = std::fs::remove_dir_all(&self.scratch_dir);
    }
}

impl Drop for HostTunnelSession {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// Server-wide registry of active Host B remote-agent tunnels, per-session MCP tokens,
/// and global `session_id -> tunnel_id` ownership to prevent cross-tunnel leakage.
#[derive(Clone, Default)]
pub struct RemoteTunnelHostRegistry {
    world: Arc<Mutex<TunnelRegistryWorld<Arc<HostTunnelSession>>>>,
}

impl RemoteTunnelHostRegistry {
    pub(crate) fn resolve_mcp_token(
        &self,
        token: &str,
    ) -> Option<(Arc<HostTunnelSession>, Option<String>)> {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .resolve_mcp_token(token)
    }

    /// Mints and binds a loopback MCP token for `session`. Returns `None` if `session` was
    /// already expired or replaced so stale/orphaned tokens are never inserted.
    pub(crate) fn issue_mcp_token(
        &self,
        session: &HostTunnelSession,
        session_id: Option<String>,
    ) -> Option<String> {
        let token = random_hex_24();
        let issued = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .issue_mcp_token(
                &session.tunnel_id,
                session.instance_id,
                token.clone(),
                session_id,
            );
        issued.then_some(token)
    }

    pub(crate) fn bind_mcp_token_session(&self, token: &str, session_id: String) {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .bind_mcp_token_session(token, session_id);
    }

    pub(crate) fn claim_session_owner(
        &self,
        tunnel_id: &str,
        instance_id: u64,
        session_id: &str,
    ) -> bool {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .claim_session_owner(tunnel_id, instance_id, session_id)
    }

    pub(crate) fn is_session_owned_by(
        &self,
        tunnel_id: &str,
        instance_id: u64,
        session_id: &str,
    ) -> bool {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_session_owned_by(tunnel_id, instance_id, session_id)
    }

    pub(crate) fn filter_session_list_response(
        &self,
        tunnel_id: &str,
        instance_id: u64,
        val: &mut Value,
    ) {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .filter_session_list_response(tunnel_id, instance_id, val);
    }

    pub(crate) fn get_or_create(
        &self,
        tunnel_id: &str,
        agent_id: &str,
        owner_principal: &str,
        agent: AgentHandle,
    ) -> Result<Arc<HostTunnelSession>, String> {
        for _ in 0..8 {
            let (existing, has_capacity) = {
                let world = self
                    .world
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (world.lookup_tunnel(tunnel_id), world.has_capacity_for_new())
            };

            if let Some((inst_id, existing)) = existing {
                if !existing.core.is_closed() {
                    return validate_existing_tunnel(existing, agent_id, owner_principal);
                }
                let removed = self
                    .world
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove_if_instance(tunnel_id, inst_id);
                if let Some(stale) = removed {
                    stale.teardown_after_core_closed();
                }
                continue;
            }

            if !has_capacity {
                return Err("maximum concurrent remote agent tunnels reached".to_owned());
            }

            let scratch_dir = create_scratch_dir()?;
            let instance_id = self
                .world
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .allocate_instance_id();
            let core = HostTunnelCore::new(tunnel_id, agent_id);
            let routing = Arc::new(Mutex::new(TunnelRoutingState::default()));
            let session = Arc::new(HostTunnelSession {
                instance_id,
                tunnel_id: tunnel_id.to_owned(),
                agent_id: agent_id.to_owned(),
                wire_prefix: random_hex_8(),
                owner_principal: owner_principal.to_owned(),
                core: core.clone(),
                agent: agent.clone(),
                scratch_dir,
                routing: Arc::clone(&routing),
                forwarder: Mutex::new(ForwarderSlot::Unset),
            });

            let inserted = self
                .world
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert_if_absent(tunnel_id, instance_id, Arc::clone(&session));

            match inserted {
                InsertTunnelResult::Inserted => {
                    let handle = spawn_agent_stdout_forwarder(ForwarderContext {
                        agent,
                        core,
                        registry: self.clone(),
                        tunnel_id: tunnel_id.to_owned(),
                        instance_id,
                        routing,
                    });
                    session.install_forwarder(handle);
                    return Ok(session);
                }
                InsertTunnelResult::CapacityFull => {
                    // Dropping `session` removes its unused scratch dir via `Drop`.
                    return Err("maximum concurrent remote agent tunnels reached".to_owned());
                }
                InsertTunnelResult::AlreadyExists => {
                    // Another concurrent caller registered `tunnel_id`; drop our unused
                    // `session` (cleaning its scratch dir) and validate the winning entry.
                }
            }
        }
        Err("concurrent remote tunnel lifecycle conflict; please retry".to_owned())
    }

    pub(crate) fn expire_if_disconnected(
        &self,
        tunnel_id: &str,
        session: &Arc<HostTunnelSession>,
        link_gen: u64,
    ) -> bool {
        let is_current = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_current_instance(tunnel_id, session.instance_id);
        if !is_current {
            return false;
        }
        if !session
            .core
            .expire_if_still_disconnected(link_gen, "remote tunnel reconnect grace expired")
        {
            return false;
        }
        let removed = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_if_instance(tunnel_id, session.instance_id);
        if let Some(expired) = removed {
            expired.teardown_after_core_closed();
            return true;
        }
        false
    }

    /// Closes and removes the tunnel session matching `(tunnel_id, instance_id)` when Host B's
    /// local ACP child process restarts, notifying Host A with `TunnelFrame::Error` so it
    /// reconnects fresh.
    pub(crate) fn expire_on_agent_restart(
        &self,
        tunnel_id: &str,
        instance_id: u64,
        core: &HostTunnelCore,
        reason: &str,
    ) {
        core.close_with_error("agent_restarted", reason);
        let removed = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_if_instance(tunnel_id, instance_id);
        if let Some(expired) = removed {
            expired.teardown_after_core_closed();
        }
    }
}

fn validate_existing_tunnel(
    existing: Arc<HostTunnelSession>,
    agent_id: &str,
    owner_principal: &str,
) -> Result<Arc<HostTunnelSession>, String> {
    if existing.agent_id != agent_id {
        return Err("tunnel_id already bound to a different agent".to_owned());
    }
    if existing.owner_principal != owner_principal {
        return Err("tunnel_id belongs to a different principal".to_owned());
    }
    Ok(existing)
}

fn create_scratch_dir() -> Result<PathBuf, String> {
    let nonce = random_hex_16();
    let dir = std::env::temp_dir().join(format!("redstart-rws-{nonce}"));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&dir)
        .map_err(|err| format!("failed creating isolated scratch dir: {err}"))?;
    let _ = std::fs::write(
        dir.join("README.txt"),
        format!("{REMOTE_WS_SYSTEM_PROMPT}\n"),
    );
    Ok(dir)
}

fn random_hex_8() -> String {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    format!("{:016x}", u64::from_le_bytes(bytes))
}

fn random_hex_16() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn random_hex_24() -> String {
    let mut bytes = [0u8; 24];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(48);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
