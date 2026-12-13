//! Multi-agent registry ([`AgentRegistry`]) backed by single-writer [`AgentRegistryWorld`] and
//! atomic `tokio::sync::watch` [`AgentCatalogSnapshot`] publications.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, watch};

use crate::agent::AgentHandle;
pub use crate::agent_discovery::discover_local_agents;
pub use crate::registry_types::{AgentActiveTurn, AgentDescriptor, AgentSpec, AgentsResponse};
pub use crate::registry_world::AgentCatalogSnapshot;
use crate::registry_world::{AgentRegistryWorld, CommitSpawnOutcome, RegistryHooks, SpawnPlan};

const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(15);

/// Manages one or more named ACP agent subprocesses with lazy spawning for secondary agents,
/// optional live auto-discovery of newly installed ACP CLIs, and zero-lock atomic catalog
/// snapshots published over `tokio::sync::watch`.
#[derive(Clone)]
pub struct AgentRegistry {
    default_id: String,
    auto_discover: bool,
    pub(crate) default_cwd: Option<PathBuf>,
    world: Arc<Mutex<AgentRegistryWorld<AgentHandle>>>,
    discovery_gate: Arc<Mutex<()>>,
    snapshot_tx: Arc<watch::Sender<Arc<AgentCatalogSnapshot>>>,
    snapshot_rx: watch::Receiver<Arc<AgentCatalogSnapshot>>,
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
        let (world, initial_snap) =
            AgentRegistryWorld::new(default_id.clone(), default_handle, specs, last_discover);
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snap);
        Self {
            default_id,
            auto_discover,
            default_cwd,
            world: Arc::new(Mutex::new(world)),
            discovery_gate: Arc::new(Mutex::new(())),
            snapshot_tx: Arc::new(snapshot_tx),
            snapshot_rx,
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

    /// Returns the latest immutable atomic catalog snapshot without acquiring any mutex.
    #[must_use]
    pub fn catalog_snapshot(&self) -> Arc<AgentCatalogSnapshot> {
        self.snapshot_rx.borrow().clone()
    }

    /// Subscribes to atomic catalog snapshot updates published on every registry mutation.
    #[must_use]
    pub fn subscribe_catalog(&self) -> watch::Receiver<Arc<AgentCatalogSnapshot>> {
        self.snapshot_rx.clone()
    }

    fn lock_world(&self) -> std::sync::MutexGuard<'_, AgentRegistryWorld<AgentHandle>> {
        self.world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn attach_hook(
        &self,
        set: impl FnOnce(&mut RegistryHooks),
        apply: impl Fn(&str, &AgentHandle),
    ) {
        let handles = self.lock_world().update_hooks(set);
        for (id, handle) in handles {
            apply(&id, &handle);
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
        self.catalog_snapshot().get_running(id)
    }

    /// Returns `(agent_id, display_label, handle)` for every currently spawned agent handle.
    #[must_use]
    pub fn running_handles_with_labels(&self) -> Vec<(String, String, AgentHandle)> {
        self.catalog_snapshot().running_handles_with_labels()
    }

    /// Looks up the human-readable label for `agent_id` (falling back to `agent_id`).
    #[must_use]
    pub fn label_for_agent(&self, agent_id: &str) -> String {
        self.catalog_snapshot().label_for_agent(agent_id)
    }

    fn refresh_discovered(&self, force: bool) {
        if !self.auto_discover {
            return;
        }
        let requested_at = Instant::now();
        if !self
            .lock_world()
            .needs_discovery(requested_at, force, DISCOVERY_CACHE_TTL)
        {
            return;
        }
        let _gate = self
            .discovery_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.lock_world().needs_discovery_for_request(
            requested_at,
            Instant::now(),
            force,
            DISCOVERY_CACHE_TTL,
        ) {
            return;
        }
        let discovered = discover_local_agents(self.default_cwd.as_ref());
        let mut world = self.lock_world();
        if let Some(snap) = world.merge_discovered_specs(discovered, Instant::now()) {
            self.snapshot_tx.send_replace(snap);
        }
    }

    /// Returns the default agent ID.
    #[must_use]
    pub fn default_id(&self) -> &str {
        &self.default_id
    }

    /// Returns the default agent handle, or `None` once the registry has begun shutting down.
    #[must_use]
    pub fn try_default_agent(&self) -> Option<AgentHandle> {
        self.get_or_spawn(&self.default_id)
    }

    /// Returns the default agent handle.
    ///
    /// # Panics
    ///
    /// Panics if called after [`Self::shutdown_all`]; production callers should prefer
    /// [`Self::try_default_agent`].
    #[must_use]
    pub fn default_agent(&self) -> AgentHandle {
        self.try_default_agent()
            .expect("default agent must always exist in registry")
    }

    /// Returns an existing handle for `id` or lazily spawns it if configured (or newly discovered).
    #[must_use]
    pub fn get_or_spawn(&self, id: &str) -> Option<AgentHandle> {
        self.get_or_spawn_inner(id, false)
    }

    /// Resolves and lazily spawns ONLY a local agent from `local_specs` (never a remote tunnel).
    #[must_use]
    pub fn get_or_spawn_local(&self, id: &str) -> Option<AgentHandle> {
        self.get_or_spawn_inner(id, true)
    }

    fn get_or_spawn_inner(&self, id: &str, local_only: bool) -> Option<AgentHandle> {
        let key = id.to_ascii_lowercase();
        let snap = self.catalog_snapshot();
        if let Some(existing) = snap.handles.get(&key)
            && (!local_only || snap.local_specs.iter().any(|s| s.id == key))
        {
            return Some(existing.clone());
        }

        self.refresh_discovered(false);
        let plan = self.lock_world().plan_spawn(&key, local_only);

        let (handle, expected_remote, hooks_rev) = match plan {
            SpawnPlan::AlreadyRunning(existing) => return Some(existing),
            SpawnPlan::NotFound => return None,
            SpawnPlan::SpawnLocal {
                spec,
                hooks_rev,
                hooks,
            } => {
                let h = AgentHandle::spawn_with_id(
                    Some(key.clone()),
                    spec.command,
                    spec.args,
                    spec.cwd,
                );
                h.interactive().set_agent_id(key.clone());
                h.attach_catalog_rev(self.catalog_rev.clone());
                hooks.apply(&key, &h);
                (h, false, hooks_rev)
            }
            SpawnPlan::SpawnRemote {
                spec,
                hooks_rev,
                hooks,
            } => {
                let h = AgentHandle::spawn_remote_tunnel(*spec);
                h.interactive().set_agent_id(key.clone());
                h.attach_catalog_rev(self.catalog_rev.clone());
                hooks.apply(&key, &h);
                (h, true, hooks_rev)
            }
        };

        let outcome = {
            let mut world = self.lock_world();
            let outcome = world.commit_spawned_handle(&key, expected_remote, hooks_rev, handle);
            if let CommitSpawnOutcome::Inserted { ref snapshot, .. } = outcome {
                self.snapshot_tx.send_replace(Arc::clone(snapshot));
            }
            outcome
        };

        match outcome {
            CommitSpawnOutcome::Inserted {
                handle,
                reapply_hooks,
                ..
            } => {
                if let Some(hooks) = reapply_hooks {
                    hooks.apply(&key, &handle);
                }
                Some(handle)
            }
            CommitSpawnOutcome::UseExisting {
                existing,
                discard_new,
            } => {
                discard_new.shutdown();
                Some(existing)
            }
            CommitSpawnOutcome::SpecRemoved { discard_new } => {
                discard_new.shutdown();
                None
            }
        }
    }

    /// Issues a monotonic ticket before an async remote-catalog probe so older completions cannot
    /// overwrite newer commits.
    #[must_use]
    pub fn begin_remote_sync(&self) -> u64 {
        self.lock_world().begin_remote_sync()
    }

    pub fn sync_remote_agents(&self, specs: Vec<crate::remote_agent_catalog::RemoteAgentSpec>) {
        let _ = self.sync_remote_agents_inner(specs, None);
    }

    pub(crate) fn sync_remote_agents_at_epoch(
        &self,
        specs: Vec<crate::remote_agent_catalog::RemoteAgentSpec>,
        epoch: u64,
    ) -> bool {
        self.sync_remote_agents_inner(specs, Some(epoch))
    }

    fn sync_remote_agents_inner(
        &self,
        specs: Vec<crate::remote_agent_catalog::RemoteAgentSpec>,
        epoch: Option<u64>,
    ) -> bool {
        let removed = {
            let mut world = self.lock_world();
            let Some((snap, removed)) = world.replace_remote_specs(specs, epoch) else {
                return false;
            };
            self.snapshot_tx.send_replace(snap);
            removed
        };
        for h in removed {
            h.shutdown();
        }
        true
    }

    pub(crate) fn merge_online_remote_hosts(
        &self,
        refreshed: Vec<crate::remote_agent_catalog::RemoteAgentSpec>,
        refreshed_host_ids: &HashSet<String>,
        enabled_host_ids: &HashSet<String>,
        epoch: Option<u64>,
    ) -> bool {
        let (changed, removed) = {
            let mut world = self.lock_world();
            let (changed, snap, removed) = world.merge_online_remote_hosts(
                refreshed,
                refreshed_host_ids,
                enabled_host_ids,
                epoch,
            );
            if let Some(snap) = snap {
                self.snapshot_tx.send_replace(snap);
            }
            (changed, removed)
        };
        for h in removed {
            h.shutdown();
        }
        changed
    }

    pub(crate) fn prune_disabled_remote_hosts(&self, enabled_host_ids: &HashSet<String>) -> bool {
        self.merge_online_remote_hosts(Vec::new(), &HashSet::new(), enabled_host_ids, None)
    }

    #[must_use]
    pub fn is_remote_agent(&self, id: &str) -> bool {
        self.catalog_snapshot().is_remote_agent(id)
    }

    /// Returns whether the default agent is currently running.
    #[must_use]
    pub fn is_default_running(&self) -> bool {
        self.catalog_snapshot().is_default_running()
    }

    /// Returns a snapshot of all configured and discovered agent specs.
    #[must_use]
    pub fn list_specs(&self) -> Vec<AgentSpec> {
        self.refresh_discovered(false);
        self.catalog_snapshot().local_specs.clone()
    }

    /// Returns metadata for all configured and discovered agents, suitable for `GET /agents`.
    #[must_use]
    pub fn list_agents(&self) -> AgentsResponse {
        self.refresh_discovered(false);
        self.catalog_snapshot().list_agents()
    }

    /// Returns all currently in-flight prompt turns across spawned agent processes.
    #[must_use]
    pub fn active_turns(&self) -> Vec<AgentActiveTurn> {
        self.catalog_snapshot().active_turns()
    }

    fn any_handle(&self, pred: impl Fn(&AgentHandle) -> bool) -> bool {
        self.catalog_snapshot().handles.values().any(pred)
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

    /// Marks the registry as shutting down, clears all active handles from the published
    /// snapshot, and shuts down every spawned agent process outside the lock.
    pub fn shutdown_all(&self) {
        let handles = {
            let mut world = self.lock_world();
            let (snap, handles) = world.shutdown_all();
            self.snapshot_tx.send_replace(snap);
            handles
        };
        for handle in handles {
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
