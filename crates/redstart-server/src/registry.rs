use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use crate::agent::AgentHandle;
pub use crate::agent_discovery::discover_local_agents;
pub use crate::registry_types::{AgentActiveTurn, AgentDescriptor, AgentSpec, AgentsResponse};

const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Default)]
struct RegistryHooks {
    indexer_tx: Option<crate::indexer::IndexerHandle>,
    phone_action_tx: Option<broadcast::Sender<String>>,
    push_dispatcher: Option<crate::push_dispatch::PushDispatcher>,
    ctx_tokens: Option<crate::mcp_context_tokens::McpContextTokenStore>,
}

impl RegistryHooks {
    fn apply(&self, id: &str, handle: &AgentHandle) {
        if let Some(ref tx) = self.indexer_tx {
            handle.attach_indexer(tx.clone());
        }
        if let Some(ref tx) = self.phone_action_tx {
            handle.interactive().set_phone_action_tx(tx.clone());
        }
        if let Some(ref push) = self.push_dispatcher {
            handle.interactive().set_push_dispatcher(push.clone());
        }
        if let Some(ref store) = self.ctx_tokens {
            handle.attach_ctx_tokens(id.to_owned(), store.clone());
        }
    }
}

/// Manages one or more named ACP agent subprocesses with lazy spawning for secondary agents
/// and optional live auto-discovery of newly installed ACP CLIs.
#[derive(Clone)]
pub struct AgentRegistry {
    default_id: String,
    auto_discover: bool,
    pub(crate) default_cwd: Option<PathBuf>,
    specs: Arc<Mutex<Vec<AgentSpec>>>,
    pub(crate) remote_specs: crate::remote_agent_catalog::RemoteAgentStore,
    handles: Arc<Mutex<HashMap<String, AgentHandle>>>,
    last_discover: Arc<Mutex<Option<Instant>>>,
    hooks: Arc<Mutex<RegistryHooks>>,
    catalog_rev: crate::catalog_rev::CatalogRevClock,
}

impl AgentRegistry {
    fn build_with_default(
        default_id: String,
        default_handle: AgentHandle,
        specs: Vec<AgentSpec>,
        auto_discover: bool,
        default_cwd: Option<PathBuf>,
        last_discover: Option<Instant>,
    ) -> Self {
        let catalog_rev = crate::catalog_rev::CatalogRevClock::new();
        default_handle
            .interactive()
            .set_agent_id(default_id.clone());
        default_handle.attach_catalog_rev(catalog_rev.clone());
        Self {
            default_id: default_id.clone(),
            auto_discover,
            default_cwd,
            specs: Arc::new(Mutex::new(specs)),
            remote_specs: crate::remote_agent_catalog::RemoteAgentStore::default(),
            handles: Arc::new(Mutex::new(HashMap::from([(default_id, default_handle)]))),
            last_discover: Arc::new(Mutex::new(last_discover)),
            hooks: Arc::new(Mutex::new(RegistryHooks::default())),
            catalog_rev,
        }
    }

    /// Creates a registry from a single already-spawned `AgentHandle` (preserves backwards compatibility).
    #[must_use]
    pub fn single(id: impl Into<String>, label: impl Into<String>, handle: AgentHandle) -> Self {
        let id = id.into().to_ascii_lowercase();
        let spec = AgentSpec {
            id: id.clone(),
            label: label.into(),
            command: id.clone(),
            args: Vec::new(),
            cwd: None,
        };
        Self::build_with_default(id, handle, vec![spec], false, None, None)
    }

    /// Creates a multi-agent registry and eagerly spawns the default (first) agent.
    #[must_use]
    pub fn from_specs(
        mut specs: Vec<AgentSpec>,
        auto_discover: bool,
        default_cwd: Option<PathBuf>,
    ) -> Self {
        assert!(
            !specs.is_empty(),
            "AgentRegistry requires at least one AgentSpec"
        );
        for spec in &mut specs {
            spec.id = spec.id.to_ascii_lowercase();
        }
        let default_spec = &specs[0];
        let default_id = default_spec.id.clone();
        let default_handle = AgentHandle::spawn_with_id(
            Some(default_id.clone()),
            default_spec.command.clone(),
            default_spec.args.clone(),
            default_spec.cwd.clone(),
        );
        Self::build_with_default(
            default_id,
            default_handle,
            specs,
            auto_discover,
            default_cwd,
            Some(Instant::now()),
        )
    }

    /// Returns the host-wide strictly monotonic session catalog revision clock.
    #[must_use]
    pub fn catalog_rev(&self) -> &crate::catalog_rev::CatalogRevClock {
        &self.catalog_rev
    }

    fn lock_handles(&self) -> std::sync::MutexGuard<'_, HashMap<String, AgentHandle>> {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_specs(&self) -> std::sync::MutexGuard<'_, Vec<AgentSpec>> {
        self.specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn attach_hook(
        &self,
        set: impl FnOnce(&mut RegistryHooks),
        apply: impl Fn(&str, &AgentHandle),
    ) {
        set(&mut self
            .hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner));
        for (id, handle) in self.lock_handles().iter() {
            apply(id, handle);
        }
    }

    /// Attaches the sequential SQLite indexer to all current and future spawned agent handles.
    pub fn attach_indexer(&self, tx: &crate::indexer::IndexerHandle) {
        self.attach_hook(
            |h| h.indexer_tx = Some(tx.clone()),
            |_, handle| handle.attach_indexer(tx.clone()),
        );
    }

    /// Attaches the server's host-wide `redstart/phone_action` broadcast sender to all current and
    /// future spawned agent handles so cross-agent attention updates reach every connected client.
    pub fn attach_phone_action(&self, tx: &broadcast::Sender<String>) {
        self.attach_hook(
            |h| h.phone_action_tx = Some(tx.clone()),
            |id, handle| {
                handle.interactive().set_agent_id(id.to_owned());
                handle.interactive().set_phone_action_tx(tx.clone());
            },
        );
    }

    /// Attaches the background push dispatcher to all current and future spawned agent handles.
    pub fn attach_push_dispatcher(&self, push: &crate::push_dispatch::PushDispatcher) {
        self.attach_hook(
            |h| h.push_dispatcher = Some(push.clone()),
            |_, handle| handle.interactive().set_push_dispatcher(push.clone()),
        );
    }

    /// Attaches the per-session MCP correlation token store to all current and future agent handles.
    pub fn attach_ctx_tokens(&self, store: &crate::mcp_context_tokens::McpContextTokenStore) {
        self.attach_hook(
            |h| h.ctx_tokens = Some(store.clone()),
            |id, handle| handle.attach_ctx_tokens(id.to_owned(), store.clone()),
        );
    }

    /// Returns an already-spawned handle for `id` without lazily starting a new subprocess.
    #[must_use]
    pub fn get_running(&self, id: &str) -> Option<AgentHandle> {
        self.lock_handles().get(&id.to_ascii_lowercase()).cloned()
    }

    /// Returns `(agent_id, display_label, handle)` for every currently spawned agent handle.
    #[must_use]
    pub fn running_handles_with_labels(&self) -> Vec<(String, String, AgentHandle)> {
        let mut labels: HashMap<String, String> = self
            .lock_specs()
            .iter()
            .map(|s| (s.id.clone(), s.label.clone()))
            .collect();
        self.remote_specs.insert_labels(&mut labels);
        self.lock_handles()
            .iter()
            .map(|(id, h)| {
                (
                    id.clone(),
                    labels.get(id).cloned().unwrap_or_else(|| id.clone()),
                    h.clone(),
                )
            })
            .collect()
    }

    /// Looks up the human-readable label for `agent_id` (falling back to `agent_id`).
    #[must_use]
    pub fn label_for_agent(&self, agent_id: &str) -> String {
        let key = agent_id.to_ascii_lowercase();
        self.lock_specs()
            .iter()
            .find(|s| s.id == key)
            .map(|s| s.label.clone())
            .or_else(|| self.remote_specs.find(&key).map(|r| r.label))
            .unwrap_or(key)
    }

    fn refresh_discovered(&self, force: bool) {
        if !self.auto_discover {
            return;
        }
        let mut last = self
            .last_discover
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !force
            && let Some(prev) = *last
            && prev.elapsed() < DISCOVERY_CACHE_TTL
        {
            return;
        }
        *last = Some(Instant::now());
        drop(last);
        let discovered = discover_local_agents(self.default_cwd.as_ref());
        let mut specs_guard = self.lock_specs();
        for spec in discovered {
            if !specs_guard.iter().any(|existing| existing.id == spec.id) {
                specs_guard.push(spec);
            }
        }
    }

    /// Returns the default agent ID.
    #[must_use]
    pub fn default_id(&self) -> &str {
        &self.default_id
    }

    /// Returns the default agent handle.
    #[must_use]
    pub fn default_agent(&self) -> AgentHandle {
        self.get_or_spawn(&self.default_id)
            .expect("default agent must always exist in registry")
    }

    /// Returns an existing handle for `id` or lazily spawns it if configured (or newly discovered).
    #[must_use]
    pub fn get_or_spawn(&self, id: &str) -> Option<AgentHandle> {
        let key = id.to_ascii_lowercase();
        if let Some(existing) = self.lock_handles().get(&key).cloned() {
            return Some(existing);
        }
        self.refresh_discovered(false);
        let local_spec = self.lock_specs().iter().find(|s| s.id == key).cloned();
        let remote_spec = local_spec
            .is_none()
            .then(|| self.remote_specs.find(&key))
            .flatten();
        if local_spec.is_none() && remote_spec.is_none() {
            return None;
        }
        let mut guard = self.lock_handles();
        if let Some(existing) = guard.get(&key) {
            return Some(existing.clone());
        }
        let handle = match (local_spec, remote_spec) {
            (Some(s), _) => AgentHandle::spawn_with_id(Some(key.clone()), s.command, s.args, s.cwd),
            (None, Some(r)) => AgentHandle::spawn_remote_tunnel(r),
            (None, None) => return None,
        };
        handle.interactive().set_agent_id(key.clone());
        handle.attach_catalog_rev(self.catalog_rev.clone());
        self.hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .apply(&key, &handle);
        guard.insert(key, handle.clone());
        Some(handle)
    }

    /// Resolves and lazily spawns ONLY a local agent from `self.specs` (never a remote tunnel).
    #[must_use]
    pub fn get_or_spawn_local(&self, id: &str) -> Option<AgentHandle> {
        let key = id.to_ascii_lowercase();
        self.refresh_discovered(false);
        if !self.lock_specs().iter().any(|s| s.id == key) {
            return None;
        }
        self.get_or_spawn(&key)
    }

    pub fn sync_remote_agents(&self, specs: Vec<crate::remote_agent_catalog::RemoteAgentSpec>) {
        self.remote_specs.replace(specs);
        self.prune_removed_remote_handles();
    }

    pub(crate) fn prune_removed_remote_handles(&self) {
        let mut keep = self.remote_specs.ids();
        keep.extend(self.lock_specs().iter().map(|s| s.id.clone()));
        let mut removed = Vec::new();
        self.lock_handles().retain(|k, h| {
            keep.contains(k) || {
                removed.push(h.clone());
                false
            }
        });
        for h in removed {
            h.shutdown();
        }
    }

    #[must_use]
    pub fn is_remote_agent(&self, id: &str) -> bool {
        self.remote_specs.contains(&id.to_ascii_lowercase())
    }

    /// Returns whether the default agent is currently running.
    #[must_use]
    pub fn is_default_running(&self) -> bool {
        self.lock_handles()
            .get(&self.default_id)
            .is_some_and(AgentHandle::is_running)
    }

    /// Returns a snapshot of all configured and discovered agent specs.
    #[must_use]
    pub fn list_specs(&self) -> Vec<AgentSpec> {
        self.refresh_discovered(false);
        self.lock_specs().clone()
    }

    /// Returns metadata for all configured and discovered agents, suitable for `GET /agents`.
    #[must_use]
    pub fn list_agents(&self) -> AgentsResponse {
        self.refresh_discovered(false);
        let specs_snapshot = self.lock_specs().clone();
        let guard = self.lock_handles();
        let mut agents: Vec<AgentDescriptor> = specs_snapshot
            .iter()
            .map(|spec| {
                let handle = guard.get(&spec.id);
                AgentDescriptor {
                    id: spec.id.clone(),
                    label: spec.label.clone(),
                    command: spec.command_summary(),
                    running: handle.is_some_and(AgentHandle::is_running),
                    ws_path: format!("/acp/{}", spec.id),
                    latest_seq: handle.map_or(0, AgentHandle::latest_seq),
                    remote_host_id: None,
                    remote_host_name: None,
                    remote_agent_id: None,
                }
            })
            .collect();
        self.remote_specs.append_descriptors(&mut agents, &guard);
        AgentsResponse {
            default: self.default_id.clone(),
            agents,
        }
    }

    /// Returns all currently in-flight prompt turns across spawned agent processes.
    #[must_use]
    pub fn active_turns(&self) -> Vec<AgentActiveTurn> {
        let mut out = Vec::new();
        for (agent_id, handle) in self.lock_handles().iter() {
            for turn in handle.active_turns() {
                out.push(AgentActiveTurn {
                    agent_id: agent_id.clone(),
                    session_id: turn.session_id,
                    label: turn.label,
                    started_at: turn.started_at,
                });
            }
        }
        out
    }

    fn any_handle(&self, pred: impl Fn(&AgentHandle) -> bool) -> bool {
        self.lock_handles().values().any(pred)
    }
    #[must_use]
    pub fn has_active_turn(&self, sid: &str) -> bool {
        self.any_handle(|h| h.has_active_turn(sid))
    }

    #[must_use]
    pub fn has_active_load(&self, sid: &str) -> bool {
        self.any_handle(|h| h.has_active_load(sid))
    }

    #[must_use]
    pub fn is_session_live(&self, sid: &str) -> bool {
        self.any_handle(|h| h.is_session_live(sid))
    }
    /// Shuts down all spawned agent processes.
    pub fn shutdown_all(&self) {
        for handle in self.lock_handles().values() {
            handle.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_agent_specs() {
        let spec = AgentSpec::parse_cli("qwen:Qwen Code=qwen --acp", None).expect("valid spec");
        assert_eq!(spec.id, "qwen");
        assert_eq!(spec.label, "Qwen Code");
        assert_eq!(spec.command, "qwen");
        assert_eq!(spec.args, vec!["--acp"]);
        let simple = AgentSpec::parse_cli("agy=agy acp", None).expect("valid simple spec");
        assert_eq!(simple.id, "agy");
        assert_eq!(simple.label, "agy");
        assert_eq!(simple.command_summary(), "agy acp");
    }
}
