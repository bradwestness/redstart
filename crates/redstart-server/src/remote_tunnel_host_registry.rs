//! Host B remote-agent tunnel registry (`RemoteTunnelHostRegistry`), per-session MCP token
//! bindings, global session ownership table, and `0o700` isolated scratch directory lifecycle.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::task::JoinHandle;

use crate::agent::AgentHandle;
use crate::remote_tunnel_host_core::HostTunnelCore;
use crate::remote_tunnel_host_mcp::spawn_agent_stdout_forwarder;
use crate::remote_tunnel_proto::REMOTE_WS_SYSTEM_PROMPT;

const MAX_ACTIVE_HOST_TUNNELS: usize = 32;
pub(crate) const MAX_PENDING_TUNNEL_REQS: usize = 128;
const MAX_MCP_TOKENS_PER_TUNNEL: usize = 64;

pub(crate) struct PendingTunnelReq {
    pub(crate) orig_id: Value,
    pub(crate) create_mcp_token: Option<String>,
}

#[derive(Clone)]
pub(crate) struct McpTokenBinding {
    pub(crate) tunnel_id: String,
    pub(crate) session_id: Option<String>,
}

pub(crate) struct HostTunnelSession {
    pub(crate) tunnel_id: String,
    pub(crate) wire_prefix: String,
    pub(crate) owner_principal: String,
    pub(crate) core: HostTunnelCore,
    pub(crate) agent: AgentHandle,
    pub(crate) scratch_dir: PathBuf,
    pub(crate) req_seq: AtomicU64,
    pub(crate) pending_reqs: Arc<Mutex<HashMap<String, PendingTunnelReq>>>,
    pub(crate) mcp_tokens: Mutex<Vec<String>>,
    forwarder: Mutex<Option<JoinHandle<()>>>,
}

impl HostTunnelSession {
    pub(crate) fn teardown(&self) {
        self.core.close_and_fail_pending("remote tunnel closed");
        if let Some(handle) = self
            .forwarder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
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
    by_tunnel_id: Arc<Mutex<HashMap<String, Arc<HostTunnelSession>>>>,
    by_mcp_token: Arc<Mutex<HashMap<String, McpTokenBinding>>>,
    session_owners: Arc<Mutex<HashMap<String, String>>>,
}

impl RemoteTunnelHostRegistry {
    pub(crate) fn resolve_mcp_token(
        &self,
        token: &str,
    ) -> Option<(Arc<HostTunnelSession>, Option<String>)> {
        let binding = self
            .by_mcp_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(token)
            .cloned()?;
        let session = self
            .by_tunnel_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&binding.tunnel_id)
            .cloned()?;
        Some((session, binding.session_id))
    }

    pub(crate) fn issue_mcp_token(
        &self,
        session: &HostTunnelSession,
        session_id: Option<String>,
    ) -> String {
        let token = random_hex_24();
        let evicted = {
            let mut toks = session
                .mcp_tokens
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let old = if toks.len() >= MAX_MCP_TOKENS_PER_TUNNEL {
                Some(toks.remove(0))
            } else {
                None
            };
            toks.push(token.clone());
            old
        };
        let mut map = self
            .by_mcp_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old_tok) = evicted {
            map.remove(&old_tok);
        }
        map.insert(
            token.clone(),
            McpTokenBinding {
                tunnel_id: session.tunnel_id.clone(),
                session_id,
            },
        );
        token
    }

    pub(crate) fn bind_mcp_token_session(&self, token: &str, session_id: String) {
        if let Some(binding) = self
            .by_mcp_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(token)
        {
            binding.session_id = Some(session_id);
        }
    }

    pub(crate) fn claim_session_owner(&self, tunnel_id: &str, session_id: &str) -> bool {
        let mut owners = self
            .session_owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = owners.get(session_id) {
            return existing == tunnel_id;
        }
        if owners.len() >= 512
            && let Some(evict) = owners.keys().next().cloned()
        {
            owners.remove(&evict);
        }
        owners.insert(session_id.to_owned(), tunnel_id.to_owned());
        true
    }

    pub(crate) fn is_session_owned_by(&self, tunnel_id: &str, session_id: &str) -> bool {
        self.session_owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .is_some_and(|owner| owner == tunnel_id)
    }

    pub(crate) fn get_or_create(
        &self,
        tunnel_id: &str,
        agent_id: &str,
        owner_principal: &str,
        agent: AgentHandle,
    ) -> Result<Arc<HostTunnelSession>, String> {
        let mut tunnels = self
            .by_tunnel_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = tunnels.get(tunnel_id) {
            if !existing.core.is_closed() {
                if existing.core.agent_id() != agent_id {
                    return Err("tunnel_id already bound to a different agent".to_owned());
                }
                if existing.owner_principal != owner_principal {
                    return Err("tunnel_id belongs to a different principal".to_owned());
                }
                return Ok(Arc::clone(existing));
            }
            if let Some(stale) = tunnels.remove(tunnel_id) {
                self.cleanup_session_indexes(&stale);
            }
        }
        if tunnels.len() >= MAX_ACTIVE_HOST_TUNNELS {
            return Err("maximum concurrent remote agent tunnels reached".to_owned());
        }

        let wire_prefix = random_hex_8();
        let scratch_dir = create_scratch_dir()?;
        let core = HostTunnelCore::new(tunnel_id, agent_id);
        let owned_sessions = Arc::new(Mutex::new(HashSet::new()));
        let pending_reqs = Arc::new(Mutex::new(HashMap::new()));

        let forwarder = spawn_agent_stdout_forwarder(
            agent.clone(),
            core.clone(),
            self.clone(),
            tunnel_id.to_owned(),
            Arc::clone(&owned_sessions),
            Arc::clone(&pending_reqs),
        );

        let session = Arc::new(HostTunnelSession {
            tunnel_id: tunnel_id.to_owned(),
            wire_prefix,
            owner_principal: owner_principal.to_owned(),
            core,
            agent,
            scratch_dir,
            req_seq: AtomicU64::new(1),
            pending_reqs,
            mcp_tokens: Mutex::new(Vec::new()),
            forwarder: Mutex::new(Some(forwarder)),
        });
        tunnels.insert(tunnel_id.to_owned(), Arc::clone(&session));
        Ok(session)
    }

    pub(crate) fn expire_if_disconnected(
        &self,
        tunnel_id: &str,
        session: &Arc<HostTunnelSession>,
        link_gen: u64,
    ) -> bool {
        let removed = {
            let mut tunnels = self
                .by_tunnel_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let same_entry = tunnels
                .get(tunnel_id)
                .is_some_and(|cur| Arc::ptr_eq(cur, session));
            if !same_entry {
                return false;
            }
            if !session
                .core
                .expire_if_still_disconnected(link_gen, "remote tunnel reconnect grace expired")
            {
                return false;
            }
            tunnels.remove(tunnel_id)
        };
        if let Some(expired) = removed {
            self.cleanup_session_indexes(&expired);
            expired.teardown();
            return true;
        }
        false
    }

    fn cleanup_session_indexes(&self, session: &HostTunnelSession) {
        let toks = session
            .mcp_tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut by_tok = self
            .by_mcp_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for tok in toks {
            by_tok.remove(&tok);
        }
        drop(by_tok);
        let mut owners = self
            .session_owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        owners.retain(|_, tid| tid != &session.tunnel_id);
    }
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
