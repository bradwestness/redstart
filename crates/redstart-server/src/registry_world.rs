//! Pure synchronous single-writer state machine ([`AgentRegistryWorld`]) and immutable
//! [`AgentCatalogSnapshot`] published over `tokio::sync::watch` by [`crate::registry::AgentRegistry`].
//!
//! Consolidates local specs, single-hop remote specs, spawned agent handles, discovery throttling,
//! and lifecycle hooks behind one leaf lock with zero nested locks, zero process spawning under
//! lock, and zero-lock atomic catalog reads.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use crate::agent::AgentHandle;
use crate::registry_types::{AgentActiveTurn, AgentDescriptor, AgentSpec, AgentsResponse};
use crate::remote_agent_catalog::{RemoteAgentSpec, append_remote_descriptors};

#[derive(Clone, Default)]
pub(crate) struct RegistryHooks {
    pub(crate) indexer_tx: Option<crate::indexer::IndexerHandle>,
    pub(crate) phone_action_tx: Option<broadcast::Sender<String>>,
    pub(crate) push_dispatcher: Option<crate::push_dispatch::PushDispatcher>,
    pub(crate) ctx_tokens: Option<crate::mcp_context_tokens::McpContextTokenStore>,
}

impl RegistryHooks {
    pub(crate) fn apply(&self, id: &str, handle: &AgentHandle) {
        if let Some(ref tx) = self.indexer_tx {
            handle.attach_indexer(tx.clone());
        }
        if let Some(ref tx) = self.phone_action_tx {
            handle.interactive().set_agent_id(id.to_owned());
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

/// Immutable atomic snapshot of all configured local specs, discovered remote specs, and spawned
/// handles at a single monotonic registry revision.
#[derive(Clone)]
pub struct AgentCatalogSnapshot<H = AgentHandle> {
    pub rev: u64,
    pub default_id: String,
    pub local_specs: Vec<AgentSpec>,
    pub remote_specs: Vec<RemoteAgentSpec>,
    pub handles: HashMap<String, H>,
}

impl<H: Clone> AgentCatalogSnapshot<H> {
    #[must_use]
    pub fn get_running(&self, id: &str) -> Option<H> {
        self.handles.get(&id.to_ascii_lowercase()).cloned()
    }

    #[must_use]
    pub fn label_for_agent(&self, agent_id: &str) -> String {
        let key = agent_id.to_ascii_lowercase();
        self.local_specs
            .iter()
            .find(|s| s.id == key)
            .map(|s| s.label.clone())
            .or_else(|| {
                self.remote_specs
                    .iter()
                    .find(|r| r.id == key)
                    .map(|r| r.label.clone())
            })
            .unwrap_or(key)
    }

    #[must_use]
    pub fn is_remote_agent(&self, id: &str) -> bool {
        let key = id.to_ascii_lowercase();
        self.remote_specs.iter().any(|r| r.id == key)
    }

    #[must_use]
    pub fn running_handles_with_labels(&self) -> Vec<(String, String, H)> {
        let mut labels: HashMap<&str, &str> = self
            .local_specs
            .iter()
            .map(|s| (s.id.as_str(), s.label.as_str()))
            .collect();
        for r in &self.remote_specs {
            labels.insert(r.id.as_str(), r.label.as_str());
        }
        self.handles
            .iter()
            .map(|(id, h)| {
                let label = labels
                    .get(id.as_str())
                    .copied()
                    .unwrap_or(id.as_str())
                    .to_owned();
                (id.clone(), label, h.clone())
            })
            .collect()
    }
}

impl AgentCatalogSnapshot<AgentHandle> {
    #[must_use]
    pub fn list_agents(&self) -> AgentsResponse {
        let mut agents: Vec<AgentDescriptor> = self
            .local_specs
            .iter()
            .map(|spec| {
                let handle = self.handles.get(&spec.id);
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
        append_remote_descriptors(&mut agents, &self.remote_specs, &self.handles);
        AgentsResponse {
            default: self.default_id.clone(),
            agents,
        }
    }

    #[must_use]
    pub fn active_turns(&self) -> Vec<AgentActiveTurn> {
        let mut out = Vec::new();
        for (agent_id, handle) in &self.handles {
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

    #[must_use]
    pub fn is_default_running(&self) -> bool {
        self.handles
            .get(&self.default_id)
            .is_some_and(AgentHandle::is_running)
    }
}

pub(crate) enum SpawnPlan<H> {
    AlreadyRunning(H),
    SpawnLocal {
        spec: AgentSpec,
        hooks_rev: u64,
        hooks: RegistryHooks,
    },
    SpawnRemote {
        spec: Box<RemoteAgentSpec>,
        hooks_rev: u64,
        hooks: RegistryHooks,
    },
    NotFound,
}

pub(crate) enum CommitSpawnOutcome<H> {
    Inserted {
        handle: H,
        reapply_hooks: Option<RegistryHooks>,
        snapshot: Arc<AgentCatalogSnapshot<H>>,
    },
    UseExisting {
        existing: H,
        discard_new: H,
    },
    SpecRemoved {
        discard_new: H,
    },
}

/// Pure single-writer state machine owning all agent registry configuration, remote specs,
/// active handles, discovery throttling, and lifecycle hooks.
pub(crate) struct AgentRegistryWorld<H = AgentHandle> {
    rev: u64,
    default_id: String,
    local_specs: Vec<AgentSpec>,
    remote_specs: Vec<RemoteAgentSpec>,
    handles: HashMap<String, H>,
    last_discover: Option<Instant>,
    hooks_rev: u64,
    hooks: RegistryHooks,
    shutting_down: bool,
    remote_sync_epoch: u64,
    remote_sync_committed: u64,
}

impl<H: Clone> AgentRegistryWorld<H> {
    #[must_use]
    pub(crate) fn new(
        default_id: String,
        default_handle: H,
        local_specs: Vec<AgentSpec>,
        last_discover: Option<Instant>,
    ) -> (Self, Arc<AgentCatalogSnapshot<H>>) {
        let handles = HashMap::from([(default_id.clone(), default_handle)]);
        let world = Self {
            rev: 1,
            default_id,
            local_specs,
            remote_specs: Vec::new(),
            handles,
            last_discover,
            hooks_rev: 0,
            hooks: RegistryHooks::default(),
            shutting_down: false,
            remote_sync_epoch: 0,
            remote_sync_committed: 0,
        };
        let snap = world.build_snapshot();
        (world, snap)
    }

    fn build_snapshot(&self) -> Arc<AgentCatalogSnapshot<H>> {
        Arc::new(AgentCatalogSnapshot {
            rev: self.rev,
            default_id: self.default_id.clone(),
            local_specs: self.local_specs.clone(),
            remote_specs: self.remote_specs.clone(),
            handles: self.handles.clone(),
        })
    }

    fn bump_and_snapshot(&mut self) -> Arc<AgentCatalogSnapshot<H>> {
        self.rev = self.rev.saturating_add(1);
        self.build_snapshot()
    }

    /// Returns `true` if a discovery scan is needed without mutating `last_discover` (so concurrent
    /// callers wait on `discovery_gate` until the active scan commits its results).
    #[must_use]
    pub(crate) fn needs_discovery(&self, now: Instant, force: bool, ttl: Duration) -> bool {
        if self.shutting_down {
            return false;
        }
        force
            || self
                .last_discover
                .is_none_or(|prev| now.saturating_duration_since(prev) >= ttl)
    }

    /// Re-checks under `discovery_gate` whether a scan initiated at `requested_at` is still needed.
    #[must_use]
    pub(crate) fn needs_discovery_for_request(
        &self,
        requested_at: Instant,
        now: Instant,
        force: bool,
        ttl: Duration,
    ) -> bool {
        if self.shutting_down {
            return false;
        }
        !self.last_discover.is_some_and(|prev| {
            prev >= requested_at || (!force && now.saturating_duration_since(prev) < ttl)
        })
    }

    /// Records the completion timestamp of a local discovery scan and merges newly discovered
    /// local specs; returns a fresh snapshot only if any spec was added.
    pub(crate) fn merge_discovered_specs(
        &mut self,
        discovered: Vec<AgentSpec>,
        discovered_at: Instant,
    ) -> Option<Arc<AgentCatalogSnapshot<H>>> {
        if self.shutting_down {
            return None;
        }
        self.last_discover = Some(discovered_at);
        let mut added = false;
        for mut spec in discovered {
            spec.id = spec.id.to_ascii_lowercase();
            if !self
                .local_specs
                .iter()
                .any(|existing| existing.id == spec.id)
            {
                self.local_specs.push(spec);
                added = true;
            }
        }
        added.then(|| self.bump_and_snapshot())
    }

    /// Updates lifecycle hooks, bumps `hooks_rev`, and returns a snapshot of existing handles so
    /// the caller can apply the hook outside the lock without missing concurrent spawns.
    pub(crate) fn update_hooks(
        &mut self,
        mutate: impl FnOnce(&mut RegistryHooks),
    ) -> Vec<(String, H)> {
        mutate(&mut self.hooks);
        self.hooks_rev = self.hooks_rev.saturating_add(1);
        self.handles
            .iter()
            .map(|(id, h)| (id.clone(), h.clone()))
            .collect()
    }

    /// Plans a lazy spawn without holding the lock across handle creation.
    #[must_use]
    pub(crate) fn plan_spawn(&self, key: &str, local_only: bool) -> SpawnPlan<H> {
        if self.shutting_down {
            return SpawnPlan::NotFound;
        }
        if let Some(existing) = self.handles.get(key) {
            if !local_only || self.local_specs.iter().any(|s| s.id == key) {
                return SpawnPlan::AlreadyRunning(existing.clone());
            }
            return SpawnPlan::NotFound;
        }
        if let Some(local) = self.local_specs.iter().find(|s| s.id == key) {
            return SpawnPlan::SpawnLocal {
                spec: local.clone(),
                hooks_rev: self.hooks_rev,
                hooks: self.hooks.clone(),
            };
        }
        if !local_only && let Some(remote) = self.remote_specs.iter().find(|r| r.id == key) {
            return SpawnPlan::SpawnRemote {
                spec: Box::new(remote.clone()),
                hooks_rev: self.hooks_rev,
                hooks: self.hooks.clone(),
            };
        }
        SpawnPlan::NotFound
    }

    /// Atomically commits a newly spawned handle if the target spec is still registered and no
    /// concurrent caller beat us to inserting `key`.
    pub(crate) fn commit_spawned_handle(
        &mut self,
        key: &str,
        expected_remote: bool,
        hooks_rev_at_plan: u64,
        handle: H,
    ) -> CommitSpawnOutcome<H> {
        if self.shutting_down {
            return CommitSpawnOutcome::SpecRemoved {
                discard_new: handle,
            };
        }
        if let Some(existing) = self.handles.get(key) {
            return CommitSpawnOutcome::UseExisting {
                existing: existing.clone(),
                discard_new: handle,
            };
        }
        let spec_still_present = if expected_remote {
            self.remote_specs.iter().any(|r| r.id == key)
        } else {
            self.local_specs.iter().any(|s| s.id == key)
        };
        if !spec_still_present {
            return CommitSpawnOutcome::SpecRemoved {
                discard_new: handle,
            };
        }
        self.handles.insert(key.to_owned(), handle.clone());
        let reapply_hooks = (self.hooks_rev != hooks_rev_at_plan).then(|| self.hooks.clone());
        let snapshot = self.bump_and_snapshot();
        CommitSpawnOutcome::Inserted {
            handle,
            reapply_hooks,
            snapshot,
        }
    }

    /// Issues a monotonic ticket for an async remote-catalog probe so older completions cannot
    /// overwrite newer commits.
    pub(crate) fn begin_remote_sync(&mut self) -> u64 {
        self.remote_sync_epoch = self.remote_sync_epoch.saturating_add(1);
        self.remote_sync_epoch
    }

    fn advance_sync_epoch(&mut self, epoch: Option<u64>) -> bool {
        if let Some(ep) = epoch {
            if ep < self.remote_sync_committed {
                return false;
            }
            self.remote_sync_committed = ep;
        } else {
            self.remote_sync_epoch = self.remote_sync_epoch.saturating_add(1);
            self.remote_sync_committed = self.remote_sync_epoch;
        }
        true
    }

    /// Atomically replaces all single-hop remote specs, prunes handles whose specs vanished, and
    /// returns `Some((new_snapshot, pruned_handles))` so `shutdown()` runs strictly outside the
    /// lock. Returns `None` when a newer remote sync already committed or during shutdown.
    pub(crate) fn replace_remote_specs(
        &mut self,
        specs: Vec<RemoteAgentSpec>,
        epoch: Option<u64>,
    ) -> Option<(Arc<AgentCatalogSnapshot<H>>, Vec<H>)> {
        if self.shutting_down || !self.advance_sync_epoch(epoch) {
            return None;
        }
        self.remote_specs = specs;
        let removed = self.prune_orphaned_handles();
        let snapshot = self.bump_and_snapshot();
        Some((snapshot, removed))
    }

    /// Atomically merges newly probed remote specs for `refreshed_host_ids` while preserving
    /// existing specs for other still-enabled peers, prunes disabled/removed hosts and handles,
    /// and returns `(changed, optional_snapshot, pruned_handles)`.
    pub(crate) fn merge_online_remote_hosts(
        &mut self,
        refreshed: Vec<RemoteAgentSpec>,
        refreshed_host_ids: &HashSet<String>,
        enabled_host_ids: &HashSet<String>,
        epoch: Option<u64>,
    ) -> (bool, Option<Arc<AgentCatalogSnapshot<H>>>, Vec<H>) {
        if self.shutting_down || !self.advance_sync_epoch(epoch) {
            return (false, None, Vec::new());
        }
        let has_enabled_refreshed = refreshed_host_ids
            .iter()
            .any(|hid| enabled_host_ids.contains(hid));
        let pruned_disabled = self
            .remote_specs
            .iter()
            .any(|s| !enabled_host_ids.contains(&s.remote_host_id.to_ascii_lowercase()));
        if !has_enabled_refreshed && !pruned_disabled {
            return (false, None, Vec::new());
        }
        let mut merged: Vec<RemoteAgentSpec> = self
            .remote_specs
            .iter()
            .filter(|s| {
                let hid = s.remote_host_id.to_ascii_lowercase();
                enabled_host_ids.contains(&hid) && !refreshed_host_ids.contains(&hid)
            })
            .cloned()
            .collect();
        merged.extend(
            refreshed
                .into_iter()
                .filter(|s| enabled_host_ids.contains(&s.remote_host_id.to_ascii_lowercase())),
        );
        self.remote_specs = merged;
        let removed = self.prune_orphaned_handles();
        let snapshot = self.bump_and_snapshot();
        (true, Some(snapshot), removed)
    }

    fn prune_orphaned_handles(&mut self) -> Vec<H> {
        let mut keep: HashSet<String> = self.remote_specs.iter().map(|r| r.id.clone()).collect();
        keep.extend(self.local_specs.iter().map(|s| s.id.clone()));
        let mut removed = Vec::new();
        self.handles.retain(|k, h| {
            if keep.contains(k) {
                true
            } else {
                removed.push(h.clone());
                false
            }
        });
        removed
    }

    /// Marks the registry as shutting down, drains all active handles, and returns a fresh
    /// empty-handles snapshot plus the drained handles to shut down outside the lock.
    pub(crate) fn shutdown_all(&mut self) -> (Arc<AgentCatalogSnapshot<H>>, Vec<H>) {
        self.shutting_down = true;
        let removed: Vec<H> = self.handles.drain().map(|(_, h)| h).collect();
        let snapshot = self.bump_and_snapshot();
        (snapshot, removed)
    }
}

#[cfg(test)]
#[path = "registry_world_tests.rs"]
mod tests;
