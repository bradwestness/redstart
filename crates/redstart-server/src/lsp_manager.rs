//! Lazy, RAM-bounded pooled `LspManager` supervising language servers per
//! `(canonical_workspace_root, language)` with single-flight spawning, LRU eviction,
//! idle teardown, and strict workspace path containment.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use redstart_protocol::lsp::{
    LspDiagnosticsSnapshot, LspHoverResult, LspLocationItem, LspSeverity, LspSymbolItem,
};
use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;
use tracing::info;

use crate::lsp_catalog::{
    LspServerSpec, canonicalize_dir, discover_lsp_server, infer_workspace_language,
    pool_language_key, resolve_contained_file, resolve_language,
};
use crate::lsp_client::LspClientHandle;

/// Hard concurrency ceiling for live language server child processes on one host.
pub const MAX_CONCURRENT_LSP_SERVERS: usize = 4;
/// Default idle eviction timeout (10 minutes).
pub const DEFAULT_LSP_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
const DIAGNOSTICS_PUBLISH_WAIT: Duration = Duration::from_millis(450);

type PoolKey = (PathBuf, String);
type ServerResolverFn = Arc<dyn Fn(&'static str, &Path) -> Option<LspServerSpec> + Send + Sync>;

struct PoolEntry {
    handle: Arc<LspClientHandle>,
    last_used: Instant,
}

#[derive(Default)]
struct PoolState {
    entries: HashMap<PoolKey, PoolEntry>,
    spawn_gates: HashMap<PoolKey, Arc<AsyncMutex<()>>>,
    shutting_down: bool,
}

/// Read-only status summary returned by `GET /api/workspace/lsp/status`.
#[derive(Debug, Clone, Serialize)]
pub struct LspWorkspaceStatus {
    pub detected_language: Option<String>,
    pub available_server: Option<String>,
    pub active_servers: Vec<LspActiveServerInfo>,
}

/// Active pooled server descriptor.
#[derive(Debug, Clone, Serialize)]
pub struct LspActiveServerInfo {
    pub language: String,
    pub server_name: String,
    pub alive: bool,
    pub idle_secs: u64,
}

/// Host-wide lazy pooled LSP manager shared via `RouterState`.
pub struct LspManager {
    state: Arc<Mutex<PoolState>>,
    max_servers: usize,
    idle_timeout: Duration,
    resolver: ServerResolverFn,
    sweep_task: Option<tokio::task::AbortHandle>,
}

impl Default for LspManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LspManager {
    /// Creates a new default host `LspManager` with `MAX_CONCURRENT_LSP_SERVERS` and 10-min idle TTL.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(
            MAX_CONCURRENT_LSP_SERVERS,
            DEFAULT_LSP_IDLE_TIMEOUT,
            Arc::new(discover_lsp_server),
        )
    }

    /// Creates a custom `LspManager` (used by tests to inject mock LSP server specs without
    /// touching process-global environment variables).
    #[must_use]
    pub fn with_config(
        max_servers: usize,
        idle_timeout: Duration,
        resolver: ServerResolverFn,
    ) -> Self {
        let state = Arc::new(Mutex::new(PoolState::default()));
        let bg_state: Weak<Mutex<PoolState>> = Arc::downgrade(&state);
        let sweep_interval =
            (idle_timeout / 2).clamp(Duration::from_millis(200), Duration::from_secs(60));
        let sweep_task = tokio::runtime::Handle::try_current().ok().map(|_| {
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(sweep_interval);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    let Some(strong_state) = bg_state.upgrade() else {
                        break;
                    };
                    if evict_idle_servers(&strong_state, idle_timeout).await {
                        break;
                    }
                }
            })
            .abort_handle()
        });
        Self {
            state,
            max_servers: max_servers.max(1),
            idle_timeout,
            resolver,
            sweep_task,
        }
    }

    /// Reports detected language/server and active pooled servers for `cwd` without spawning.
    #[must_use]
    pub fn workspace_status(&self, cwd: &Path) -> LspWorkspaceStatus {
        let canon = canonicalize_dir(cwd);
        let detected = canon.as_deref().and_then(infer_workspace_language);
        let available_server = detected.and_then(|lang| {
            canon
                .as_deref()
                .and_then(|root| (self.resolver)(lang, root))
                .map(|s| s.name)
        });
        let now = Instant::now();
        let active_servers = {
            let st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.entries
                .iter()
                .filter(|((root, _), _)| canon.as_deref().is_some_and(|c| c == root.as_path()))
                .map(|((_, lang), entry)| LspActiveServerInfo {
                    language: lang.clone(),
                    server_name: entry.handle.server_name.clone(),
                    alive: entry.handle.is_alive(),
                    idle_secs: now.saturating_duration_since(entry.last_used).as_secs(),
                })
                .collect()
        };
        LspWorkspaceStatus {
            detected_language: detected.map(ToOwned::to_owned),
            available_server,
            active_servers,
        }
    }

    /// Resolves and returns diagnostics for `cwd` (optionally scoped to `path` and `severity`).
    ///
    /// # Errors
    /// Returns an error if an explicit `rel_or_abs_path` is invalid or escapes `cwd`.
    pub async fn diagnostics(
        &self,
        cwd: &Path,
        rel_or_abs_path: Option<&str>,
        language_hint: Option<&str>,
        min_severity: Option<LspSeverity>,
    ) -> Result<LspDiagnosticsSnapshot, String> {
        let Some(root) = canonicalize_dir(cwd) else {
            return Ok(LspDiagnosticsSnapshot::default());
        };
        let target_file = match rel_or_abs_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => Some(resolve_contained_file(&root, p)?),
            None => None,
        };
        let Some(lang) = resolve_language(&root, target_file.as_deref(), language_hint) else {
            return Ok(LspDiagnosticsSnapshot::default());
        };
        let Ok(handle) = self.get_or_spawn(&root, lang).await else {
            return Ok(LspDiagnosticsSnapshot {
                language: Some(lang.to_owned()),
                available: false,
                ..LspDiagnosticsSnapshot::default()
            });
        };
        handle
            .diagnostics(
                target_file.as_deref(),
                min_severity,
                DIAGNOSTICS_PUBLISH_WAIT,
            )
            .await
    }

    /// Queries hover information at 1-based `(line, col)` inside `path`.
    ///
    /// # Errors
    /// Returns an error if path containment fails, no LSP is installed, or the query fails.
    pub async fn hover(
        &self,
        cwd: &Path,
        path: &str,
        line: u32,
        col: u32,
    ) -> Result<Option<LspHoverResult>, String> {
        let (root, abs_file, lang) = Self::prepare_file_query(cwd, path)?;
        let handle = self.get_or_spawn(&root, lang).await?;
        handle.hover(&abs_file, line, col).await
    }

    /// Queries definition locations at 1-based `(line, col)` inside `path`.
    ///
    /// # Errors
    /// Returns an error if path containment fails, no LSP is installed, or the query fails.
    pub async fn definition(
        &self,
        cwd: &Path,
        path: &str,
        line: u32,
        col: u32,
    ) -> Result<Vec<LspLocationItem>, String> {
        let (root, abs_file, lang) = Self::prepare_file_query(cwd, path)?;
        let handle = self.get_or_spawn(&root, lang).await?;
        handle.definition(&abs_file, line, col).await
    }

    /// Queries reference locations at 1-based `(line, col)` inside `path`.
    ///
    /// # Errors
    /// Returns an error if path containment fails, no LSP is installed, or the query fails.
    pub async fn references(
        &self,
        cwd: &Path,
        path: &str,
        line: u32,
        col: u32,
        include_declaration: bool,
    ) -> Result<Vec<LspLocationItem>, String> {
        let (root, abs_file, lang) = Self::prepare_file_query(cwd, path)?;
        let handle = self.get_or_spawn(&root, lang).await?;
        handle
            .references(&abs_file, line, col, include_declaration)
            .await
    }

    /// Queries document outline (when `path` is provided) or workspace symbols (`query`).
    ///
    /// # Errors
    /// Returns an error if path containment fails, no LSP is installed, or the query fails.
    pub async fn symbols(
        &self,
        cwd: &Path,
        path: Option<&str>,
        query: Option<&str>,
        language_hint: Option<&str>,
    ) -> Result<Vec<LspSymbolItem>, String> {
        let root = canonicalize_dir(cwd).ok_or_else(|| "invalid workspace directory".to_owned())?;
        if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) {
            let abs_file = resolve_contained_file(&root, p)?;
            let lang = resolve_language(&root, Some(&abs_file), language_hint)
                .ok_or_else(|| "could not detect language for file".to_owned())?;
            let handle = self.get_or_spawn(&root, lang).await?;
            return handle.document_symbols(&abs_file).await;
        }
        let lang = resolve_language(&root, None, language_hint).ok_or_else(|| {
            "could not infer workspace language; pass `language` or `path`".to_owned()
        })?;
        let handle = self.get_or_spawn(&root, lang).await?;
        handle.workspace_symbols(query.unwrap_or_default()).await
    }

    /// Shuts down all active pooled LSP servers immediately and blocks future spawns.
    pub async fn shutdown_all(&self) {
        if let Some(ref handle) = self.sweep_task {
            handle.abort();
        }
        let handles: Vec<Arc<LspClientHandle>> = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.shutting_down = true;
            st.entries.drain().map(|(_, e)| e.handle).collect()
        };
        for h in handles {
            h.shutdown().await;
        }
    }

    fn prepare_file_query(
        cwd: &Path,
        path: &str,
    ) -> Result<(PathBuf, PathBuf, &'static str), String> {
        let root = canonicalize_dir(cwd).ok_or_else(|| "invalid workspace directory".to_owned())?;
        let abs_file = resolve_contained_file(&root, path)?;
        let lang = resolve_language(&root, Some(&abs_file), None)
            .ok_or_else(|| "unsupported or unrecognized source language".to_owned())?;
        Ok((root, abs_file, lang))
    }

    async fn get_or_spawn(
        &self,
        root: &Path,
        language: &'static str,
    ) -> Result<Arc<LspClientHandle>, String> {
        let pool_lang = pool_language_key(language);
        let key: PoolKey = (root.to_path_buf(), pool_lang.to_owned());

        // Fast path: live cached handle.
        if let Some(existing) = self.touch_cached(&key) {
            return Ok(existing);
        }

        // Single-flight gate per (root, language) so concurrent calls don't double-spawn.
        let gate = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.shutting_down {
                return Err("LSP manager is shutting down".to_owned());
            }
            if st.spawn_gates.len() >= 64 {
                st.spawn_gates.retain(|_, g| Arc::strong_count(g) > 1);
            }
            Arc::clone(
                st.spawn_gates
                    .entry(key.clone())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            )
        };
        let _guard = gate.lock().await;

        if self.is_shutting_down() {
            return Err("LSP manager is shutting down".to_owned());
        }
        if let Some(existing) = self.touch_cached(&key) {
            return Ok(existing);
        }

        let spec = (self.resolver)(pool_lang, root).ok_or_else(|| {
            format!("no language server installed on this host for `{pool_lang}`")
        })?;
        info!(
            language = pool_lang,
            server = %spec.name,
            root = %root.display(),
            "Spawning pooled host LSP server"
        );
        let handle = LspClientHandle::spawn_and_initialize(&spec, root.to_path_buf()).await?;

        let (aborted_for_shutdown, evicted) = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.shutting_down {
                (true, None)
            } else {
                let mut to_evict = None;
                if st.entries.len() >= self.max_servers
                    && !st.entries.contains_key(&key)
                    && let Some(oldest_key) = st
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.last_used)
                        .map(|(k, _)| k.clone())
                {
                    to_evict = st.entries.remove(&oldest_key).map(|e| e.handle);
                }
                st.entries.insert(
                    key,
                    PoolEntry {
                        handle: Arc::clone(&handle),
                        last_used: Instant::now(),
                    },
                );
                (false, to_evict)
            }
        };
        if aborted_for_shutdown {
            handle.shutdown().await;
            return Err("LSP manager is shutting down".to_owned());
        }
        if let Some(old) = evicted {
            old.shutdown().await;
        }
        let _ = self.idle_timeout;
        Ok(handle)
    }

    fn is_shutting_down(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shutting_down
    }

    fn touch_cached(&self, key: &PoolKey) -> Option<Arc<LspClientHandle>> {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.shutting_down {
            return None;
        }
        if let Some(entry) = st.entries.get_mut(key) {
            if entry.handle.is_alive() {
                entry.last_used = Instant::now();
                return Some(Arc::clone(&entry.handle));
            }
            st.entries.remove(key);
        }
        None
    }
}

impl Drop for LspManager {
    fn drop(&mut self) {
        if let Some(ref handle) = self.sweep_task {
            handle.abort();
        }
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.shutting_down = true;
        st.entries.clear();
    }
}

async fn evict_idle_servers(state: &Arc<Mutex<PoolState>>, idle_timeout: Duration) -> bool {
    let now = Instant::now();
    let (shutting_down, expired): (bool, Vec<Arc<LspClientHandle>>) = {
        let mut st = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.shutting_down {
            return true;
        }
        let keys: Vec<PoolKey> = st
            .entries
            .iter()
            .filter(|(_, e)| {
                !e.handle.is_alive() || now.saturating_duration_since(e.last_used) >= idle_timeout
            })
            .map(|(k, _)| k.clone())
            .collect();
        let expired: Vec<Arc<LspClientHandle>> = keys
            .into_iter()
            .filter_map(|k| st.entries.remove(&k).map(|e| e.handle))
            .collect();
        st.spawn_gates.retain(|_, g| Arc::strong_count(g) > 1);
        (false, expired)
    };
    for h in expired {
        h.shutdown().await;
    }
    shutting_down
}
