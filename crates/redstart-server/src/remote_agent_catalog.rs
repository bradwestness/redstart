//! Trusted peer remote-agent discovery and per-session local CWD tracking helpers for Host A.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::fleet_client::peer_get_json;
use crate::fleet_store::FleetPeerRecord;
use crate::registry::AgentRegistry;
use crate::remote_tunnel_proto::build_remote_agent_id;
use crate::remote_ws_exec::RemoteWsExecutor;
use serde::Deserialize;
use serde_json::Value;

/// Static definition of a single-hop remote ACP agent hosted on a trusted sibling peer.
#[derive(Debug, Clone)]
pub struct RemoteAgentSpec {
    pub id: String,
    pub label: String,
    pub peer: FleetPeerRecord,
    pub remote_host_id: String,
    pub remote_host_name: String,
    pub remote_agent_id: String,
    pub self_host_id: String,
    pub self_host_name: String,
    pub default_cwd: PathBuf,
}

/// Maps registered remote agent specs into public [`crate::registry::AgentDescriptor`] rows.
pub(crate) fn append_remote_descriptors(
    out: &mut Vec<crate::registry::AgentDescriptor>,
    specs: &[RemoteAgentSpec],
    handles: &HashMap<String, crate::agent::AgentHandle>,
) {
    for rspec in specs {
        let handle = handles.get(&rspec.id);
        out.push(crate::registry::AgentDescriptor {
            id: rspec.id.clone(),
            label: rspec.label.clone(),
            command: format!("{} via {}", rspec.remote_agent_id, rspec.remote_host_name),
            running: handle.is_some_and(crate::agent::AgentHandle::is_running),
            ws_path: format!("/acp/{}", rspec.id),
            latest_seq: handle.map_or(0, crate::agent::AgentHandle::latest_seq),
            remote_host_id: Some(rspec.remote_host_id.clone()),
            remote_host_name: Some(rspec.remote_host_name.clone()),
            remote_agent_id: Some(rspec.remote_agent_id.clone()),
        });
    }
}

/// Thread-safe store of registered single-hop remote peer agent specs.
#[derive(Clone, Default)]
pub(crate) struct RemoteAgentStore {
    specs: Arc<Mutex<Vec<RemoteAgentSpec>>>,
}

impl RemoteAgentStore {
    pub(crate) fn replace(&self, specs: Vec<RemoteAgentSpec>) {
        *self
            .specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = specs;
    }

    /// Merges newly probed remote specs for `refreshed_host_ids` while preserving existing specs
    /// for other still-enabled peers (preventing transient probe timeouts from tearing down live
    /// remote-tunnel sessions) and pruning peers no longer in `enabled_host_ids`.
    pub(crate) fn merge_online_hosts(
        &self,
        refreshed: Vec<RemoteAgentSpec>,
        refreshed_host_ids: &HashSet<String>,
        enabled_host_ids: &HashSet<String>,
    ) -> Vec<RemoteAgentSpec> {
        let mut guard = self
            .specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut merged: Vec<RemoteAgentSpec> = guard
            .iter()
            .filter(|s| {
                let hid = s.remote_host_id.to_ascii_lowercase();
                enabled_host_ids.contains(&hid) && !refreshed_host_ids.contains(&hid)
            })
            .cloned()
            .collect();
        merged.extend(refreshed);
        (*guard).clone_from(&merged);
        merged
    }

    pub(crate) fn find(&self, key: &str) -> Option<RemoteAgentSpec> {
        self.specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|s| s.id == key)
            .cloned()
    }

    pub(crate) fn ids(&self) -> HashSet<String> {
        self.specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|s| s.id.clone())
            .collect()
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|s| s.id == key)
    }

    pub(crate) fn append_descriptors(
        &self,
        out: &mut Vec<crate::registry::AgentDescriptor>,
        handles: &HashMap<String, crate::agent::AgentHandle>,
    ) {
        let snap = self
            .specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        append_remote_descriptors(out, &snap, handles);
    }

    pub(crate) fn insert_labels(&self, labels: &mut HashMap<String, String>) {
        for spec in self
            .specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
            labels.insert(spec.id.clone(), spec.label.clone());
        }
    }
}

/// Records optional remote-agent and handoff lineage metadata on `session_meta`.
pub(crate) async fn record_session_remote_binding(
    pool: &sqlx::SqlitePool,
    session_id: &str,
    remote_host_id: Option<&str>,
    remote_agent_id: Option<&str>,
    handoff_parent_id: Option<&str>,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE session_meta
         SET remote_host_id = COALESCE(?2, remote_host_id),
             remote_agent_id = COALESCE(?3, remote_agent_id),
             handoff_parent_id = COALESCE(?4, handoff_parent_id)
         WHERE session_id = ?1",
    )
    .bind(session_id)
    .bind(remote_host_id)
    .bind(remote_agent_id)
    .bind(handoff_parent_id)
    .execute(pool)
    .await?;
    Ok(())
}
const MAX_PENDING_CREATE_CWDS: usize = 64;

/// Single-task FIFO-bounded table mapping in-flight `session/new` / `session/fork` JSON-RPC IDs
/// to their requested Host A workspace `cwd` (owned exclusively by `supervise_remote_tunnel`).
#[derive(Default)]
pub(crate) struct PendingCreateCwds {
    order: VecDeque<String>,
    map: HashMap<String, PathBuf>,
}

impl PendingCreateCwds {
    pub(crate) fn insert(&mut self, id_key: String, cwd: PathBuf) {
        if let Some(slot) = self.map.get_mut(&id_key) {
            *slot = cwd;
            return;
        }
        while self.map.len() >= MAX_PENDING_CREATE_CWDS {
            if let Some(evict) = self.order.pop_front() {
                self.map.remove(&evict);
            } else {
                break;
            }
        }
        self.order.push_back(id_key.clone());
        self.map.insert(id_key, cwd);
    }

    pub(crate) fn remove(&mut self, id_key: &str) -> Option<PathBuf> {
        let removed = self.map.remove(id_key)?;
        self.order.retain(|k| k != id_key);
        Some(removed)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.map.clear();
    }
}

pub(crate) fn track_session_cwd_from_outbound(
    line: &str,
    executor: &RemoteWsExecutor,
    pending_create_cwds: &mut PendingCreateCwds,
) {
    if !line.contains("\"session/new\"")
        && !line.contains("\"session/load\"")
        && !line.contains("\"session/fork\"")
    {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let Some(method) = val.get("method").and_then(Value::as_str) else {
        return;
    };
    let Some(cwd_str) = val
        .get("params")
        .and_then(|p| p.get("cwd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let cwd = PathBuf::from(cwd_str);
    executor.set_default_cwd(cwd.clone());
    if method == "session/load"
        && let Some(sid) = val
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    {
        executor.bind_session_cwd(sid.to_owned(), cwd);
    } else if matches!(method, "session/new" | "session/fork")
        && let Some(id_key) = val.get("id").and_then(json_id_key)
    {
        pending_create_cwds.insert(id_key, cwd);
    }
}

pub(crate) fn bind_created_session_cwd(
    line: &str,
    executor: &RemoteWsExecutor,
    pending_create_cwds: &mut PendingCreateCwds,
) {
    if pending_create_cwds.is_empty() {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if val.get("method").is_some() {
        return;
    }
    let Some(id_key) = val.get("id").and_then(json_id_key) else {
        return;
    };
    let cwd = pending_create_cwds.remove(&id_key);
    if let Some(cwd) = cwd
        && let Some(sid) = val
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    {
        executor.bind_session_cwd(sid.to_owned(), cwd);
    }
}

pub(crate) fn fail_unsent_acp_in(
    line: &str,
    pending_create_cwds: &mut PendingCreateCwds,
    st: &crate::agent_supervisor_state::SupervisorState,
    message: &str,
) {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if val.get("method").is_none() {
        return;
    }
    let Some(id) = val.get("id").filter(|v| !v.is_null()) else {
        return;
    };
    if let Some(id_key) = json_id_key(id) {
        let _ = pending_create_cwds.remove(&id_key);
    }
    if let Ok(err_line) = serde_json::to_string(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32000, "message": message }
    })) {
        let _ = st.sessions.observe_stdout_line(&err_line, false);
    }
    st.broadcast_retry_error(id, message);
}

fn json_id_key(id: &Value) -> Option<String> {
    match id {
        Value::String(s) if !s.is_empty() => Some(format!("s:{s}")),
        Value::Number(n) => Some(format!("n:{n}")),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct PeerAgentsPayload {
    #[serde(default)]
    agents: Vec<PeerAgentEntry>,
}

#[derive(Debug, Deserialize)]
struct PeerAgentEntry {
    id: String,
    #[serde(default)]
    label: String,
    /// Only import a peer's *local* agents (never re-export remote agents: 1-hop max).
    #[serde(default)]
    remote_host_id: Option<String>,
}

/// Probes enabled sibling peers for their local agents and registers them in `registry`
/// as single-hop [`RemoteAgentSpec`] entries.
pub async fn refresh_remote_agents_for_registry(
    registry: &AgentRegistry,
    peers: Vec<FleetPeerRecord>,
    self_host_id: String,
    self_host_name: String,
    default_cwd: PathBuf,
) -> usize {
    let mut discovered = Vec::new();
    for peer in peers.into_iter().filter(|p| p.enabled) {
        let peer_host_id = peer
            .host_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| peer.id.clone());
        if peer_host_id == self_host_id {
            continue;
        }
        let Ok(payload) =
            peer_get_json::<PeerAgentsPayload>(&peer, "/agents", Some(&self_host_id)).await
        else {
            continue;
        };
        for entry in payload.agents {
            if entry.remote_host_id.is_some() || entry.id.trim().is_empty() {
                continue;
            }
            let local_id = build_remote_agent_id(&peer_host_id, &peer.name, &entry.id);
            let label = if entry.label.trim().is_empty() {
                entry.id.clone()
            } else {
                entry.label.clone()
            };
            discovered.push(RemoteAgentSpec {
                id: local_id,
                label,
                peer: peer.clone(),
                remote_host_id: peer_host_id.clone(),
                remote_host_name: peer.name.clone(),
                remote_agent_id: entry.id,
                self_host_id: self_host_id.clone(),
                self_host_name: self_host_name.clone(),
                default_cwd: default_cwd.clone(),
            });
        }
    }
    let count = discovered.len();
    registry.sync_remote_agents(discovered);
    count
}

/// Merges single-hop remote agents discovered during `GET /api/fleet/launch-targets` into
/// `registry` without evicting live remote-tunnel handles for enabled peers whose probe timed out.
/// Returns `true` when at least one online sibling peer was merged.
pub(crate) fn sync_remote_agents_from_launch_hosts(
    registry: &AgentRegistry,
    peers: &[FleetPeerRecord],
    self_host: &crate::fleet_sessions_types::LaunchHostInfo,
    hosts: &[crate::fleet_sessions_types::LaunchHostInfo],
) -> bool {
    let default_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let enabled_host_ids: HashSet<String> = peers
        .iter()
        .map(|p| p.host_id.as_deref().unwrap_or(&p.id).to_ascii_lowercase())
        .collect();
    let mut refreshed_host_ids = HashSet::new();
    let mut synced = Vec::new();
    for h in hosts.iter().filter(|h| !h.is_self && h.online) {
        let Some(peer_rec) = peers.iter().find(|p| {
            p.host_id
                .as_deref()
                .unwrap_or(&p.id)
                .eq_ignore_ascii_case(&h.host_id)
        }) else {
            continue;
        };
        refreshed_host_ids.insert(h.host_id.to_ascii_lowercase());
        for a in &h.agents {
            if a.remote_host_id.is_some() || a.id.trim().is_empty() {
                continue;
            }
            synced.push(RemoteAgentSpec {
                id: build_remote_agent_id(&h.host_id, &h.host_name, &a.id),
                label: a.name.clone(),
                peer: peer_rec.clone(),
                remote_host_id: h.host_id.clone(),
                remote_host_name: h.host_name.clone(),
                remote_agent_id: a.id.clone(),
                self_host_id: self_host.host_id.clone(),
                self_host_name: self_host.host_name.clone(),
                default_cwd: default_cwd.clone(),
            });
        }
    }
    if refreshed_host_ids.is_empty() {
        return false;
    }
    registry
        .remote_specs
        .merge_online_hosts(synced, &refreshed_host_ids, &enabled_host_ids);
    registry.prune_removed_remote_handles();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_spec(host_id: &str, agent: &str) -> RemoteAgentSpec {
        RemoteAgentSpec {
            id: format!("remote:{host_id}:{agent}"),
            label: agent.to_owned(),
            peer: FleetPeerRecord {
                id: host_id.to_owned(),
                host_id: Some(host_id.to_owned()),
                name: host_id.to_owned(),
                web_url: "http://127.0.0.1:9123/".to_owned(),
                ws_url: "ws://127.0.0.1:9123/acp".to_owned(),
                token: None,
                tailnet_dns_name: None,
                mac_address: None,
                wol_broadcast: None,
                role: None,
                enabled: true,
                source: crate::fleet_store::PeerSource::Manual,
                tailscale_tags: Vec::new(),
                created_at: 0,
                updated_at: 0,
            },
            remote_host_id: host_id.to_owned(),
            remote_host_name: host_id.to_owned(),
            remote_agent_id: agent.to_owned(),
            self_host_id: "self".to_owned(),
            self_host_name: "self".to_owned(),
            default_cwd: PathBuf::from("."),
        }
    }

    #[test]
    fn merge_online_hosts_preserves_transient_offline_peer_and_prunes_disabled() {
        let store = RemoteAgentStore::default();
        store.replace(vec![
            test_spec("gpu-box", "qwen"),
            test_spec("build-box", "codex"),
            test_spec("retired-box", "claude"),
        ]);
        let refreshed = vec![test_spec("build-box", "gemini")];
        let refreshed_ids = HashSet::from(["build-box".to_owned()]);
        let enabled_ids = HashSet::from(["gpu-box".to_owned(), "build-box".to_owned()]);

        let merged = store.merge_online_hosts(refreshed, &refreshed_ids, &enabled_ids);
        let ids: HashSet<String> = merged.into_iter().map(|s| s.id).collect();
        assert!(ids.contains("remote:gpu-box:qwen"));
        assert!(ids.contains("remote:build-box:gemini"));
        assert!(!ids.contains("remote:build-box:codex"));
        assert!(!ids.contains("remote:retired-box:claude"));
    }
}
