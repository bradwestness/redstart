//! Single-server LSP client actor for semantic code intelligence.
//!
//! Coordinates LSP `initialize`, mtime-based document sync (`didOpen`/`didChange`/`didSave`),
//! push & pull diagnostics, and bounded hover/definition/references/symbol RPCs over
//! [`crate::lsp_transport`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use redstart_protocol::lsp::{
    LspDiagnosticItem, LspDiagnosticsSnapshot, LspHoverResult, LspLocationItem, LspSeverity,
    LspSymbolItem, MAX_LSP_DIAGNOSTICS, detect_language_from_path, file_uri_to_relative_path,
    parse_hover, parse_locations, parse_publish_diagnostics, parse_symbols, path_to_file_uri,
    summarize_diagnostics_by_file,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot, watch};

use crate::lsp_catalog::LspServerSpec;
use crate::lsp_transport::{
    LspSharedState, OpenDocState, SHUTDOWN_TIMEOUT, ShutdownSignal, build_initialize_params,
    build_position_params, fail_all_pending, spawn_lsp_transport,
};

const MAX_LSP_DOC_BYTES: u64 = 1024 * 1024;
const MAX_OPEN_DOCS: usize = 128;
const INIT_TIMEOUT: Duration = Duration::from_secs(12);
const RPC_TIMEOUT: Duration = Duration::from_secs(8);

/// Supervised stdio client handle for one `(workspace_root, language)` language server process.
pub struct LspClientHandle {
    pub language: String,
    pub server_name: String,
    pub workspace_root: PathBuf,
    stdin_tx: mpsc::Sender<String>,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    shutting_down: AtomicBool,
    sync_lock: AsyncMutex<()>,
    shared: Arc<Mutex<LspSharedState>>,
    diag_notify: Arc<Notify>,
    shutdown_tx: watch::Sender<ShutdownSignal>,
    reaped_rx: watch::Receiver<bool>,
}

impl LspClientHandle {
    /// Spawns and initializes a language server child process for `workspace_root`.
    ///
    /// # Errors
    /// Returns an error if process spawn or LSP `initialize` fails/times out.
    pub async fn spawn_and_initialize(
        spec: &LspServerSpec,
        workspace_root: PathBuf,
    ) -> Result<Arc<Self>, String> {
        let transport = spawn_lsp_transport(spec, &workspace_root)?;
        let handle = Arc::new(Self {
            language: spec.language.to_owned(),
            server_name: spec.name.clone(),
            workspace_root,
            stdin_tx: transport.stdin_tx,
            next_id: AtomicU64::new(1),
            alive: transport.alive,
            shutting_down: AtomicBool::new(false),
            sync_lock: AsyncMutex::new(()),
            shared: transport.shared,
            diag_notify: transport.diag_notify,
            shutdown_tx: transport.shutdown_tx,
            reaped_rx: transport.reaped_rx,
        });

        if let Err(err) = handle.initialize_handshake().await {
            handle.shutdown().await;
            return Err(err);
        }
        Ok(handle)
    }

    /// Returns `true` if the underlying language server process is still alive.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && !self.shutting_down.load(Ordering::Acquire)
    }

    fn lock_shared(&self) -> std::sync::MutexGuard<'_, LspSharedState> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn initialize_handshake(&self) -> Result<(), String> {
        let params = build_initialize_params(&self.workspace_root);
        let result = self.request("initialize", params, INIT_TIMEOUT).await?;
        let pull_diag = result
            .get("capabilities")
            .and_then(|c| c.get("diagnosticProvider"))
            .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
        self.lock_shared().supports_pull_diagnostics = pull_diag;
        self.notify("initialized", json!({})).await?;
        Ok(())
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        if !self.alive.load(Ordering::Acquire) {
            return Err("LSP server is not running".to_owned());
        }
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        })
        .to_string();
        self.stdin_tx
            .send(body)
            .await
            .map_err(|_| "LSP stdin channel closed".to_owned())
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !self.alive.load(Ordering::Acquire) {
            return Err("LSP server is not running".to_owned());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.lock_shared().pending.insert(id, tx);
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        })
        .to_string();
        if self.stdin_tx.send(body).await.is_err() {
            self.lock_shared().pending.remove(&id);
            return Err("LSP stdin channel closed".to_owned());
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("LSP server exited before replying".to_owned()),
            Err(_) => {
                self.lock_shared().pending.remove(&id);
                Err(format!("LSP `{method}` timed out"))
            }
        }
    }

    /// Synchronizes `abs_path` from disk into the LSP server (`didOpen` or `didChange`+`didSave`).
    ///
    /// # Errors
    /// Returns an error if the file cannot be read, exceeds size bounds, or LSP send fails.
    pub async fn sync_document(&self, abs_path: &Path) -> Result<(String, bool), String> {
        let _sync_guard = self.sync_lock.lock().await;
        let meta = tokio::fs::metadata(abs_path)
            .await
            .map_err(|e| format!("failed reading metadata: {e}"))?;
        if !meta.is_file() {
            return Err("target path is not a regular file".to_owned());
        }
        if meta.len() > MAX_LSP_DOC_BYTES {
            return Err(format!("file exceeds {MAX_LSP_DOC_BYTES} byte LSP limit"));
        }
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let len = meta.len();
        let uri = path_to_file_uri(abs_path);

        let existing = {
            let mut st = self.lock_shared();
            st.access_seq = st.access_seq.saturating_add(1);
            let seq = st.access_seq;
            st.open_docs.get_mut(abs_path).map(|entry| {
                entry.last_access_seq = seq;
                *entry
            })
        };
        if let Some(prev) = existing
            && prev.mtime_nanos == mtime_nanos
            && prev.len == len
        {
            return Ok((uri, false));
        }

        let bytes = tokio::fs::read(abs_path)
            .await
            .map_err(|e| format!("failed reading file: {e}"))?;
        let text = String::from_utf8(bytes).map_err(|_| "file is not valid UTF-8".to_owned())?;
        let lang_id =
            crate::lsp_catalog::resolve_vscode_associated_language(&self.workspace_root, abs_path)
                .or_else(|| detect_language_from_path(&abs_path.to_string_lossy()))
                .unwrap_or(&self.language)
                .to_owned();
        let rel = file_uri_to_relative_path(&uri, &self.workspace_root);
        self.lock_shared().record_doc_sync(&rel);

        let next_ver = existing.map_or(1, |e| e.version.saturating_add(1));
        if existing.is_none() {
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": lang_id,
                        "version": next_ver,
                        "text": text
                    }
                }),
            )
            .await?;
        } else {
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": next_ver },
                    "contentChanges": [{ "text": text }]
                }),
            )
            .await?;
            self.notify(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": uri } }),
            )
            .await?;
        }

        let evicted_path = self.record_open_doc(abs_path, next_ver, mtime_nanos, len);
        if let Some(closed) = evicted_path {
            let _ = self
                .notify(
                    "textDocument/didClose",
                    json!({ "textDocument": { "uri": path_to_file_uri(&closed) } }),
                )
                .await;
        }
        Ok((uri, true))
    }

    fn record_open_doc(
        &self,
        abs_path: &Path,
        version: i32,
        mtime_nanos: u128,
        len: u64,
    ) -> Option<PathBuf> {
        let mut st = self.lock_shared();
        let mut evicted = None;
        if st.open_docs.len() >= MAX_OPEN_DOCS
            && !st.open_docs.contains_key(abs_path)
            && let Some(oldest_key) = st
                .open_docs
                .iter()
                .min_by_key(|(_, d)| d.last_access_seq)
                .map(|(k, _)| k.clone())
        {
            st.open_docs.remove(&oldest_key);
            let evicted_rel =
                file_uri_to_relative_path(&path_to_file_uri(&oldest_key), &self.workspace_root);
            st.doc_sync_seq.remove(&evicted_rel);
            evicted = Some(oldest_key);
        }
        st.access_seq = st.access_seq.saturating_add(1);
        let seq = st.access_seq;
        st.open_docs.insert(
            abs_path.to_path_buf(),
            OpenDocState {
                version,
                mtime_nanos,
                len,
                last_access_seq: seq,
            },
        );
        evicted
    }

    /// Collects normalized diagnostics for the workspace or an optional single file.
    ///
    /// # Errors
    /// Returns an error if syncing an explicitly requested file fails.
    pub async fn diagnostics(
        &self,
        abs_file: Option<&Path>,
        min_severity: Option<LspSeverity>,
        wait_for_publish: Duration,
    ) -> Result<LspDiagnosticsSnapshot, String> {
        let mut rel_filter: Option<String> = None;
        if let Some(file) = abs_file {
            let (uri, _) = self.sync_document(file).await?;
            let rel = file_uri_to_relative_path(&uri, &self.workspace_root);
            rel_filter = Some(rel.clone());
            let supports_pull = self.lock_shared().supports_pull_diagnostics;
            if supports_pull {
                self.try_pull_file_diagnostics(&uri, &rel).await;
            } else {
                self.wait_for_file_diagnostics(&rel, wait_for_publish).await;
            }
        }

        let mut items: Vec<LspDiagnosticItem> = {
            let st = self.lock_shared();
            st.diagnostics
                .iter()
                .filter(|(p, _)| rel_filter.as_deref().is_none_or(|f| p.as_str() == f))
                .flat_map(|(_, list)| list.iter().cloned())
                .filter(|d| min_severity.is_none_or(|max_sev| d.severity <= max_sev))
                .collect()
        };
        items.sort_by(|a, b| {
            a.severity
                .cmp(&b.severity)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.col.cmp(&b.col))
        });
        let truncated = items.len() > MAX_LSP_DIAGNOSTICS;
        items.truncate(MAX_LSP_DIAGNOSTICS);
        let (files, total_errors, total_warnings) = summarize_diagnostics_by_file(&items);
        Ok(LspDiagnosticsSnapshot {
            language: Some(self.language.clone()),
            server_name: Some(self.server_name.clone()),
            available: self.is_alive(),
            total_errors,
            total_warnings,
            truncated,
            files,
            items,
        })
    }

    async fn wait_for_file_diagnostics(&self, rel_path: &str, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.diag_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lock_shared().is_diagnostics_fresh(rel_path) || !self.is_alive() {
                return;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return;
            }
        }
    }

    async fn try_pull_file_diagnostics(&self, uri: &str, rel_path: &str) {
        let Ok(res) = self
            .request(
                "textDocument/diagnostic",
                json!({ "textDocument": { "uri": uri } }),
                Duration::from_secs(4),
            )
            .await
        else {
            return;
        };
        if let Some(items_val) = res.get("items") {
            let synthetic = json!({ "uri": uri, "diagnostics": items_val });
            if let Some((path, parsed)) =
                parse_publish_diagnostics(&synthetic, &self.workspace_root)
            {
                let key = if parsed.is_empty() {
                    rel_path.to_owned()
                } else {
                    path
                };
                self.lock_shared().record_published_diagnostics(key, parsed);
                self.diag_notify.notify_waiters();
            }
        }
    }

    /// Queries `textDocument/hover` at 1-based `(line, col)`.
    ///
    /// # Errors
    /// Returns an error on sync failure or LSP request timeout/error.
    pub async fn hover(
        &self,
        abs_path: &Path,
        line: u32,
        col: u32,
    ) -> Result<Option<LspHoverResult>, String> {
        let (uri, _) = self.sync_document(abs_path).await?;
        let res = self
            .request(
                "textDocument/hover",
                build_position_params(&uri, line, col),
                RPC_TIMEOUT,
            )
            .await?;
        Ok(parse_hover(&res))
    }

    /// Queries `textDocument/definition` at 1-based `(line, col)`.
    ///
    /// # Errors
    /// Returns an error on sync failure or LSP request timeout/error.
    pub async fn definition(
        &self,
        abs_path: &Path,
        line: u32,
        col: u32,
    ) -> Result<Vec<LspLocationItem>, String> {
        let (uri, _) = self.sync_document(abs_path).await?;
        let res = self
            .request(
                "textDocument/definition",
                build_position_params(&uri, line, col),
                RPC_TIMEOUT,
            )
            .await?;
        Ok(parse_locations(&res, &self.workspace_root))
    }

    /// Queries `textDocument/references` at 1-based `(line, col)`.
    ///
    /// # Errors
    /// Returns an error on sync failure or LSP request timeout/error.
    pub async fn references(
        &self,
        abs_path: &Path,
        line: u32,
        col: u32,
        include_declaration: bool,
    ) -> Result<Vec<LspLocationItem>, String> {
        let (uri, _) = self.sync_document(abs_path).await?;
        let mut params = build_position_params(&uri, line, col);
        params["context"] = json!({ "includeDeclaration": include_declaration });
        let res = self
            .request("textDocument/references", params, RPC_TIMEOUT)
            .await?;
        Ok(parse_locations(&res, &self.workspace_root))
    }

    /// Queries `textDocument/documentSymbol` for a single file.
    ///
    /// # Errors
    /// Returns an error on sync failure or LSP request timeout/error.
    pub async fn document_symbols(&self, abs_path: &Path) -> Result<Vec<LspSymbolItem>, String> {
        let (uri, _) = self.sync_document(abs_path).await?;
        let rel = file_uri_to_relative_path(&uri, &self.workspace_root);
        let res = self
            .request(
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": uri } }),
                RPC_TIMEOUT,
            )
            .await?;
        Ok(parse_symbols(&res, &rel, &self.workspace_root))
    }

    /// Queries `workspace/symbol` across the workspace.
    ///
    /// # Errors
    /// Returns an error on LSP request timeout/error.
    pub async fn workspace_symbols(&self, query: &str) -> Result<Vec<LspSymbolItem>, String> {
        let res = self
            .request(
                "workspace/symbol",
                json!({ "query": query.trim() }),
                RPC_TIMEOUT,
            )
            .await?;
        Ok(parse_symbols(&res, "", &self.workspace_root))
    }

    /// Gracefully shuts down and terminates the language server child process.
    pub async fn shutdown(&self) {
        if !self.shutting_down.swap(true, Ordering::AcqRel) && self.alive.load(Ordering::Acquire) {
            let _ = self
                .request("shutdown", Value::Null, SHUTDOWN_TIMEOUT)
                .await;
            let _ = self.notify("exit", Value::Null).await;
        }
        self.alive.store(false, Ordering::Release);
        let _ = self.shutdown_tx.send(ShutdownSignal::Graceful);
        fail_all_pending(&self.shared, "LSP server shut down");
        let mut reaped = self.reaped_rx.clone();
        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, reaped.wait_for(|&done| done)).await;
    }
}

impl Drop for LspClientHandle {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        if !self.shutting_down.swap(true, Ordering::AcqRel) {
            let _ = self.shutdown_tx.send(ShutdownSignal::Force);
        }
    }
}
