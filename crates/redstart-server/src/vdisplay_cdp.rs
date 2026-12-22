//! Zero-extra-setup pure-Rust Chrome `DevTools` Protocol (CDP) backend for Redstart's
//! sandboxed virtual browser viewport.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use redstart_protocol::virtual_display::{
    DisplayInputEvent, HistoryDirection, MAX_VDISPLAY_PLAINTEXT_BYTES, VideoFrameFormat,
    clamp_stream_quality, clamp_viewport_dimensions, sanitize_display_title, validate_sandbox_url,
};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tracing::info;

use crate::vdisplay_backend::{
    BoxFuture, CapturedFrame, PageMeta, VirtualDisplayBackend, VirtualDisplayLaunchOpts,
    VirtualDisplaySessionHandle, discover_chromium_binary,
};
use crate::vdisplay_cdp_input::build_cdp_input_commands;
use crate::vdisplay_cdp_proc::{
    CDP_STARTUP_TIMEOUT, CdpIoContext, CdpSessionDims, ChildGuard, PendingRpc, TempProfileDirGuard,
    build_chromium_command, create_isolated_profile_dir, resolve_page_ws_url, run_cdp_io_loop,
    wait_for_devtools_port,
};

const CDP_RPC_TIMEOUT: Duration = Duration::from_secs(10);

/// Pure-Rust host-Chromium CDP backend.
#[derive(Debug, Default)]
pub struct ChromiumCdpBackend {
    explicit_binary: Option<PathBuf>,
}

impl ChromiumCdpBackend {
    /// Creates a CDP backend that auto-discovers an installed Chromium binary on demand.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl VirtualDisplayBackend for ChromiumCdpBackend {
    fn backend_name(&self) -> &'static str {
        "chromium-cdp"
    }

    fn launch(
        &self,
        opts: VirtualDisplayLaunchOpts,
    ) -> BoxFuture<'_, Result<Arc<dyn VirtualDisplaySessionHandle>, String>> {
        let explicit = self.explicit_binary.clone();
        Box::pin(async move {
            let binary = explicit.or_else(discover_chromium_binary).ok_or_else(|| {
                "No Chromium-based browser found on this host (checked REDSTART_BROWSER_BIN, google-chrome, chromium, brave, microsoft-edge)."
                    .to_owned()
            })?;
            let session = ChromiumCdpSession::spawn(&binary, opts).await?;
            Ok(session as Arc<dyn VirtualDisplaySessionHandle>)
        })
    }
}

struct ChromiumCdpSession {
    rpc_tx: mpsc::Sender<PendingRpc>,
    next_id: AtomicU64,
    frame_tx: broadcast::Sender<Arc<CapturedFrame>>,
    frame_seq: Arc<AtomicU32>,
    state: Arc<Mutex<CdpSessionDims>>,
    guard: Arc<ChildGuard>,
    exit_rx: watch::Receiver<bool>,
    closed: AtomicBool,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for ChromiumCdpSession {
    fn drop(&mut self) {
        if let Ok(mut t) = self.task.lock()
            && let Some(handle) = t.take()
        {
            handle.abort();
        }
        self.guard.cleanup();
    }
}

impl ChromiumCdpSession {
    async fn spawn(binary: &Path, opts: VirtualDisplayLaunchOpts) -> Result<Arc<Self>, String> {
        let (width, height) = clamp_viewport_dimensions(opts.width, opts.height);
        let (max_fps, quality) = clamp_stream_quality(Some(opts.max_fps), Some(opts.quality));
        let initial_url = validate_sandbox_url(&opts.initial_url).map_err(|e| e.to_string())?;

        let profile_guard = TempProfileDirGuard::new(create_isolated_profile_dir()?);
        let mut cmd = build_chromium_command(binary, profile_guard.path(), width, height);
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "failed spawning headless browser `{}`: {e}",
                binary.display()
            )
        })?;
        let pid = child.id();
        let Some(stderr) = child.stderr.take() else {
            let _ = child.start_kill();
            return Err("browser stderr unavailable".to_owned());
        };
        let guard = ChildGuard::new(pid, profile_guard.disarm(), child);

        let debug_port = match wait_for_devtools_port(stderr).await {
            Ok(port) => port,
            Err(err) => {
                guard.cleanup_async().await;
                return Err(err);
            }
        };
        let page_ws_url = match resolve_page_ws_url(debug_port).await {
            Ok(url) => url,
            Err(err) => {
                guard.cleanup_async().await;
                return Err(err);
            }
        };
        let ws_stream = match tokio::time::timeout(
            CDP_STARTUP_TIMEOUT,
            tokio_tungstenite::connect_async(&page_ws_url),
        )
        .await
        {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(e)) => {
                guard.cleanup_async().await;
                return Err(format!("failed connecting to loopback CDP WebSocket: {e}"));
            }
            Err(_) => {
                guard.cleanup_async().await;
                return Err("timed out connecting to loopback CDP WebSocket".to_owned());
            }
        };

        let (frame_tx, _) = broadcast::channel(16);
        let (rpc_tx, rpc_rx) = mpsc::channel(64);
        let (exit_tx, exit_rx) = watch::channel(false);
        let frame_seq = Arc::new(AtomicU32::new(1));
        let state = Arc::new(Mutex::new(CdpSessionDims {
            width,
            height,
            url: "about:blank".to_owned(),
            title: String::new(),
            latest_frame: None,
        }));
        let min_frame_interval = Duration::from_millis(1000 / u64::from(max_fps.max(1)));
        let task = tokio::spawn(run_cdp_io_loop(
            ws_stream,
            CdpIoContext {
                rpc_rx,
                frame_tx: frame_tx.clone(),
                frame_seq: Arc::clone(&frame_seq),
                state: Arc::clone(&state),
                guard: Arc::clone(&guard),
                exit_tx,
                min_frame_interval,
            },
        ));

        let session = Arc::new(Self {
            rpc_tx,
            next_id: AtomicU64::new(1),
            frame_tx,
            frame_seq,
            state,
            guard,
            exit_rx,
            closed: AtomicBool::new(false),
            task: Mutex::new(Some(task)),
        });
        if let Err(err) = session
            .initialize_page(width, height, quality, initial_url)
            .await
        {
            session.close().await;
            return Err(err);
        }

        info!(
            browser = %binary.display(),
            port = debug_port,
            width,
            height,
            "Launched isolated sandboxed Chromium CDP virtual display"
        );
        Ok(session)
    }

    async fn initialize_page(
        &self,
        width: u16,
        height: u16,
        quality: u8,
        initial_url: String,
    ) -> Result<(), String> {
        self.call_cdp("Page.enable", json!({})).await?;
        self.call_cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": width,
                "height": height,
                "deviceScaleFactor": 1,
                "mobile": false,
            }),
        )
        .await?;
        self.call_cdp(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": quality,
                "maxWidth": width,
                "maxHeight": height,
                "everyNthFrame": 1,
            }),
        )
        .await?;
        if initial_url == "about:blank" {
            let _ = self.screenshot().await;
        } else {
            let _ = self.navigate(initial_url).await?;
        }
        Ok(())
    }

    async fn call_cdp(&self, method: &str, params: Value) -> Result<Value, String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("virtual display session closed".to_owned());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.rpc_tx
            .send(PendingRpc {
                id,
                method: method.to_owned(),
                params,
                reply: reply_tx,
            })
            .await
            .map_err(|_| "CDP transport closed".to_owned())?;
        tokio::time::timeout(CDP_RPC_TIMEOUT, reply_rx)
            .await
            .map_err(|_| format!("CDP call `{method}` timed out"))?
            .map_err(|_| format!("CDP call `{method}` cancelled"))?
    }

    async fn refresh_meta(&self) -> PageMeta {
        let eval = self
            .call_cdp(
                "Runtime.evaluate",
                json!({
                    "expression": "JSON.stringify({url: String(location.href || ''), title: String(document.title || '')})",
                    "returnByValue": true,
                }),
            )
            .await;
        if let Ok(res) = eval
            && let Some(raw) = res.pointer("/result/value").and_then(Value::as_str)
            && let Ok(parsed) = serde_json::from_str::<Value>(raw)
        {
            let url = parsed
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("about:blank")
                .to_owned();
            let title = sanitize_display_title(
                parsed
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            if let Ok(mut st) = self.state.lock() {
                st.url.clone_from(&url);
                st.title.clone_from(&title);
            }
            return PageMeta { url, title };
        }
        self.state.lock().map_or_else(
            |_| PageMeta {
                url: "about:blank".to_owned(),
                title: String::new(),
            },
            |st| PageMeta {
                url: st.url.clone(),
                title: st.title.clone(),
            },
        )
    }
}

impl VirtualDisplaySessionHandle for ChromiumCdpSession {
    fn subscribe_frames(&self) -> broadcast::Receiver<Arc<CapturedFrame>> {
        self.frame_tx.subscribe()
    }

    fn latest_frame(&self) -> Option<Arc<CapturedFrame>> {
        self.state.lock().ok().and_then(|s| s.latest_frame.clone())
    }

    fn navigate(&self, url: String) -> BoxFuture<'_, Result<PageMeta, String>> {
        Box::pin(async move {
            let safe_url = validate_sandbox_url(&url).map_err(|e| e.to_string())?;
            let res = self
                .call_cdp("Page.navigate", json!({ "url": safe_url }))
                .await?;
            if let Some(err_text) = res.get("errorText").and_then(Value::as_str)
                && !err_text.is_empty()
            {
                return Err(format!("navigation failed: {err_text}"));
            }
            if let Ok(mut st) = self.state.lock() {
                st.url = safe_url;
            }
            Ok(self.refresh_meta().await)
        })
    }

    fn history(&self, direction: HistoryDirection) -> BoxFuture<'_, Result<PageMeta, String>> {
        Box::pin(async move {
            match direction {
                HistoryDirection::Reload => {
                    self.call_cdp("Page.reload", json!({})).await?;
                }
                HistoryDirection::Back | HistoryDirection::Forward => {
                    let hist = self
                        .call_cdp("Page.getNavigationHistory", json!({}))
                        .await?;
                    let current_idx = hist
                        .get("currentIndex")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let entries = hist
                        .get("entries")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let target_idx = if matches!(direction, HistoryDirection::Back) {
                        current_idx - 1
                    } else {
                        current_idx + 1
                    };
                    if let Ok(idx) = usize::try_from(target_idx)
                        && let Some(entry_id) = entries
                            .get(idx)
                            .and_then(|e| e.get("id"))
                            .and_then(Value::as_i64)
                    {
                        self.call_cdp(
                            "Page.navigateToHistoryEntry",
                            json!({ "entryId": entry_id }),
                        )
                        .await?;
                    }
                }
            }
            Ok(self.refresh_meta().await)
        })
    }

    fn dispatch_input(&self, event: DisplayInputEvent) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (width, height) = self
                .state
                .lock()
                .map_or((1280, 800), |st| (st.width, st.height));
            let cmds = build_cdp_input_commands(&event, width, height)?;
            for cmd in cmds {
                self.call_cdp(cmd.method, cmd.params).await?;
            }
            Ok(())
        })
    }

    fn resize(&self, width: u16, height: u16) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (w, h) = clamp_viewport_dimensions(width, height);
            self.call_cdp(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": w,
                    "height": h,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                }),
            )
            .await?;
            if let Ok(mut st) = self.state.lock() {
                st.width = w;
                st.height = h;
            }
            Ok(())
        })
    }

    fn screenshot(&self) -> BoxFuture<'_, Result<CapturedFrame, String>> {
        Box::pin(async move {
            let res = self
                .call_cdp(
                    "Page.captureScreenshot",
                    json!({ "format": "jpeg", "quality": 80 }),
                )
                .await?;
            let data_b64 = res
                .get("data")
                .and_then(Value::as_str)
                .ok_or_else(|| "CDP screenshot returned empty payload".to_owned())?;
            let payload = BASE64
                .decode(data_b64)
                .map_err(|_| "invalid base64 screenshot payload".to_owned())?;
            if payload.len() + 16 > MAX_VDISPLAY_PLAINTEXT_BYTES {
                return Err("screenshot exceeds frame size limit".to_owned());
            }
            let (width, height) = self
                .state
                .lock()
                .map_or((1280, 800), |st| (st.width, st.height));
            let frame = CapturedFrame {
                format: VideoFrameFormat::Jpeg,
                width,
                height,
                seq: self.frame_seq.fetch_add(1, Ordering::Relaxed),
                payload,
            };
            let arc = Arc::new(frame.clone());
            if let Ok(mut st) = self.state.lock() {
                st.latest_frame = Some(Arc::clone(&arc));
            }
            let _ = self.frame_tx.send(arc);
            Ok(frame)
        })
    }

    fn current_meta(&self) -> BoxFuture<'_, PageMeta> {
        Box::pin(async move { self.refresh_meta().await })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.closed.store(true, Ordering::Release);
            if let Ok(mut t) = self.task.lock()
                && let Some(handle) = t.take()
            {
                handle.abort();
            }
            self.guard.cleanup_async().await;
        })
    }

    fn wait_exit(&self) -> BoxFuture<'_, String> {
        let mut rx = self.exit_rx.clone();
        Box::pin(async move {
            let _ = rx.wait_for(|&exited| exited).await;
            "browser process exited".to_owned()
        })
    }
}
