use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::agent::AgentHandle;
pub use crate::agent_discovery::discover_local_agents;

const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(15);

const RESERVED_AGENT_IDS: &[&str] = &[
    "ui",
    "pair",
    "pair.svg",
    "agents",
    "mcp",
    "healthz",
    "ws",
    "acp",
    "api",
    "assets",
    "workspace",
    "host",
    "favicon.ico",
];

fn is_valid_agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        && !RESERVED_AGENT_IDS.contains(&id)
}

/// Static definition of a configured ACP agent backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSpec {
    pub id: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
}

impl AgentSpec {
    /// Parses a CLI `--agent` spec of the form `id=cmd arg1 arg2` (or `id:Label=cmd arg1`).
    #[must_use]
    pub fn parse_cli(spec: &str, cwd: Option<PathBuf>) -> Option<Self> {
        let (lhs, rhs) = spec.split_once('=')?;
        let (raw_id, raw_label) = match lhs.split_once(':') {
            Some((id, label)) => (id.trim(), label.trim()),
            None => (lhs.trim(), lhs.trim()),
        };
        let normalized_id = raw_id.to_ascii_lowercase();
        if !is_valid_agent_id(&normalized_id) {
            return None;
        }
        let mut parts = rhs.split_whitespace();
        let command = parts.next()?.to_owned();
        let args: Vec<String> = parts.map(str::to_owned).collect();
        let label = if raw_label.is_empty() {
            raw_id.to_owned()
        } else {
            raw_label.to_owned()
        };
        Some(Self {
            id: normalized_id,
            label,
            command,
            args,
            cwd,
        })
    }

    /// Returns a human-readable command summary (e.g. `qwen --acp`).
    #[must_use]
    pub fn command_summary(&self) -> String {
        if self.args.is_empty() {
            self.command.clone()
        } else {
            format!("{} {}", self.command, self.args.join(" "))
        }
    }
}

/// Public metadata returned by `GET /agents`.
#[derive(Debug, Clone, Serialize)]
pub struct AgentDescriptor {
    pub id: String,
    pub label: String,
    pub command: String,
    pub running: bool,
    pub ws_path: String,
    pub latest_seq: u64,
}

/// Response payload for `GET /agents`.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct AgentActiveTurn {
    pub agent_id: String,
    pub session_id: String,
    pub label: String,
    pub started_at: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentsResponse {
    pub default: String,
    pub agents: Vec<AgentDescriptor>,
}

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
    handles: Arc<Mutex<HashMap<String, AgentHandle>>>,
    last_discover: Arc<Mutex<Option<Instant>>>,
    hooks: Arc<Mutex<RegistryHooks>>,
}

impl AgentRegistry {
    /// Creates a registry from a single already-spawned `AgentHandle` (preserves backwards compatibility).
    #[must_use]
    pub fn single(id: impl Into<String>, label: impl Into<String>, handle: AgentHandle) -> Self {
        let id = id.into().to_ascii_lowercase();
        let label = label.into();
        let spec = AgentSpec {
            id: id.clone(),
            label,
            command: id.clone(),
            args: Vec::new(),
            cwd: None,
        };
        handle.interactive().set_agent_id(id.clone());
        let mut map = HashMap::new();
        map.insert(id.clone(), handle);
        Self {
            default_id: id,
            auto_discover: false,
            default_cwd: None,
            specs: Arc::new(Mutex::new(vec![spec])),
            handles: Arc::new(Mutex::new(map)),
            last_discover: Arc::new(Mutex::new(None)),
            hooks: Arc::new(Mutex::new(RegistryHooks::default())),
        }
    }

    /// Creates a multi-agent registry and eagerly spawns the default (first) agent.
    /// Secondary agents are spawned lazily on first WebSocket connection.
    /// When `auto_discover` is true, newly installed ACP CLIs on `$PATH` are detected live
    /// on `/agents` queries and `/acp/{agent}` connections without restarting the server.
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
        default_handle
            .interactive()
            .set_agent_id(default_id.clone());
        let mut map = HashMap::new();
        map.insert(default_id.clone(), default_handle);
        Self {
            default_id,
            auto_discover,
            default_cwd,
            specs: Arc::new(Mutex::new(specs)),
            handles: Arc::new(Mutex::new(map)),
            last_discover: Arc::new(Mutex::new(Some(Instant::now()))),
            hooks: Arc::new(Mutex::new(RegistryHooks::default())),
        }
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
        for (id, handle) in self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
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
        let key = id.to_ascii_lowercase();
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned()
    }

    /// Returns `(agent_id, display_label, handle)` for every currently spawned agent handle.
    #[must_use]
    pub fn running_handles_with_labels(&self) -> Vec<(String, String, AgentHandle)> {
        let labels: HashMap<String, String> = self
            .specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|s| (s.id.clone(), s.label.clone()))
            .collect();
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(id, handle)| {
                let label = labels.get(id).cloned().unwrap_or_else(|| id.clone());
                (id.clone(), label, handle.clone())
            })
            .collect()
    }

    /// Looks up the human-readable label for `agent_id` (falling back to `agent_id`).
    #[must_use]
    pub fn label_for_agent(&self, agent_id: &str) -> String {
        let key = agent_id.to_ascii_lowercase();
        self.specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|s| s.id == key)
            .map_or_else(|| key.clone(), |s| s.label.clone())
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
        let mut specs_guard = self
            .specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        {
            let guard = self
                .handles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = guard.get(&key) {
                return Some(existing.clone());
            }
        }

        self.refresh_discovered(false);

        let spec = {
            let specs_guard = self
                .specs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            specs_guard.iter().find(|s| s.id == key).cloned()
        }?;

        let mut guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = guard.get(&key) {
            return Some(existing.clone());
        }
        let handle =
            AgentHandle::spawn_with_id(Some(key.clone()), spec.command, spec.args, spec.cwd);
        handle.interactive().set_agent_id(key.clone());
        self.hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .apply(&key, &handle);
        guard.insert(key, handle.clone());
        Some(handle)
    }

    /// Returns whether the default agent is currently running.
    #[must_use]
    pub fn is_default_running(&self) -> bool {
        let guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .get(&self.default_id)
            .is_some_and(AgentHandle::is_running)
    }

    /// Returns a snapshot of all configured and discovered agent specs.
    #[must_use]
    pub fn list_specs(&self) -> Vec<AgentSpec> {
        self.refresh_discovered(false);
        self.specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Returns metadata for all configured and discovered agents, suitable for `GET /agents`.
    #[must_use]
    pub fn list_agents(&self) -> AgentsResponse {
        self.refresh_discovered(false);
        let specs_snapshot = {
            self.specs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        };
        let guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let agents = specs_snapshot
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
                }
            })
            .collect();
        AgentsResponse {
            default: self.default_id.clone(),
            agents,
        }
    }

    /// Returns all currently in-flight prompt turns across spawned agent processes.
    #[must_use]
    pub fn active_turns(&self) -> Vec<AgentActiveTurn> {
        let guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = Vec::new();
        for (agent_id, handle) in guard.iter() {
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

    /// Returns whether any spawned agent process currently has an active turn on `session_id`.
    #[must_use]
    pub fn has_active_turn(&self, session_id: &str) -> bool {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .any(|handle| handle.has_active_turn(session_id))
    }

    /// Returns whether any spawned agent process currently has an active `session/load` on `session_id`.
    #[must_use]
    pub fn has_active_load(&self, session_id: &str) -> bool {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .any(|handle| handle.has_active_load(session_id))
    }

    /// Returns whether any spawned agent process currently has live activity (an active turn,
    /// active `session/load`, or open background tool) on `session_id`.
    #[must_use]
    pub fn is_session_live(&self, session_id: &str) -> bool {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .any(|handle| handle.is_session_live(session_id))
    }

    /// Shuts down all spawned agent processes.
    pub fn shutdown_all(&self) {
        let guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for handle in guard.values() {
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
