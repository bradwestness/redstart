use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    McpServerSpec, PairingUri, PromptAudio, PromptImage, PromptResource, build_cancel_notification,
    build_close_session_request, build_fork_session_request, build_initialize_request,
    build_list_sessions_request, build_permission_response, build_permission_response_with_answers,
    build_ping_request, build_prompt_request_full, build_resume_session_request,
    build_session_lifecycle_request, build_set_config_option_request, format_rpc_error,
    parse_agent_capabilities, parse_agent_info, parse_available_commands, parse_config_options,
    parse_context_usage, parse_permission_request, parse_plan_update, parse_session_info_update,
    parse_session_list, parse_session_text_delta, parse_session_thought_delta, parse_stop_reason,
    parse_tool_call_update, parse_user_text_delta,
};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tracing::{debug, warn};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_FFI_ERROR_CHARS: usize = 4096;
const MAX_FFI_RAW_NOTIFICATION_CHARS: usize = 65_536;

uniffi::setup_scaffolding!();

/// Errors returned across the `UniFFI` boundary to Kotlin/Android.
#[derive(Debug, Error, uniffi::Error)]
pub enum RedstartError {
    #[error("invalid WebSocket URL: {reason}")]
    InvalidUrl { reason: String },

    #[error("not connected to Redstart server")]
    NotConnected,

    #[error("connection failed: {reason}")]
    ConnectionFailed { reason: String },

    #[error("ACP request failed: {reason}")]
    RequestFailed { reason: String },
}

/// Decoded `redstart://connect?...` pairing configuration exported to Kotlin.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairingConfig {
    pub url: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub token: Option<String>,
}

impl std::fmt::Debug for PairingConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingConfig")
            .field("url", &self.url)
            .field("name", &self.name)
            .field("cwd", &self.cwd)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Parses a `redstart://connect?...` QR or deep-link URI.
#[uniffi::export]
#[must_use]
pub fn parse_pairing_uri(raw: &str) -> Option<PairingConfig> {
    PairingUri::parse_uri(raw).map(|p| PairingConfig {
        url: p.url,
        name: p.name,
        cwd: p.cwd,
        token: p.token,
    })
}

/// Summary of an existing ACP session returned by `list_sessions_parsed`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionInfo {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// A single step in an ACP execution plan checklist.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanStep {
    pub content: String,
    pub status: String,
}

/// Image attachment passed across `UniFFI` for multimodal ACP `session/prompt` calls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptImageAttachment {
    pub mime_type: String,
    pub data_base64: String,
}

/// Audio attachment passed across `UniFFI` for multimodal ACP `session/prompt` calls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptAudioAttachment {
    pub mime_type: String,
    pub data_base64: String,
}

/// Embedded resource / link attachment passed across `UniFFI` for ACP `session/prompt` calls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptResourceAttachment {
    pub uri: String,
    pub name: Option<String>,
    pub mime_type: Option<String>,
    pub text: Option<String>,
}

/// HTTP/SSE MCP server profile passed across `UniFFI` when creating or loading sessions.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct McpServerConfig {
    pub name: String,
    pub url: String,
}

/// Capabilities advertised by the connected ACP agent during `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
#[allow(clippy::struct_excessive_bools)]
pub struct AgentCapabilitiesInfo {
    pub load_session: bool,
    pub list_sessions: bool,
    pub resume_session: bool,
    pub fork_session: bool,
    pub close_session: bool,
    pub image_prompt: bool,
    pub audio_prompt: bool,
    pub embedded_context: bool,
}

/// A slash command advertised by the connected ACP agent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SlashCommandInfo {
    pub name: String,
    pub description: String,
}

/// A selectable choice for an ACP session configuration option.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConfigOptionChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

/// A live ACP session configuration option (model, mode, reasoning effort, etc.).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConfigOptionInfo {
    pub id: String,
    pub name: String,
    pub category: Option<String>,
    pub current_value: String,
    pub options: Vec<ConfigOptionChoice>,
}

/// A selectable option inside an agent `AskUserQuestion` prompt.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UserQuestionOptionInfo {
    pub label: String,
    pub description: Option<String>,
}

/// A structured question attached to an ACP `session/request_permission` prompt.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UserQuestionInfo {
    pub question: String,
    pub header: Option<String>,
    pub options: Vec<UserQuestionOptionInfo>,
    pub multi_select: bool,
}

/// A selectable option on an ACP `session/request_permission` card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: Option<String>,
}

/// High-level connection lifecycle state for UI binding.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error { message: String },
}

/// Streaming events pushed from Rust into the Android Compose layer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RedstartEvent {
    ConnectionChanged {
        state: ConnectionState,
    },
    AgentInitialized {
        name: String,
        version: String,
    },
    AgentCapabilitiesUpdated {
        capabilities: AgentCapabilitiesInfo,
    },
    UserTextDelta {
        session_id: String,
        text: String,
    },
    TextDelta {
        session_id: String,
        text: String,
    },
    ThoughtDelta {
        session_id: String,
        text: String,
    },
    ToolCall {
        session_id: String,
        tool_call_id: String,
        title: String,
        kind: Option<String>,
        status: String,
        detail: Option<String>,
    },
    PlanUpdate {
        session_id: String,
        steps: Vec<PlanStep>,
    },
    AvailableCommands {
        session_id: String,
        commands: Vec<SlashCommandInfo>,
    },
    ConfigOptionsUpdated {
        options: Vec<ConfigOptionInfo>,
    },
    UsageUpdated {
        used_tokens: u64,
        max_tokens: u64,
    },
    SessionInfoUpdated {
        session_id: String,
        title: String,
    },
    TurnFinished {
        session_id: String,
        stop_reason: Option<String>,
    },
    PermissionRequest {
        request_id: u64,
        session_id: String,
        title: String,
        options: Vec<PermissionOption>,
        questions: Vec<UserQuestionInfo>,
    },
    RawNotification {
        json: String,
    },
    ProtocolError {
        message: String,
    },
}

/// Callback implemented in Kotlin (Jetpack Compose `ViewModel`) to observe live ACP events.
#[uniffi::export(callback_interface)]
pub trait RedstartEventListener: Send + Sync {
    fn on_event(&self, event: RedstartEvent);
}

type PendingMap = Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, RedstartError>>>>>;

struct ActiveConnection {
    epoch: u64,
    outbound_tx: mpsc::Sender<String>,
    pending: PendingMap,
    task: tokio::task::JoinHandle<()>,
}

struct PendingDrainGuard {
    pending: PendingMap,
}

impl Drop for PendingDrainGuard {
    fn drop(&mut self) {
        drain_pending(&self.pending);
    }
}

struct PendingEntryGuard {
    pending: PendingMap,
    id: u64,
    armed: bool,
}

impl Drop for PendingEntryGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut guard) = self.pending.lock()
        {
            guard.remove(&self.id);
        }
    }
}

fn drain_pending(pending: &PendingMap) {
    if let Ok(mut guard) = pending.lock() {
        for (_, tx) in guard.drain() {
            let _ = tx.send(Err(RedstartError::NotConnected));
        }
    }
}

fn random_initial_rpc_id() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos());
    let mut seed = u64::try_from(nanos & u128::from(u64::MAX)).unwrap_or(1);
    let stack_addr = (&raw const seed) as usize as u64;
    seed ^= stack_addr.rotate_left(17);
    // SplitMix64 finalizer for decent distribution without extra crate dependencies.
    seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    seed = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    seed = (seed ^ (seed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    seed ^= seed >> 31;
    // Stay well below JS Number.MAX_SAFE_INTEGER (2^53 - 1) and never start at 0.
    (seed & 0x0000_FFFF_FFFF_FFFF).max(1)
}

fn is_loopback_ws_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("ws://")
        .or_else(|| url.strip_prefix("WS://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push_str("… (truncated)");
        out
    }
}

static INIT_CRYPTO: Once = Once::new();

fn ensure_rustls_provider() {
    INIT_CRYPTO.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Stateful ACP WebSocket client exposed to Android via `UniFFI`.
#[derive(uniffi::Object)]
pub struct RedstartClient {
    url: String,
    token: Option<String>,
    listener: Arc<dyn RedstartEventListener>,
    next_id: AtomicU64,
    epoch: Arc<AtomicU64>,
    conn: Arc<Mutex<Option<ActiveConnection>>>,
}

impl Drop for RedstartClient {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.conn.try_lock()
            && let Some(active) = guard.take()
        {
            drain_pending(&active.pending);
            active.task.abort();
        }
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl RedstartClient {
    /// Creates a new Redstart ACP client configured for `url` (e.g., `wss://host.ts.net/acp`).
    #[uniffi::constructor]
    #[must_use]
    pub fn new(
        url: String,
        token: Option<String>,
        listener: Box<dyn RedstartEventListener>,
    ) -> Arc<Self> {
        Arc::new(Self {
            url,
            token,
            listener: Arc::from(listener),
            next_id: AtomicU64::new(random_initial_rpc_id()),
            epoch: Arc::new(AtomicU64::new(0)),
            conn: Arc::new(Mutex::new(None)),
        })
    }

    /// Connects the WebSocket to the Redstart server.
    #[allow(clippy::too_many_lines)]
    pub async fn connect(&self) -> Result<(), RedstartError> {
        ensure_rustls_provider();
        let my_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.listener.on_event(RedstartEvent::ConnectionChanged {
            state: ConnectionState::Connecting,
        });

        let mut request = self.url.as_str().into_client_request().map_err(|err| {
            let reason = err.to_string();
            if self.epoch.load(Ordering::SeqCst) == my_epoch {
                self.listener.on_event(RedstartEvent::ConnectionChanged {
                    state: ConnectionState::Error {
                        message: reason.clone(),
                    },
                });
            }
            RedstartError::InvalidUrl { reason }
        })?;

        if let Some(tok) = &self.token
            && !tok.is_empty()
        {
            let lower_url = self.url.to_ascii_lowercase();
            if lower_url.starts_with("ws://") && !is_loopback_ws_url(&self.url) {
                let reason =
                    "refusing to send bearer token over unencrypted ws:// to a non-loopback host; use wss://"
                        .to_owned();
                if self.epoch.load(Ordering::SeqCst) == my_epoch {
                    self.listener.on_event(RedstartEvent::ConnectionChanged {
                        state: ConnectionState::Error {
                            message: reason.clone(),
                        },
                    });
                }
                return Err(RedstartError::InvalidUrl { reason });
            }
            let header_val = HeaderValue::from_str(&format!("Bearer {tok}")).map_err(|err| {
                let reason = format!("invalid token header: {err}");
                if self.epoch.load(Ordering::SeqCst) == my_epoch {
                    self.listener.on_event(RedstartEvent::ConnectionChanged {
                        state: ConnectionState::Error {
                            message: reason.clone(),
                        },
                    });
                }
                RedstartError::InvalidUrl { reason }
            })?;
            request.headers_mut().insert("Authorization", header_val);
        }

        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
        ws_config.max_frame_size = Some(MAX_WS_FRAME_BYTES);

        let connect_result = tokio::time::timeout(
            CONNECT_TIMEOUT,
            connect_async_with_config(request, Some(ws_config), false),
        )
        .await;

        let (ws_stream, _) = match connect_result {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => {
                let msg = err.to_string();
                if self.epoch.load(Ordering::SeqCst) == my_epoch {
                    self.listener.on_event(RedstartEvent::ConnectionChanged {
                        state: ConnectionState::Error {
                            message: msg.clone(),
                        },
                    });
                }
                return Err(RedstartError::ConnectionFailed { reason: msg });
            }
            Err(_) => {
                let msg = format!(
                    "connection timed out after {} seconds",
                    CONNECT_TIMEOUT.as_secs()
                );
                if self.epoch.load(Ordering::SeqCst) == my_epoch {
                    self.listener.on_event(RedstartEvent::ConnectionChanged {
                        state: ConnectionState::Error {
                            message: msg.clone(),
                        },
                    });
                }
                return Err(RedstartError::ConnectionFailed { reason: msg });
            }
        };

        // If `disconnect()` or a newer `connect()` ran while the handshake was in flight,
        // abandon this socket without mutating connection state.
        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(128);
        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let (start_tx, start_rx) = oneshot::channel::<()>();

        // Dedicated FIFO event dispatcher decouples FFI callbacks from the WebSocket pump so a
        // slow or re-entrant listener can never deadlock `ws_rx`/`outbound_rx`.
        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<RedstartEvent>();
        let dispatch_listener = Arc::clone(&self.listener);
        tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                dispatch_listener.on_event(event);
            }
        });

        let pending_reader = Arc::clone(&pending);
        let conn_ref = Arc::clone(&self.conn);
        let epoch_ref = Arc::clone(&self.epoch);

        let task = tokio::spawn(async move {
            let _drain_guard = PendingDrainGuard {
                pending: Arc::clone(&pending_reader),
            };
            // Wait until `ActiveConnection` is installed and `Connected` is emitted so events
            // never arrive before `ConnectionState::Connected`.
            if start_rx.await.is_err() {
                return;
            }

            let mut ws_error: Option<String> = None;
            loop {
                tokio::select! {
                    maybe_out = outbound_rx.recv() => {
                        let Some(text) = maybe_out else {
                            break;
                        };
                        if let Err(err) = ws_tx.send(Message::Text(text.into())).await {
                            ws_error = Some(err.to_string());
                            break;
                        }
                    }
                    maybe_in = ws_rx.next() => {
                        match maybe_in {
                            Some(Ok(Message::Text(text))) => {
                                handle_inbound_frame(text.as_str(), &pending_reader, &event_tx);
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                if let Err(err) = ws_tx.send(Message::Pong(payload)).await {
                                    ws_error = Some(err.to_string());
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                            Some(Ok(Message::Close(_))) | None => {
                                break;
                            }
                            Some(Err(err)) => {
                                ws_error = Some(err.to_string());
                                break;
                            }
                        }
                    }
                }
            }

            drain_pending(&pending_reader);

            let still_current = epoch_ref.load(Ordering::SeqCst) == my_epoch;
            if still_current {
                let mut guard = conn_ref.lock().await;
                if guard.as_ref().is_some_and(|c| c.epoch == my_epoch) {
                    guard.take();
                }
                drop(guard);
                if let Some(message) = ws_error {
                    let _ = event_tx.send(RedstartEvent::ConnectionChanged {
                        state: ConnectionState::Error { message },
                    });
                }
                let _ = event_tx.send(RedstartEvent::ConnectionChanged {
                    state: ConnectionState::Disconnected,
                });
            }
        });

        let prev = {
            let mut guard = self.conn.lock().await;
            if self.epoch.load(Ordering::SeqCst) != my_epoch {
                task.abort();
                return Err(RedstartError::NotConnected);
            }
            guard.replace(ActiveConnection {
                epoch: my_epoch,
                outbound_tx,
                pending,
                task,
            })
        };

        if let Some(prev) = prev {
            drain_pending(&prev.pending);
            prev.task.abort();
        }

        self.listener.on_event(RedstartEvent::ConnectionChanged {
            state: ConnectionState::Connected,
        });
        let _ = start_tx.send(());

        Ok(())
    }

    /// Disconnects the active WebSocket connection (leaving the remote ACP agent running).
    pub async fn disconnect(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let prev = self.conn.lock().await.take();
        if let Some(active) = prev {
            drain_pending(&active.pending);
            active.task.abort();
        }
        self.listener.on_event(RedstartEvent::ConnectionChanged {
            state: ConnectionState::Disconnected,
        });
    }

    /// Performs the ACP `initialize` handshake and returns the raw JSON response.
    pub async fn initialize(&self) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = build_initialize_request(id, "redstart-android", env!("CARGO_PKG_VERSION"));
        let resp = self.call_rpc(id, req).await?;
        if let Some(info) = parse_agent_info(&resp) {
            self.listener.on_event(RedstartEvent::AgentInitialized {
                name: info.name,
                version: info.version,
            });
        }
        let caps = parse_agent_capabilities(&resp);
        self.listener
            .on_event(RedstartEvent::AgentCapabilitiesUpdated {
                capabilities: AgentCapabilitiesInfo {
                    load_session: caps.load_session,
                    list_sessions: caps.list_sessions,
                    resume_session: caps.resume_session,
                    fork_session: caps.fork_session,
                    close_session: caps.close_session,
                    image_prompt: caps.image_prompt,
                    audio_prompt: caps.audio_prompt,
                    embedded_context: caps.embedded_context,
                },
            });
        Ok(resp.to_string())
    }

    /// Sends a `$/ping` heartbeat to verify server liveness.
    pub async fn send_ping(&self) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.call_rpc(id, build_ping_request(id)).await?;
        Ok(())
    }

    /// Lists available sessions from the ACP server as raw JSON.
    pub async fn list_sessions(&self) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self.call_rpc(id, build_list_sessions_request(id)).await?;
        Ok(resp.to_string())
    }

    /// Lists available sessions parsed into typed `SessionInfo` records.
    pub async fn list_sessions_parsed(&self) -> Result<Vec<SessionInfo>, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self.call_rpc(id, build_list_sessions_request(id)).await?;
        Ok(parse_session_list(&resp)
            .into_iter()
            .map(|s| SessionInfo {
                id: s.id,
                title: s.title,
                cwd: s.cwd,
            })
            .collect())
    }

    /// Creates a new ACP session rooted at `cwd` and returns the session ID.
    pub async fn new_session(&self, cwd: String) -> Result<String, RedstartError> {
        self.new_session_with_dirs(cwd, Vec::new()).await
    }

    /// Creates a new ACP session rooted at `cwd` with optional `additional_dirs`.
    pub async fn new_session_with_dirs(
        &self,
        cwd: String,
        additional_dirs: Vec<String>,
    ) -> Result<String, RedstartError> {
        self.new_session_full(cwd, additional_dirs, Vec::new())
            .await
    }

    /// Creates a new ACP session rooted at `cwd` with `additional_dirs` and `mcp_servers`.
    pub async fn new_session_full(
        &self,
        cwd: String,
        additional_dirs: Vec<String>,
        mcp_servers: Vec<McpServerConfig>,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mapped_mcp = map_mcp_servers(&mcp_servers);
        let resp = self
            .call_rpc(
                id,
                build_session_lifecycle_request(
                    id,
                    "session/new",
                    None,
                    &cwd,
                    &additional_dirs,
                    &mapped_mcp,
                ),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.listener
                .on_event(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
        resp.get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: format!(
                    "missing sessionId in response: {}",
                    truncate_chars(&resp.to_string(), MAX_FFI_ERROR_CHARS)
                ),
            })
    }

    /// Resumes/loads an existing ACP session by ID.
    pub async fn load_session(
        &self,
        session_id: String,
        cwd: String,
    ) -> Result<String, RedstartError> {
        self.load_session_full(session_id, cwd, Vec::new(), Vec::new())
            .await
    }

    /// Resumes/loads an existing ACP session by ID with optional `additional_dirs`.
    pub async fn load_session_with_dirs(
        &self,
        session_id: String,
        cwd: String,
        additional_dirs: Vec<String>,
    ) -> Result<String, RedstartError> {
        self.load_session_full(session_id, cwd, additional_dirs, Vec::new())
            .await
    }

    /// Loads an existing ACP session by ID with `additional_dirs` and `mcp_servers`.
    pub async fn load_session_full(
        &self,
        session_id: String,
        cwd: String,
        additional_dirs: Vec<String>,
        mcp_servers: Vec<McpServerConfig>,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mapped_mcp = map_mcp_servers(&mcp_servers);
        let resp = self
            .call_rpc(
                id,
                build_session_lifecycle_request(
                    id,
                    "session/load",
                    Some(&session_id),
                    &cwd,
                    &additional_dirs,
                    &mapped_mcp,
                ),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.listener
                .on_event(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
        Ok(resp.to_string())
    }

    /// Lightweight re-attach via `session/resume` (no full history replay).
    pub async fn resume_session(
        &self,
        session_id: String,
        cwd: String,
        additional_dirs: Vec<String>,
        mcp_servers: Vec<McpServerConfig>,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mapped_mcp = map_mcp_servers(&mcp_servers);
        let resp = self
            .call_rpc(
                id,
                build_resume_session_request(id, &session_id, &cwd, &additional_dirs, &mapped_mcp),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.listener
                .on_event(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
        Ok(resp.to_string())
    }

    /// Branches an existing ACP session via `session/fork` and returns the new session ID.
    pub async fn fork_session(
        &self,
        session_id: String,
        cwd: String,
        additional_dirs: Vec<String>,
        mcp_servers: Vec<McpServerConfig>,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mapped_mcp = map_mcp_servers(&mcp_servers);
        let resp = self
            .call_rpc(
                id,
                build_fork_session_request(id, &session_id, &cwd, &additional_dirs, &mapped_mcp),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.listener
                .on_event(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
        resp.get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: format!(
                    "missing sessionId in fork response: {}",
                    truncate_chars(&resp.to_string(), MAX_FFI_ERROR_CHARS)
                ),
            })
    }

    /// Closes an ACP session by ID (`session/close`).
    pub async fn close_session(&self, session_id: String) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self
            .call_rpc(id, build_close_session_request(id, &session_id))
            .await?;
        Ok(())
    }

    /// Updates an ACP session config option (e.g., model, mode, or thinking effort).
    pub async fn set_config_option(
        &self,
        session_id: String,
        config_id: String,
        value: String,
    ) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .call_rpc(
                id,
                build_set_config_option_request(id, &session_id, &config_id, &value),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.listener
                .on_event(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
        Ok(())
    }

    /// Sends a text prompt to `session_id`; streaming chunks arrive via `RedstartEventListener`.
    pub async fn send_prompt(
        &self,
        session_id: String,
        prompt: String,
    ) -> Result<String, RedstartError> {
        self.send_prompt_with_images(session_id, prompt, Vec::new())
            .await
    }

    /// Sends a multimodal prompt (text + optional base64 images) to `session_id`.
    pub async fn send_prompt_with_images(
        &self,
        session_id: String,
        prompt: String,
        images: Vec<PromptImageAttachment>,
    ) -> Result<String, RedstartError> {
        self.send_prompt_full(session_id, prompt, images, Vec::new(), Vec::new())
            .await
    }

    /// Sends a full multimodal prompt (text, images, audio, and embedded resources/links).
    pub async fn send_prompt_full(
        &self,
        session_id: String,
        prompt: String,
        images: Vec<PromptImageAttachment>,
        audio: Vec<PromptAudioAttachment>,
        resources: Vec<PromptResourceAttachment>,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mapped_images: Vec<PromptImage> = images
            .into_iter()
            .map(|img| PromptImage {
                mime_type: img.mime_type,
                data_base64: img.data_base64,
            })
            .collect();
        let mapped_audio: Vec<PromptAudio> = audio
            .into_iter()
            .map(|clip| PromptAudio {
                mime_type: clip.mime_type,
                data_base64: clip.data_base64,
            })
            .collect();
        let mapped_resources: Vec<PromptResource> = resources
            .into_iter()
            .map(|r| PromptResource {
                uri: r.uri,
                name: r.name,
                mime_type: r.mime_type,
                text: r.text,
            })
            .collect();
        let resp = self
            .call_rpc(
                id,
                build_prompt_request_full(
                    id,
                    &session_id,
                    &prompt,
                    &mapped_images,
                    &mapped_audio,
                    &mapped_resources,
                ),
            )
            .await?;
        if let Some(usage) = parse_context_usage(&resp) {
            self.listener.on_event(RedstartEvent::UsageUpdated {
                used_tokens: usage.used_tokens,
                max_tokens: usage.max_tokens,
            });
        }
        self.listener.on_event(RedstartEvent::TurnFinished {
            session_id,
            stop_reason: parse_stop_reason(&resp),
        });
        Ok(resp.to_string())
    }

    /// Interrupts the currently running turn in `session_id` via `session/cancel`.
    pub async fn cancel_turn(&self, session_id: String) -> Result<(), RedstartError> {
        self.send_raw(build_cancel_notification(&session_id)).await
    }

    /// Replies to an agent `session/request_permission` prompt (`None` = cancel/deny).
    pub async fn respond_permission(
        &self,
        request_id: u64,
        option_id: Option<String>,
    ) -> Result<(), RedstartError> {
        self.send_raw(build_permission_response(request_id, option_id.as_deref()))
            .await
    }

    /// Replies to an agent `AskUserQuestion` permission prompt with structured `answers`.
    pub async fn respond_permission_with_answers(
        &self,
        request_id: u64,
        option_id: Option<String>,
        answers: HashMap<String, String>,
    ) -> Result<(), RedstartError> {
        self.send_raw(build_permission_response_with_answers(
            request_id,
            option_id.as_deref(),
            Some(&answers),
        ))
        .await
    }
}

impl RedstartClient {
    async fn send_raw(&self, payload: String) -> Result<(), RedstartError> {
        let outbound_tx = {
            let guard = self.conn.lock().await;
            guard
                .as_ref()
                .ok_or(RedstartError::NotConnected)?
                .outbound_tx
                .clone()
        };
        outbound_tx
            .send(payload)
            .await
            .map_err(|_| RedstartError::NotConnected)
    }

    async fn call_rpc(&self, id: u64, payload: String) -> Result<Value, RedstartError> {
        let (outbound_tx, pending) = {
            let guard = self.conn.lock().await;
            let active = guard.as_ref().ok_or(RedstartError::NotConnected)?;
            (active.outbound_tx.clone(), Arc::clone(&active.pending))
        };

        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut guard = pending.lock().map_err(|_| RedstartError::NotConnected)?;
            guard.insert(id, resp_tx);
        }
        let mut entry_guard = PendingEntryGuard {
            pending,
            id,
            armed: true,
        };

        if outbound_tx.send(payload).await.is_err() {
            return Err(RedstartError::NotConnected);
        }

        let value = resp_rx.await.map_err(|_| RedstartError::NotConnected)??;
        entry_guard.armed = false;
        if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
            return Err(RedstartError::RequestFailed {
                reason: format_rpc_error(err),
            });
        }
        Ok(value)
    }
}

fn handle_inbound_frame(
    raw: &str,
    pending: &PendingMap,
    event_tx: &mpsc::UnboundedSender<RedstartEvent>,
) {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        warn!("Received non-JSON frame from Redstart server");
        let _ = event_tx.send(RedstartEvent::ProtocolError {
            message: format!(
                "invalid JSON frame: {}",
                truncate_chars(raw, MAX_FFI_ERROR_CHARS)
            ),
        });
        return;
    };

    // JSON-RPC response (has numeric `id` and no `method`).
    if value.get("method").is_none()
        && let Some(id) = value.get("id").and_then(Value::as_u64)
    {
        let tx = pending.lock().ok().and_then(|mut guard| guard.remove(&id));
        if let Some(tx) = tx {
            let _ = tx.send(Ok(value));
        } else {
            debug!(id, "Received response for unknown request id");
        }
        return;
    }

    // Top-level JSON-RPC error without a matched numeric `id` (e.g., `"id": null` parse errors).
    if value.get("method").is_none()
        && let Some(err) = value.get("error").filter(|e| !e.is_null())
    {
        let _ = event_tx.send(RedstartEvent::ProtocolError {
            message: format_rpc_error(err),
        });
        return;
    }

    // Inbound agent-to-client permission request.
    if let Some(prompt) = parse_permission_request(&value) {
        let _ = event_tx.send(permission_prompt_to_event(prompt));
        return;
    }

    if let Some((session_id, text)) = parse_session_text_delta(&value) {
        let _ = event_tx.send(RedstartEvent::TextDelta { session_id, text });
    } else if let Some((session_id, text)) = parse_user_text_delta(&value) {
        let _ = event_tx.send(RedstartEvent::UserTextDelta { session_id, text });
    } else if let Some((session_id, text)) = parse_session_thought_delta(&value) {
        let _ = event_tx.send(RedstartEvent::ThoughtDelta { session_id, text });
    } else if let Some(tool) = parse_tool_call_update(&value) {
        let _ = event_tx.send(RedstartEvent::ToolCall {
            session_id: tool.session_id,
            tool_call_id: tool.tool_call_id,
            title: tool.title,
            kind: tool.kind,
            status: tool.status,
            detail: tool.detail,
        });
    } else if let Some((session_id, entries)) = parse_plan_update(&value) {
        let _ = event_tx.send(RedstartEvent::PlanUpdate {
            session_id,
            steps: entries
                .into_iter()
                .map(|e| PlanStep {
                    content: e.content,
                    status: e.status,
                })
                .collect(),
        });
    } else if let Some((session_id, commands)) = parse_available_commands(&value) {
        let _ = event_tx.send(RedstartEvent::AvailableCommands {
            session_id,
            commands: commands
                .into_iter()
                .map(|c| SlashCommandInfo {
                    name: c.name,
                    description: c.description,
                })
                .collect(),
        });
    } else if let Some((session_id, title)) = parse_session_info_update(&value) {
        let _ = event_tx.send(RedstartEvent::SessionInfoUpdated { session_id, title });
    } else if let Some(usage) = parse_context_usage(&value) {
        let _ = event_tx.send(RedstartEvent::UsageUpdated {
            used_tokens: usage.used_tokens,
            max_tokens: usage.max_tokens,
        });
    } else {
        let opts = map_config_options(&value);
        if opts.is_empty() {
            let _ = event_tx.send(RedstartEvent::RawNotification {
                json: truncate_chars(raw, MAX_FFI_RAW_NOTIFICATION_CHARS),
            });
        } else {
            let _ = event_tx.send(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
    }
}

fn map_mcp_servers(servers: &[McpServerConfig]) -> Vec<McpServerSpec> {
    servers
        .iter()
        .map(|s| McpServerSpec {
            name: s.name.clone(),
            url: s.url.clone(),
        })
        .collect()
}

fn map_config_options(payload: &Value) -> Vec<ConfigOptionInfo> {
    parse_config_options(payload)
        .into_iter()
        .map(|o| ConfigOptionInfo {
            id: o.id,
            name: o.name,
            category: o.category,
            current_value: o.current_value,
            options: o
                .options
                .into_iter()
                .map(|c| ConfigOptionChoice {
                    value: c.value,
                    name: c.name,
                    description: c.description,
                })
                .collect(),
        })
        .collect()
}

fn permission_prompt_to_event(prompt: redstart_protocol::PermissionPrompt) -> RedstartEvent {
    RedstartEvent::PermissionRequest {
        request_id: prompt.request_id,
        session_id: prompt.session_id,
        title: prompt.title,
        options: prompt
            .options
            .into_iter()
            .map(|o| PermissionOption {
                option_id: o.option_id,
                name: o.name,
                kind: o.kind,
            })
            .collect(),
        questions: prompt
            .questions
            .into_iter()
            .map(|q| UserQuestionInfo {
                question: q.question,
                header: q.header,
                options: q
                    .options
                    .into_iter()
                    .map(|o| UserQuestionOptionInfo {
                        label: o.label,
                        description: o.description,
                    })
                    .collect(),
                multi_select: q.multi_select,
            })
            .collect(),
    }
}
