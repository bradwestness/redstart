//! Backend abstraction, host Chromium binary discovery, and deterministic mock backend
//! for Redstart's sandboxed virtual browser viewport.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use redstart_protocol::virtual_display::{
    DisplayInputEvent, HistoryDirection, VDISPLAY_DEFAULT_HEIGHT, VDISPLAY_DEFAULT_WIDTH,
    VideoFrameFormat, clamp_stream_quality, clamp_viewport_dimensions, sanitize_display_title,
};
use tokio::sync::broadcast;

/// Boxed future helper for object-safe async backend traits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Launch configuration for creating a new sandboxed virtual display session.
#[derive(Debug, Clone)]
pub struct VirtualDisplayLaunchOpts {
    pub initial_url: String,
    pub width: u16,
    pub height: u16,
    pub max_fps: u8,
    pub quality: u8,
}

impl Default for VirtualDisplayLaunchOpts {
    fn default() -> Self {
        let (max_fps, quality) = clamp_stream_quality(None, None);
        Self {
            initial_url: "about:blank".to_owned(),
            width: VDISPLAY_DEFAULT_WIDTH,
            height: VDISPLAY_DEFAULT_HEIGHT,
            max_fps,
            quality,
        }
    }
}

/// Encoded screencast or screenshot frame produced by a backend.
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub format: VideoFrameFormat,
    pub width: u16,
    pub height: u16,
    pub seq: u32,
    pub payload: Vec<u8>,
}

/// Current URL and document title reported by a virtual browser session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMeta {
    pub url: String,
    pub title: String,
}

/// Live handle to a single isolated virtual browser/display instance.
pub trait VirtualDisplaySessionHandle: Send + Sync {
    /// Subscribes to live screencast frames.
    fn subscribe_frames(&self) -> broadcast::Receiver<Arc<CapturedFrame>>;

    /// Returns the most recently captured frame, if any.
    fn latest_frame(&self) -> Option<Arc<CapturedFrame>>;

    /// Navigates the sandboxed viewport to an already-validated URL.
    fn navigate(&self, url: String) -> BoxFuture<'_, Result<PageMeta, String>>;

    /// Navigates browser history (`Back`, `Forward`, or `Reload`).
    fn history(&self, direction: HistoryDirection) -> BoxFuture<'_, Result<PageMeta, String>>;

    /// Dispatches a pointer, wheel, key, or text input event into the isolated viewport.
    fn dispatch_input(&self, event: DisplayInputEvent) -> BoxFuture<'_, Result<(), String>>;

    /// Resizes the virtual browser viewport.
    fn resize(&self, width: u16, height: u16) -> BoxFuture<'_, Result<(), String>>;

    /// Captures a fresh screenshot on demand (e.g., for `desktop_screenshot`).
    fn screenshot(&self) -> BoxFuture<'_, Result<CapturedFrame, String>>;

    /// Queries the current URL and page title.
    fn current_meta(&self) -> BoxFuture<'_, PageMeta>;

    /// Terminates the isolated browser process and cleans up its temporary profile directory.
    fn close(&self) -> BoxFuture<'_, ()>;

    /// Resolves with a reason string if the underlying browser process exits unexpectedly.
    fn wait_exit(&self) -> BoxFuture<'_, String> {
        Box::pin(std::future::pending())
    }
}

/// Pluggable backend factory (zero-setup host Chromium CDP today; optional Podman/Wayland later).
pub trait VirtualDisplayBackend: Send + Sync {
    /// Short identifier advertised in session summaries (e.g. `"chromium-cdp"`).
    fn backend_name(&self) -> &'static str;

    /// Launches a fresh isolated virtual display instance.
    fn launch(
        &self,
        opts: VirtualDisplayLaunchOpts,
    ) -> BoxFuture<'_, Result<Arc<dyn VirtualDisplaySessionHandle>, String>>;
}

const BROWSER_CANDIDATES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "brave",
    "microsoft-edge",
    "microsoft-edge-stable",
];

/// Auto-discovers a host Chromium-family browser binary (`REDSTART_BROWSER_BIN`, `$PATH`,
/// or standard platform installation paths) without requiring any extra setup.
#[must_use]
pub fn discover_chromium_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("REDSTART_BROWSER_BIN") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in BROWSER_CANDIDATES {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
                #[cfg(windows)]
                {
                    let exe = dir.join(format!("{name}.exe"));
                    if exe.is_file() {
                        return Some(exe);
                    }
                }
            }
        }
    }

    for fixed in platform_browser_paths() {
        let p = Path::new(fixed);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }

    None
}

#[cfg(target_os = "macos")]
fn platform_browser_paths() -> &'static [&'static str] {
    &[
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ]
}

#[cfg(target_os = "windows")]
fn platform_browser_paths() -> &'static [&'static str] {
    &[
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
    ]
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_browser_paths() -> &'static [&'static str] {
    &[
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/brave-browser",
        "/usr/bin/microsoft-edge",
        "/snap/bin/chromium",
    ]
}

/// Deterministic in-memory virtual display backend for unit and integration tests.
#[derive(Debug, Default)]
pub struct MockVirtualDisplayBackend {
    pub recorded_events: Arc<Mutex<Vec<String>>>,
}

impl MockVirtualDisplayBackend {
    /// Creates a new deterministic mock backend.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a snapshot of all recorded operations across mock sessions.
    #[must_use]
    pub fn events(&self) -> Vec<String> {
        self.recorded_events.lock().map_or_default(|g| g.clone())
    }
}

impl VirtualDisplayBackend for MockVirtualDisplayBackend {
    fn backend_name(&self) -> &'static str {
        "mock-cdp"
    }

    fn launch(
        &self,
        opts: VirtualDisplayLaunchOpts,
    ) -> BoxFuture<'_, Result<Arc<dyn VirtualDisplaySessionHandle>, String>> {
        let recorded = Arc::clone(&self.recorded_events);
        Box::pin(async move {
            let (width, height) = clamp_viewport_dimensions(opts.width, opts.height);
            let session = Arc::new(MockVirtualDisplaySession::new(
                opts.initial_url,
                width,
                height,
                recorded,
            ));
            Ok(session as Arc<dyn VirtualDisplaySessionHandle>)
        })
    }
}

struct MockSessionState {
    url: String,
    title: String,
    width: u16,
    height: u16,
    history: Vec<String>,
    history_idx: usize,
    latest: Option<Arc<CapturedFrame>>,
    closed: bool,
}

struct MockVirtualDisplaySession {
    state: Mutex<MockSessionState>,
    seq: AtomicU32,
    tx: broadcast::Sender<Arc<CapturedFrame>>,
    recorded: Arc<Mutex<Vec<String>>>,
}

// Valid minimal 1x1 PNG bytes for deterministic image-decode testing across Rust, Web, and Android.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

impl MockVirtualDisplaySession {
    fn new(
        initial_url: String,
        width: u16,
        height: u16,
        recorded: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        let (tx, _) = broadcast::channel(32);
        let title = sanitize_display_title(&format!("Mock: {initial_url}"));
        let frame = Arc::new(CapturedFrame {
            format: VideoFrameFormat::Png,
            width,
            height,
            seq: 1,
            payload: TINY_PNG.to_vec(),
        });
        let _ = tx.send(Arc::clone(&frame));
        if let Ok(mut log) = recorded.lock() {
            log.push(format!("launch:{initial_url}"));
        }
        Self {
            state: Mutex::new(MockSessionState {
                url: initial_url.clone(),
                title,
                width,
                height,
                history: vec![initial_url],
                history_idx: 0,
                latest: Some(frame),
                closed: false,
            }),
            seq: AtomicU32::new(2),
            tx,
            recorded,
        }
    }

    fn emit_frame(&self, width: u16, height: u16) -> Arc<CapturedFrame> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let frame = Arc::new(CapturedFrame {
            format: VideoFrameFormat::Png,
            width,
            height,
            seq,
            payload: TINY_PNG.to_vec(),
        });
        if let Ok(mut st) = self.state.lock() {
            st.latest = Some(Arc::clone(&frame));
        }
        let _ = self.tx.send(Arc::clone(&frame));
        frame
    }

    fn record(&self, msg: String) {
        if let Ok(mut log) = self.recorded.lock() {
            log.push(msg);
        }
    }
}

impl VirtualDisplaySessionHandle for MockVirtualDisplaySession {
    fn subscribe_frames(&self) -> broadcast::Receiver<Arc<CapturedFrame>> {
        self.tx.subscribe()
    }

    fn latest_frame(&self) -> Option<Arc<CapturedFrame>> {
        self.state.lock().ok().and_then(|s| s.latest.clone())
    }

    fn navigate(&self, url: String) -> BoxFuture<'_, Result<PageMeta, String>> {
        Box::pin(async move {
            let (width, height, meta) = {
                let mut st = self
                    .state
                    .lock()
                    .map_err(|_| "mock lock poisoned".to_owned())?;
                if st.closed {
                    return Err("virtual display session closed".to_owned());
                }
                st.url.clone_from(&url);
                st.title = sanitize_display_title(&format!("Mock: {url}"));
                let next_idx = st.history_idx + 1;
                st.history.truncate(next_idx);
                st.history.push(url.clone());
                st.history_idx = st.history.len().saturating_sub(1);
                (
                    st.width,
                    st.height,
                    PageMeta {
                        url: st.url.clone(),
                        title: st.title.clone(),
                    },
                )
            };
            self.record(format!("navigate:{url}"));
            self.emit_frame(width, height);
            Ok(meta)
        })
    }

    fn history(&self, direction: HistoryDirection) -> BoxFuture<'_, Result<PageMeta, String>> {
        Box::pin(async move {
            let (width, height, meta) = {
                let mut st = self
                    .state
                    .lock()
                    .map_err(|_| "mock lock poisoned".to_owned())?;
                if st.closed {
                    return Err("virtual display session closed".to_owned());
                }
                match direction {
                    HistoryDirection::Back if st.history_idx > 0 => {
                        st.history_idx -= 1;
                        let target = st.history[st.history_idx].clone();
                        st.url.clone_from(&target);
                        st.title = sanitize_display_title(&format!("Mock: {target}"));
                    }
                    HistoryDirection::Forward if st.history_idx + 1 < st.history.len() => {
                        st.history_idx += 1;
                        let target = st.history[st.history_idx].clone();
                        st.url.clone_from(&target);
                        st.title = sanitize_display_title(&format!("Mock: {target}"));
                    }
                    HistoryDirection::Back
                    | HistoryDirection::Forward
                    | HistoryDirection::Reload => {}
                }
                (
                    st.width,
                    st.height,
                    PageMeta {
                        url: st.url.clone(),
                        title: st.title.clone(),
                    },
                )
            };
            self.record(format!("history:{direction:?}"));
            self.emit_frame(width, height);
            Ok(meta)
        })
    }

    fn dispatch_input(&self, event: DisplayInputEvent) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (width, height) = {
                let st = self
                    .state
                    .lock()
                    .map_err(|_| "mock lock poisoned".to_owned())?;
                if st.closed {
                    return Err("virtual display session closed".to_owned());
                }
                (st.width, st.height)
            };
            self.record(format!("input:{event:?}"));
            self.emit_frame(width, height);
            Ok(())
        })
    }

    fn resize(&self, width: u16, height: u16) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (w, h) = clamp_viewport_dimensions(width, height);
            {
                let mut st = self
                    .state
                    .lock()
                    .map_err(|_| "mock lock poisoned".to_owned())?;
                if st.closed {
                    return Err("virtual display session closed".to_owned());
                }
                st.width = w;
                st.height = h;
            }
            self.record(format!("resize:{w}x{h}"));
            self.emit_frame(w, h);
            Ok(())
        })
    }

    fn screenshot(&self) -> BoxFuture<'_, Result<CapturedFrame, String>> {
        Box::pin(async move {
            let (width, height) = {
                let st = self
                    .state
                    .lock()
                    .map_err(|_| "mock lock poisoned".to_owned())?;
                if st.closed {
                    return Err("virtual display session closed".to_owned());
                }
                (st.width, st.height)
            };
            let frame = self.emit_frame(width, height);
            Ok((*frame).clone())
        })
    }

    fn current_meta(&self) -> BoxFuture<'_, PageMeta> {
        Box::pin(async move {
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
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Ok(mut st) = self.state.lock() {
                st.closed = true;
            }
            self.record("close".to_owned());
        })
    }
}
