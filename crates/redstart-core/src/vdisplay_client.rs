//! End-to-end encrypted `/ws/vdisplay` WebSocket client exported across `UniFFI` so
//! Android (and future mobile/native clients) stay thin while Rust owns ECDH + AES-256-GCM
//! framing, binary video decoding metadata, reticle dispatch, and input serialization.

#[path = "vdisplay_transport.rs"]
mod vdisplay_transport;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayInputEvent, DisplayPointerAction, HistoryDirection,
    MAX_VDISPLAY_WIRE_FRAME_BYTES, MouseButton, VirtualDisplayFrame, clamp_viewport_dimensions,
    validate_sandbox_url,
};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use self::vdisplay_transport::{
    VDISPLAY_CONNECT_TIMEOUT, build_vdisplay_ws_request, perform_vdisplay_handshake,
    run_vdisplay_io,
};
use crate::api::{CoreDisplayReticle, CoreVirtualDisplaySummary};
use crate::{MAX_FFI_ERROR_CHARS, RedstartError, ensure_rustls_provider, truncate_chars};

const VDISPLAY_OUTBOUND_CAPACITY: usize = 64;
const MAX_VDISPLAY_WS_MESSAGE_BYTES: usize = MAX_VDISPLAY_WIRE_FRAME_BYTES + 1024;

/// Callback implemented by Kotlin/iOS clients to render live encrypted virtual browser frames.
#[uniffi::export(callback_interface)]
pub trait VirtualDisplayEventListener: Send + Sync {
    fn on_connected(&self, fingerprint: String, summary: CoreVirtualDisplaySummary);
    fn on_frame(&self, width: u16, height: u16, seq: u32, mime_type: String, image_bytes: Vec<u8>);
    fn on_state_changed(&self, summary: CoreVirtualDisplaySummary);
    fn on_reticle(&self, reticle: CoreDisplayReticle);
    fn on_error(&self, message: String);
    fn on_closed(&self, reason: String);
}

struct ActiveDisplayConn {
    outbound_tx: mpsc::Sender<VirtualDisplayFrame>,
    task: tokio::task::JoinHandle<()>,
}

/// Stateful E2EE virtual display WebSocket client exported to Android via `UniFFI`.
#[derive(uniffi::Object)]
pub struct RedstartVirtualDisplayClient {
    url: String,
    token: Option<String>,
    listener: Arc<dyn VirtualDisplayEventListener>,
    epoch: Arc<AtomicU64>,
    conn: Arc<StdMutex<Option<ActiveDisplayConn>>>,
}

impl Drop for RedstartVirtualDisplayClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl RedstartVirtualDisplayClient {
    /// Creates a new E2EE virtual display client targeting `url` (e.g., `wss://host/ws/vdisplay`).
    #[uniffi::constructor]
    #[must_use]
    pub fn new(
        url: String,
        token: Option<String>,
        listener: Box<dyn VirtualDisplayEventListener>,
    ) -> Arc<Self> {
        Arc::new(Self {
            url,
            token,
            listener: Arc::from(listener),
            epoch: Arc::new(AtomicU64::new(0)),
            conn: Arc::new(StdMutex::new(None)),
        })
    }

    /// Connects to `/ws/vdisplay`, completes P-256 ECDH + HKDF-SHA256 handshake, and starts
    /// streaming encrypted frames & control events to the listener.
    pub async fn connect(
        &self,
        display_id: String,
        max_fps: u8,
        quality: u8,
    ) -> Result<(), RedstartError> {
        let request = build_vdisplay_ws_request(&self.url, self.token.as_deref())?;
        ensure_rustls_provider();

        let my_epoch = self.advance_epoch_and_abort_prior();

        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_VDISPLAY_WS_MESSAGE_BYTES);
        ws_config.max_frame_size = Some(MAX_VDISPLAY_WS_MESSAGE_BYTES);

        let (mut ws_stream, _) = tokio::time::timeout(
            VDISPLAY_CONNECT_TIMEOUT,
            connect_async_with_config(request, Some(ws_config), false),
        )
        .await
        .map_err(|_| RedstartError::ConnectionFailed {
            reason: "Virtual Display connection timed out".to_owned(),
        })?
        .map_err(|err| RedstartError::ConnectionFailed {
            reason: truncate_chars(&err.to_string(), MAX_FFI_ERROR_CHARS),
        })?;

        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        let (cipher, fingerprint, initial_summary) =
            perform_vdisplay_handshake(&mut ws_stream, display_id, max_fps, quality).await?;

        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        let (seal, open) = cipher.into_split();
        let (outbound_tx, outbound_rx) = mpsc::channel(VDISPLAY_OUTBOUND_CAPACITY);
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
        let listener = Arc::clone(&self.listener);
        let listener_for_io = Arc::clone(&self.listener);
        let epoch_ref = Arc::clone(&self.epoch);

        let committed = if let Ok(mut guard) = self.conn.lock() {
            if self.epoch.load(Ordering::SeqCst) == my_epoch {
                let task = tokio::spawn(async move {
                    if ready_rx.await.is_ok() {
                        run_vdisplay_io(
                            ws_stream,
                            seal,
                            open,
                            outbound_rx,
                            listener_for_io,
                            epoch_ref,
                            my_epoch,
                        )
                        .await;
                    }
                });
                if let Some(prev) = guard.replace(ActiveDisplayConn { outbound_tx, task }) {
                    prev.task.abort();
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        if !committed {
            return Err(RedstartError::NotConnected);
        }

        listener.on_connected(fingerprint, initial_summary);
        let _ = ready_tx.send(());
        Ok(())
    }

    /// Disconnects the local E2EE viewer stream without closing the remote virtual browser.
    pub fn disconnect(&self) {
        let _ = self.advance_epoch_and_abort_prior();
    }

    /// Transitions control mode (`agent_autonomous`, `human_control`, or `paused`).
    #[must_use]
    pub fn set_control_mode(&self, mode: &str) -> bool {
        let Some(parsed) = DisplayControlMode::from_wire(mode) else {
            return false;
        };
        self.try_enqueue(VirtualDisplayFrame::Control { mode: parsed })
    }

    /// Sends a pointer event (`move`, `down`, `up`, `click`, `double_click`) in viewport CSS coords.
    #[must_use]
    pub fn send_pointer(&self, action: &str, x: f64, y: f64, button: &str) -> bool {
        let act = match action.trim() {
            "move" => DisplayPointerAction::Move,
            "down" => DisplayPointerAction::Down,
            "up" => DisplayPointerAction::Up,
            "double_click" => DisplayPointerAction::DoubleClick,
            _ => DisplayPointerAction::Click,
        };
        let btn = match button.trim() {
            "middle" => MouseButton::Middle,
            "right" => MouseButton::Right,
            _ => MouseButton::Left,
        };
        self.try_enqueue(VirtualDisplayFrame::Input(DisplayInputEvent::Pointer {
            action: act,
            x,
            y,
            button: btn,
        }))
    }

    /// Sends a wheel/scroll event in viewport CSS coords.
    #[must_use]
    pub fn send_wheel(&self, x: f64, y: f64, delta_x: f64, delta_y: f64) -> bool {
        self.try_enqueue(VirtualDisplayFrame::Input(DisplayInputEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        }))
    }

    /// Sends a keyboard key event (`Enter`, `Backspace`, `Tab`, `Escape`, arrows, or single char).
    #[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
    #[must_use]
    pub fn send_key(
        &self,
        key: String,
        down: bool,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
    ) -> bool {
        self.try_enqueue(VirtualDisplayFrame::Input(DisplayInputEvent::Key {
            key,
            down,
            shift,
            ctrl,
            alt,
            meta,
        }))
    }

    /// Inserts text into the focused element inside the virtual browser.
    #[must_use]
    pub fn send_text(&self, text: String) -> bool {
        self.try_enqueue(VirtualDisplayFrame::Input(DisplayInputEvent::Text { text }))
    }

    /// Navigates the virtual browser to a validated `http://`, `https://`, or `about:blank` URL.
    #[must_use]
    pub fn navigate(&self, url: &str) -> bool {
        let Ok(safe) = validate_sandbox_url(url) else {
            return false;
        };
        self.try_enqueue(VirtualDisplayFrame::Input(DisplayInputEvent::Navigate {
            url: safe,
        }))
    }

    /// Triggers browser history navigation (`back`, `forward`, or `reload`).
    #[must_use]
    pub fn history(&self, direction: &str) -> bool {
        let dir = match direction.trim() {
            "back" => HistoryDirection::Back,
            "forward" => HistoryDirection::Forward,
            _ => HistoryDirection::Reload,
        };
        self.try_enqueue(VirtualDisplayFrame::Input(DisplayInputEvent::History {
            direction: dir,
        }))
    }

    /// Requests a viewport resize in CSS pixels.
    #[must_use]
    pub fn resize(&self, width: u16, height: u16) -> bool {
        let (w, h) = clamp_viewport_dimensions(width, height);
        self.try_enqueue(VirtualDisplayFrame::Resize {
            width: w,
            height: h,
        })
    }

    /// Requests closing the remote sandboxed browser session.
    #[must_use]
    pub fn close_remote(&self, reason: String) -> bool {
        self.try_enqueue(VirtualDisplayFrame::Closed { reason })
    }
}

impl RedstartVirtualDisplayClient {
    fn advance_epoch_and_abort_prior(&self) -> u64 {
        let (next_epoch, prev) = if let Ok(mut guard) = self.conn.lock() {
            let e = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
            (e, guard.take())
        } else {
            (self.epoch.fetch_add(1, Ordering::SeqCst) + 1, None)
        };
        if let Some(prev) = prev {
            prev.task.abort();
        }
        next_epoch
    }

    fn try_enqueue(&self, frame: VirtualDisplayFrame) -> bool {
        let tx = self
            .conn
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.outbound_tx.clone()));
        tx.is_some_and(|sender| sender.try_send(frame).is_ok())
    }
}
