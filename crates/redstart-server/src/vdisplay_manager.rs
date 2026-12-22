//! Host-side manager for sandboxed virtual display sessions, control-mode arbitration,
//! viewer fanout, and idle eviction.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayReticle, VirtualDisplayFrame, VirtualDisplaySessionSummary,
    clamp_viewport_dimensions, sanitize_display_title, validate_sandbox_url,
};
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, watch};
use tracing::{info, warn};

use crate::db_attention::now_epoch_millis;
use crate::vdisplay_backend::{
    CapturedFrame, VirtualDisplayBackend, VirtualDisplayLaunchOpts, VirtualDisplaySessionHandle,
};
use crate::vdisplay_cdp::ChromiumCdpBackend;
use crate::vdisplay_handback::{PendingTakeover, TakeoverHandbackEvent};

/// Maximum concurrent sandboxed virtual browser sessions per host.
pub const MAX_VIRTUAL_DISPLAYS: usize = 4;
/// Idle timeout before an unviewed, inactive sandboxed browser is automatically reaped.
pub const VDISPLAY_IDLE_TIMEOUT_MS: i64 = 15 * 60 * 1000;
const DEFAULT_WS_PING_INTERVAL_MS: u64 = 30_000;

static DISPLAY_SEQ: AtomicU64 = AtomicU64::new(1);

/// Live event broadcast to all connected viewers of a single virtual display session.
#[derive(Debug, Clone)]
pub enum DisplayEvent {
    State(VirtualDisplaySessionSummary),
    Reticle(DisplayReticle),
    Closed(String),
}

pub(crate) struct ManagedDisplayEntry {
    pub(crate) handle: Arc<dyn VirtualDisplaySessionHandle>,
    pub(crate) summary: Mutex<VirtualDisplaySessionSummary>,
    pub(crate) pending_handback: Mutex<Option<PendingTakeover>>,
    pub(crate) closed: AtomicBool,
    pub(crate) event_tx: broadcast::Sender<DisplayEvent>,
    pub(crate) op_lock: AsyncMutex<()>,
}

#[derive(Default)]
struct SessionPool {
    sessions: HashMap<String, Arc<ManagedDisplayEntry>>,
    pending_launches: usize,
    shutting_down: bool,
}

struct PendingLaunchGuard {
    pool: Arc<Mutex<SessionPool>>,
    armed: bool,
}

impl PendingLaunchGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingLaunchGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut pool) = self.pool.lock()
        {
            pool.pending_launches = pool.pending_launches.saturating_sub(1);
        }
    }
}

/// Viewer attachment streams returned by [`VirtualDisplayManager::attach_viewer`].
pub struct AttachedViewer {
    pub summary: VirtualDisplaySessionSummary,
    pub latest_frame: Option<Arc<CapturedFrame>>,
    pub frame_rx: broadcast::Receiver<Arc<CapturedFrame>>,
    pub event_rx: broadcast::Receiver<DisplayEvent>,
}

/// Manages up to [`MAX_VIRTUAL_DISPLAYS`] isolated virtual browser sessions on this host.
pub struct VirtualDisplayManager {
    pub(crate) backend: Arc<dyn VirtualDisplayBackend>,
    computer_use_enabled: bool,
    pool: Arc<Mutex<SessionPool>>,
    phone_action_tx: Mutex<Option<broadcast::Sender<String>>>,
    handback_tx: Mutex<Option<mpsc::Sender<TakeoverHandbackEvent>>>,
    shutdown_tx: watch::Sender<bool>,
    self_weak: Weak<Self>,
    ws_ping_interval_ms: AtomicU64,
}

impl VirtualDisplayManager {
    /// Creates a production manager backed by host Chromium CDP (`computer_use_enabled` defaults off).
    #[must_use]
    pub fn new(computer_use_enabled: bool) -> Arc<Self> {
        Self::with_backend(Arc::new(ChromiumCdpBackend::new()), computer_use_enabled)
    }

    /// Creates a manager with an explicit backend (e.g. `MockVirtualDisplayBackend` in tests).
    #[must_use]
    pub fn with_backend(
        backend: Arc<dyn VirtualDisplayBackend>,
        computer_use_enabled: bool,
    ) -> Arc<Self> {
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let mgr = Arc::new_cyclic(|weak| Self {
            backend,
            computer_use_enabled,
            pool: Arc::new(Mutex::new(SessionPool::default())),
            phone_action_tx: Mutex::new(None),
            handback_tx: Mutex::new(None),
            shutdown_tx,
            self_weak: Weak::clone(weak),
            ws_ping_interval_ms: AtomicU64::new(DEFAULT_WS_PING_INTERVAL_MS),
        });

        let weak = Arc::downgrade(&mgr);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(60));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {
                            let Some(strong) = weak.upgrade() else { break };
                            strong.evict_idle_sessions().await;
                        }
                        changed = shutdown_rx.changed() => {
                            if changed.is_err() || *shutdown_rx.borrow() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        mgr
    }

    /// Attaches the server's `phone_action_tx` channel for live client notifications.
    pub fn attach_phone_action(&self, tx: broadcast::Sender<String>) {
        if let Ok(mut guard) = self.phone_action_tx.lock() {
            *guard = Some(tx);
        }
    }

    /// Attaches the async hand-back callback dispatcher channel used to wake requesting agents
    /// when a user hands control back after `desktop_request_human_takeover`.
    pub fn attach_handback_tx(&self, tx: mpsc::Sender<TakeoverHandbackEvent>) {
        if let Ok(mut guard) = self.handback_tx.lock() {
            *guard = Some(tx);
        }
    }

    pub(crate) fn phone_tx(&self) -> Option<broadcast::Sender<String>> {
        self.phone_action_tx.lock().ok().and_then(|g| g.clone())
    }

    pub(crate) fn dispatch_handback(&self, event: TakeoverHandbackEvent) {
        if let Ok(guard) = self.handback_tx.lock()
            && let Some(tx) = guard.as_ref()
            && tx.try_send(event).is_err()
        {
            warn!("Virtual display hand-back callback queue full or closed; dropping notice");
        }
    }

    /// Returns whether host opt-in computer use (`--enable-computer-use`) is enabled.
    #[must_use]
    pub const fn computer_use_enabled(&self) -> bool {
        self.computer_use_enabled
    }

    /// Lists all active virtual display sessions ordered by creation time.
    #[must_use]
    pub fn list_sessions(&self) -> Vec<VirtualDisplaySessionSummary> {
        let mut out: Vec<_> = self.pool.lock().map_or_default(|p| {
            p.sessions
                .values()
                .filter_map(|e| e.summary.lock().ok().map(|s| s.clone()))
                .collect()
        });
        out.sort_by_key(|s| s.created_at_ms);
        out
    }

    /// Looks up a single session summary by ID.
    #[must_use]
    pub fn get_summary(&self, id: &str) -> Option<VirtualDisplaySessionSummary> {
        let entry = self.entry(id)?;
        entry.summary.lock().ok().map(|s| s.clone())
    }

    /// Launches a new isolated virtual browser session (enforcing [`MAX_VIRTUAL_DISPLAYS`]).
    pub async fn create_session(
        &self,
        initial_url: Option<&str>,
        width: Option<u16>,
        height: Option<u16>,
        initial_mode: DisplayControlMode,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        let safe_url = validate_sandbox_url(initial_url.unwrap_or("about:blank"))
            .map_err(|e| e.to_string())?;
        let mut launch_guard = {
            let mut pool = self
                .pool
                .lock()
                .map_err(|_| "session pool poisoned".to_owned())?;
            if pool.shutting_down {
                return Err("virtual display manager is shutting down".to_owned());
            }
            if pool.sessions.len() + pool.pending_launches >= MAX_VIRTUAL_DISPLAYS {
                return Err(format!(
                    "maximum of {MAX_VIRTUAL_DISPLAYS} concurrent sandboxed virtual browsers reached; close one first"
                ));
            }
            pool.pending_launches += 1;
            PendingLaunchGuard {
                pool: Arc::clone(&self.pool),
                armed: true,
            }
        };

        let (w, h) = clamp_viewport_dimensions(
            width.unwrap_or(redstart_protocol::virtual_display::VDISPLAY_DEFAULT_WIDTH),
            height.unwrap_or(redstart_protocol::virtual_display::VDISPLAY_DEFAULT_HEIGHT),
        );
        let opts = VirtualDisplayLaunchOpts {
            initial_url: safe_url.clone(),
            width: w,
            height: h,
            ..VirtualDisplayLaunchOpts::default()
        };
        let handle = self.backend.launch(opts).await?;
        let meta = handle.current_meta().await;
        let now = now_epoch_millis();
        let id = generate_display_id();
        let summary = VirtualDisplaySessionSummary {
            id: id.clone(),
            backend: self.backend.backend_name().to_owned(),
            url: if meta.url.is_empty() {
                safe_url
            } else {
                meta.url
            },
            title: sanitize_display_title(&meta.title),
            width: w,
            height: h,
            control_mode: initial_mode,
            computer_use_enabled: self.computer_use_enabled,
            viewer_count: 0,
            created_at_ms: now,
            last_activity_ms: now,
            takeover_reason: None,
        };
        let (event_tx, _) = broadcast::channel(64);
        let entry = Arc::new(ManagedDisplayEntry {
            handle,
            summary: Mutex::new(summary.clone()),
            pending_handback: Mutex::new(None),
            closed: AtomicBool::new(false),
            event_tx,
            op_lock: AsyncMutex::new(()),
        });

        let insert_err = {
            let mut pool = self
                .pool
                .lock()
                .map_err(|_| "session pool poisoned".to_owned())?;
            launch_guard.disarm();
            pool.pending_launches = pool.pending_launches.saturating_sub(1);
            if pool.shutting_down {
                Some("virtual display manager is shutting down".to_owned())
            } else if pool.sessions.len() >= MAX_VIRTUAL_DISPLAYS {
                Some(format!(
                    "maximum of {MAX_VIRTUAL_DISPLAYS} concurrent sandboxed virtual browsers reached"
                ))
            } else {
                pool.sessions.insert(id.clone(), Arc::clone(&entry));
                None
            }
        };
        if let Some(err) = insert_err {
            entry.handle.close().await;
            return Err(err);
        }

        self.spawn_exit_watcher(id.clone(), Arc::clone(&entry.handle));

        info!(display_id = %id, backend = %summary.backend, "Created sandboxed virtual display");
        self.broadcast_phone_event("vdisplay_changed", Some(&summary));
        Ok(summary)
    }

    fn spawn_exit_watcher(
        &self,
        watch_id: String,
        watch_handle: Arc<dyn VirtualDisplaySessionHandle>,
    ) {
        if let Some(mgr) = self.self_weak.upgrade() {
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                tokio::select! {
                    reason = watch_handle.wait_exit() => {
                        mgr.close_session(&watch_id, &reason).await;
                    }
                    _ = shutdown_rx.changed() => {}
                }
            });
        }
    }

    /// Closes a session, kills its isolated browser process, and notifies viewers.
    pub async fn close_session(&self, id: &str, reason: &str) -> bool {
        let removed = self
            .pool
            .lock()
            .ok()
            .and_then(|mut p| p.sessions.remove(id));
        let Some(entry) = removed else {
            return false;
        };
        entry.closed.store(true, Ordering::Release);
        if let Ok(mut pending) = entry.pending_handback.lock() {
            *pending = None;
        }
        let _ = entry.event_tx.send(DisplayEvent::Closed(reason.to_owned()));
        entry.handle.close().await;
        info!(display_id = %id, reason, "Closed sandboxed virtual display");
        self.broadcast_phone_event("vdisplay_changed", None);
        true
    }

    /// Shuts down all active virtual display sessions cleanly (called on server exit).
    pub async fn shutdown_all(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut guard) = self.handback_tx.lock() {
            *guard = None;
        }
        let all: Vec<(String, Arc<ManagedDisplayEntry>)> =
            self.pool.lock().map_or_default(|mut p| {
                p.shutting_down = true;
                p.sessions.drain().collect()
            });
        for (id, entry) in all {
            entry.closed.store(true, Ordering::Release);
            if let Ok(mut pending) = entry.pending_handback.lock() {
                *pending = None;
            }
            let _ = entry
                .event_tx
                .send(DisplayEvent::Closed("server shutting down".to_owned()));
            entry.handle.close().await;
            info!(display_id = %id, "Shut down sandboxed virtual display");
        }
    }

    /// Registers a viewer WebSocket subscription and returns initial summary + frame/event streams.
    pub fn attach_viewer(&self, id: &str) -> Result<AttachedViewer, String> {
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let summary = {
            let mut s = entry
                .summary
                .lock()
                .map_err(|_| "summary lock poisoned".to_owned())?;
            s.viewer_count = s.viewer_count.saturating_add(1);
            s.last_activity_ms = now_epoch_millis();
            s.clone()
        };
        let _ = entry.event_tx.send(DisplayEvent::State(summary.clone()));
        Ok(AttachedViewer {
            summary,
            latest_frame: entry.handle.latest_frame(),
            frame_rx: entry.handle.subscribe_frames(),
            event_rx: entry.event_tx.subscribe(),
        })
    }

    /// Returns the WebSocket Ping liveness interval used by `/ws/vdisplay` streams.
    #[must_use]
    pub fn ws_ping_interval(&self) -> Duration {
        Duration::from_millis(self.ws_ping_interval_ms.load(Ordering::Relaxed).max(10))
    }

    /// Overrides the WebSocket Ping liveness interval (used by deterministic integration tests).
    pub fn set_ws_ping_interval(&self, interval: Duration) {
        let ms = u64::try_from(interval.as_millis())
            .unwrap_or(u64::MAX)
            .max(10);
        self.ws_ping_interval_ms.store(ms, Ordering::Relaxed);
    }

    /// Decrements the viewer count when a `/ws/vdisplay` client disconnects.
    /// When `record_activity` is `false` (e.g., unresponsive ping-timeout disconnect),
    /// `last_activity_ms` is preserved so the idle reaper clock is not reset.
    pub fn detach_viewer(&self, id: &str, record_activity: bool) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        if let Ok(mut s) = entry.summary.lock() {
            s.viewer_count = s.viewer_count.saturating_sub(1);
            if record_activity {
                s.last_activity_ms = now_epoch_millis();
            }
            let _ = entry.event_tx.send(DisplayEvent::State(s.clone()));
        }
    }

    pub(crate) fn entry(&self, id: &str) -> Option<Arc<ManagedDisplayEntry>> {
        self.pool
            .lock()
            .ok()
            .and_then(|p| p.sessions.get(id).cloned())
    }

    async fn evict_idle_sessions(&self) {
        let now = now_epoch_millis();
        let stale_ids: Vec<String> = self.pool.lock().map_or_default(|p| {
            p.sessions
                .iter()
                .filter_map(|(id, entry)| {
                    let s = entry.summary.lock().ok()?;
                    if s.viewer_count == 0
                        && now.saturating_sub(s.last_activity_ms) >= VDISPLAY_IDLE_TIMEOUT_MS
                    {
                        Some(id.clone())
                    } else {
                        None
                    }
                })
                .collect()
        });
        for id in stale_ids {
            warn!(display_id = %id, "Reaping idle sandboxed virtual display");
            self.close_session(&id, "closed due to inactivity").await;
        }
    }
}

/// Converts a backend [`CapturedFrame`] into a wire [`VirtualDisplayFrame::VideoFrame`].
#[must_use]
pub fn captured_to_wire_frame(frame: &CapturedFrame) -> VirtualDisplayFrame {
    VirtualDisplayFrame::VideoFrame {
        format: frame.format,
        width: frame.width,
        height: frame.height,
        seq: frame.seq,
        payload: frame.payload.clone(),
    }
}

fn generate_display_id() -> String {
    let seq = DISPLAY_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut rnd = [0u8; 4];
    let _ = getrandom::fill(&mut rnd);
    format!("vd-{seq}-{:08x}", u32::from_le_bytes(rnd))
}
