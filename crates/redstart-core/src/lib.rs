mod inbound;
#[cfg(test)]
mod lifecycle_tests;
mod transport;
mod types;

pub use types::{
    AgentCapabilitiesInfo, AuthMethodInfo, ConfigOptionChoice, ConfigOptionInfo, ConnectionState,
    ElicitationFieldInfo, ElicitationOptionInfo, McpServerConfig, PairingConfig, PermissionOption,
    PlanStep, PromptAudioAttachment, PromptImageAttachment, PromptResourceAttachment,
    QueuedPromptSnapshot, RedstartError, RedstartEvent, RedstartEventListener,
    ServerCompatibilityKind, ServerHandshakeEventInfo, SessionInfo, SlashCommandInfo,
    UserQuestionInfo, UserQuestionOptionInfo,
};

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use redstart_protocol::{
    CLIENT_API_VERSION, CLIENT_MIN_SERVER_API_VERSION, PairingUri, PromptAudio, PromptImage,
    PromptResource, ServerCompatibilityReport, ServerCompatibilityStatus,
    build_authenticate_request, build_cancel_notification, build_close_session_request,
    build_compact_session_request, build_elicitation_response, build_fork_session_request,
    build_initialize_request, build_list_sessions_request, build_list_sessions_request_for_cwd,
    build_logout_request, build_new_session_request_with_system_prompt, build_permission_response,
    build_permission_response_raw_id, build_permission_response_raw_id_with_answers,
    build_permission_response_with_answers, build_ping_request,
    build_prompt_request_with_queue_mode_and_cwd, build_resume_session_request,
    build_session_lifecycle_request, build_set_config_option_request, build_set_mode_request,
    build_set_model_request, evaluate_server_compatibility, format_rpc_error,
    has_embedded_token_query, has_url_userinfo, parse_agent_capabilities, parse_agent_info,
    parse_auth_capabilities, parse_context_usage, parse_healthz_handshake,
    parse_inline_available_commands, parse_server_handshake, parse_server_handshake_value,
    parse_session_list, parse_stop_reason,
};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::inbound::{map_auth_methods, map_config_options, map_mcp_servers};
pub(crate) use crate::transport::{
    PendingDrainGuard, PendingEntryGuard, PendingMap, PendingState, PermissionIdMap,
    PermissionIdState, ResolvedPermissionId, WsLoopContext, clear_permission_ids, drain_pending,
    is_loopback_ws_url, run_ws_io_loop,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const PING_RPC_TIMEOUT: Duration = Duration::from_secs(15);
const EVENT_CHANNEL_CAPACITY: usize = 512;
const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_FFI_ERROR_CHARS: usize = 4096;
pub(crate) const MAX_FFI_RAW_NOTIFICATION_CHARS: usize = 65_536;

uniffi::setup_scaffolding!();

fn map_handshake_report(report: ServerCompatibilityReport) -> ServerHandshakeEventInfo {
    let compatibility = match report.status {
        ServerCompatibilityStatus::Compatible => ServerCompatibilityKind::Compatible,
        ServerCompatibilityStatus::ServerUpdateRecommended => {
            ServerCompatibilityKind::ServerUpdateRecommended
        }
        ServerCompatibilityStatus::ClientUpdateRecommended => {
            ServerCompatibilityKind::ClientUpdateRecommended
        }
        ServerCompatibilityStatus::ServerTooOld => ServerCompatibilityKind::ServerTooOld,
        ServerCompatibilityStatus::ClientTooOld => ServerCompatibilityKind::ClientTooOld,
    };
    ServerHandshakeEventInfo {
        server_version: report.server_version,
        server_api_version: report.server_api_version,
        min_client_api_version: report.min_client_api_version,
        client_api_version: report.client_api_version,
        min_server_api_version: report.min_server_api_version,
        capabilities: report.capabilities,
        host_os: report.host_os,
        legacy_unversioned: report.legacy_unversioned,
        supports_self_update: report.supports_self_update,
        compatibility,
        message: report.message,
    }
}

/// Evaluates client ↔ server compatibility from an authenticated `GET /healthz` JSON payload.
#[uniffi::export]
#[must_use]
pub fn evaluate_healthz_compatibility(healthz_json: &str) -> Option<ServerHandshakeEventInfo> {
    let info = parse_healthz_handshake(healthz_json)?;
    Some(map_handshake_report(evaluate_server_compatibility(
        &info,
        CLIENT_API_VERSION,
        CLIENT_MIN_SERVER_API_VERSION,
    )))
}

/// Evaluates client ↔ server compatibility from an ACP `initialize` response JSON payload.
#[uniffi::export]
#[must_use]
pub fn evaluate_initialize_compatibility(
    initialize_response_json: &str,
) -> ServerHandshakeEventInfo {
    let info = parse_server_handshake(initialize_response_json);
    map_handshake_report(evaluate_server_compatibility(
        &info,
        CLIENT_API_VERSION,
        CLIENT_MIN_SERVER_API_VERSION,
    ))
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

struct ActiveConnection {
    epoch: u64,
    outbound_tx: mpsc::Sender<String>,
    pending: PendingMap,
    task: tokio::task::JoinHandle<()>,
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

fn is_method_not_found(reason: &str) -> bool {
    let low = reason.to_ascii_lowercase();
    low.contains("not supported") || low.contains("method not found") || low.contains("-32601")
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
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

pub(crate) enum EventEnvelope {
    Event(Option<u64>, Box<RedstartEvent>),
    Barrier(oneshot::Sender<()>),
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
    permission_ids: PermissionIdMap,
    event_tx: mpsc::Sender<EventEnvelope>,
    event_rx: StdMutex<Option<mpsc::Receiver<EventEnvelope>>>,
    ws_ping_interval: Duration,
    ws_write_timeout: Duration,
    ping_rpc_timeout: Duration,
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
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        Arc::new(Self {
            url,
            token,
            listener: Arc::from(listener),
            next_id: AtomicU64::new(random_initial_rpc_id()),
            epoch: Arc::new(AtomicU64::new(0)),
            conn: Arc::new(Mutex::new(None)),
            permission_ids: Arc::new(StdMutex::new(PermissionIdState::new())),
            event_tx,
            event_rx: StdMutex::new(Some(event_rx)),
            ws_ping_interval: WS_PING_INTERVAL,
            ws_write_timeout: WS_WRITE_TIMEOUT,
            ping_rpc_timeout: PING_RPC_TIMEOUT,
        })
    }

    /// Connects the WebSocket to the Redstart server.
    #[allow(clippy::too_many_lines)]
    pub async fn connect(&self) -> Result<(), RedstartError> {
        ensure_rustls_provider();
        self.ensure_dispatcher();
        let my_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let prev = {
            let mut guard = self.conn.lock().await;
            if self.epoch.load(Ordering::SeqCst) != my_epoch {
                return Err(RedstartError::NotConnected);
            }
            clear_permission_ids(&self.permission_ids);
            if guard.as_ref().is_some_and(|c| c.epoch < my_epoch) {
                guard.take()
            } else {
                None
            }
        };
        if let Some(prev) = prev {
            drain_pending(&prev.pending);
            prev.task.abort();
        }
        self.emit(
            Some(my_epoch),
            RedstartEvent::ConnectionChanged {
                state: ConnectionState::Connecting,
            },
        )
        .await;

        let mut request = match self.url.as_str().into_client_request() {
            Ok(req) => req,
            Err(err) => {
                let reason = err.to_string();
                self.emit_conn_error(my_epoch, &reason).await;
                return Err(RedstartError::InvalidUrl { reason });
            }
        };

        if has_url_userinfo(&self.url) {
            let reason = "URL must not contain embedded userinfo (@)".to_owned();
            self.emit_conn_error(my_epoch, &reason).await;
            return Err(RedstartError::InvalidUrl { reason });
        }

        let non_empty_token = self.token.as_deref().filter(|tok| !tok.is_empty());
        let is_plaintext_ws = self
            .url
            .as_bytes()
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"ws://"));
        if is_plaintext_ws
            && !is_loopback_ws_url(&self.url)
            && (non_empty_token.is_some() || has_embedded_token_query(&self.url))
        {
            let reason =
                "refusing to send bearer token over unencrypted ws:// to a non-loopback host; use wss://"
                    .to_owned();
            self.emit_conn_error(my_epoch, &reason).await;
            return Err(RedstartError::InvalidUrl { reason });
        }

        if let Some(tok) = non_empty_token {
            let header_val = match HeaderValue::from_str(&format!("Bearer {tok}")) {
                Ok(val) => val,
                Err(err) => {
                    let reason = format!("invalid token header: {err}");
                    self.emit_conn_error(my_epoch, &reason).await;
                    return Err(RedstartError::InvalidUrl { reason });
                }
            };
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
                self.emit_conn_error(my_epoch, &msg).await;
                return Err(RedstartError::ConnectionFailed { reason: msg });
            }
            Err(_) => {
                let msg = format!(
                    "connection timed out after {} seconds",
                    CONNECT_TIMEOUT.as_secs()
                );
                self.emit_conn_error(my_epoch, &msg).await;
                return Err(RedstartError::ConnectionFailed { reason: msg });
            }
        };

        // If `disconnect()` or a newer `connect()` ran while the handshake was in flight,
        // abandon this socket without mutating connection state.
        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }

        let (ws_tx, ws_rx) = ws_stream.split();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(128);
        let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
        let (start_tx, start_rx) = oneshot::channel::<()>();

        let loop_ctx = WsLoopContext {
            my_epoch,
            ws_ping_interval: self.ws_ping_interval,
            ws_write_timeout: self.ws_write_timeout,
            pending: Arc::clone(&pending),
            permission_ids: Arc::clone(&self.permission_ids),
            event_tx: self.event_tx.clone(),
        };
        let conn_ref = Arc::clone(&self.conn);
        let epoch_ref = Arc::clone(&self.epoch);

        let task = tokio::spawn(async move {
            let _drain_guard = PendingDrainGuard {
                pending: Arc::clone(&loop_ctx.pending),
            };
            // Wait until `ActiveConnection` is installed and `Connected` is emitted so events
            // never arrive before `ConnectionState::Connected`.
            if start_rx.await.is_err() {
                return;
            }

            let ws_error = run_ws_io_loop(ws_tx, ws_rx, &mut outbound_rx, &loop_ctx).await;

            outbound_rx.close();
            drain_pending(&loop_ctx.pending);

            let still_current = epoch_ref.load(Ordering::SeqCst) == my_epoch;
            if still_current {
                let mut guard = conn_ref.lock().await;
                if guard.as_ref().is_some_and(|c| c.epoch == my_epoch) {
                    guard.take();
                    clear_permission_ids(&loop_ctx.permission_ids);
                }
                drop(guard);
                if let Some(message) = ws_error {
                    let _ = loop_ctx
                        .event_tx
                        .send(EventEnvelope::Event(
                            Some(my_epoch),
                            Box::new(RedstartEvent::ConnectionChanged {
                                state: ConnectionState::Error { message },
                            }),
                        ))
                        .await;
                }
                let _ = loop_ctx
                    .event_tx
                    .send(EventEnvelope::Event(
                        Some(my_epoch),
                        Box::new(RedstartEvent::ConnectionChanged {
                            state: ConnectionState::Disconnected,
                        }),
                    ))
                    .await;
            }
        });

        let prev = {
            let mut guard = self.conn.lock().await;
            if self.epoch.load(Ordering::SeqCst) != my_epoch {
                drain_pending(&pending);
                task.abort();
                return Err(RedstartError::NotConnected);
            }
            clear_permission_ids(&self.permission_ids);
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

        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }
        self.emit(
            Some(my_epoch),
            RedstartEvent::ConnectionChanged {
                state: ConnectionState::Connected,
            },
        )
        .await;
        if self.epoch.load(Ordering::SeqCst) != my_epoch {
            return Err(RedstartError::NotConnected);
        }
        let _ = start_tx.send(());

        Ok(())
    }

    /// Disconnects the active WebSocket connection (leaving the remote ACP agent running).
    pub async fn disconnect(&self) {
        self.ensure_dispatcher();
        let my_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let prev = {
            let mut guard = self.conn.lock().await;
            let taken = if guard.as_ref().is_some_and(|c| c.epoch < my_epoch) {
                guard.take()
            } else {
                None
            };
            if self.epoch.load(Ordering::SeqCst) == my_epoch {
                clear_permission_ids(&self.permission_ids);
            }
            taken
        };
        if let Some(active) = prev {
            drain_pending(&active.pending);
            active.task.abort();
        }
        if self.epoch.load(Ordering::SeqCst) == my_epoch {
            self.emit(
                Some(my_epoch),
                RedstartEvent::ConnectionChanged {
                    state: ConnectionState::Disconnected,
                },
            )
            .await;
        }
    }

    /// Performs the ACP `initialize` handshake and returns the raw JSON response.
    pub async fn initialize(&self) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = build_initialize_request(id, "redstart-android", env!("CARGO_PKG_VERSION"));
        let (resp, ep) = self.call_rpc(id, req).await?;
        if let Some(info) = parse_agent_info(&resp) {
            self.emit(
                Some(ep),
                RedstartEvent::AgentInitialized {
                    name: info.name,
                    version: info.version,
                },
            )
            .await;
        }
        let handshake = map_handshake_report(evaluate_server_compatibility(
            &parse_server_handshake_value(&resp),
            CLIENT_API_VERSION,
            CLIENT_MIN_SERVER_API_VERSION,
        ));
        self.emit(
            Some(ep),
            RedstartEvent::ServerHandshakeUpdated { handshake },
        )
        .await;
        let caps = parse_agent_capabilities(&resp);
        self.emit(
            Some(ep),
            RedstartEvent::AgentCapabilitiesUpdated {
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
            },
        )
        .await;
        let auth_caps = parse_auth_capabilities(&resp);
        self.emit(
            Some(ep),
            RedstartEvent::AuthCapabilitiesUpdated {
                supports_logout: auth_caps.supports_logout,
                methods: map_auth_methods(auth_caps.methods),
            },
        )
        .await;
        self.flush_events().await;
        Ok(resp.to_string())
    }

    /// Sends a `$/ping` heartbeat to verify server liveness.
    pub async fn send_ping(&self) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = tokio::time::timeout(
            self.ping_rpc_timeout,
            self.call_rpc(id, build_ping_request(id)),
        )
        .await
        .map_err(|_| RedstartError::RequestFailed {
            reason: format!(
                "ping timed out after {} seconds",
                self.ping_rpc_timeout.as_secs()
            ),
        })??;
        Ok(())
    }

    /// Lists available sessions from the ACP server as raw JSON.
    pub async fn list_sessions(&self) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (resp, _) = self.call_rpc(id, build_list_sessions_request(id)).await?;
        Ok(resp.to_string())
    }

    /// Lists available sessions parsed into typed `SessionInfo` records.
    pub async fn list_sessions_parsed(&self) -> Result<Vec<SessionInfo>, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (resp, _) = self.call_rpc(id, build_list_sessions_request(id)).await?;
        Ok(parse_session_list(&resp)
            .into_iter()
            .map(|s| SessionInfo {
                id: s.id,
                title: s.title,
                cwd: s.cwd,
            })
            .collect())
    }

    /// Lists available sessions scoped to `cwd` (used by per-workspace ACP agents such as `qwen`).
    pub async fn list_sessions_for_cwd(
        &self,
        cwd: String,
    ) -> Result<Vec<SessionInfo>, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (resp, _) = self
            .call_rpc(id, build_list_sessions_request_for_cwd(id, Some(&cwd)))
            .await?;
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
        self.new_session_with_system_prompt(cwd, additional_dirs, mcp_servers, None)
            .await
    }

    /// Creates a new ACP session with an optional Redstart `system_prompt` append directive.
    pub async fn new_session_with_system_prompt(
        &self,
        cwd: String,
        additional_dirs: Vec<String>,
        mcp_servers: Vec<McpServerConfig>,
        system_prompt_append: Option<String>,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mapped_mcp = map_mcp_servers(&mcp_servers);
        let (resp, ep) = self
            .call_rpc(
                id,
                build_new_session_request_with_system_prompt(
                    id,
                    &cwd,
                    &additional_dirs,
                    &mapped_mcp,
                    system_prompt_append.as_deref(),
                ),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.emit(
                Some(ep),
                RedstartEvent::ConfigOptionsUpdated { options: opts },
            )
            .await;
        }
        let sid = resp
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: format!(
                    "missing sessionId in response: {}",
                    truncate_chars(&resp.to_string(), MAX_FFI_ERROR_CHARS)
                ),
            })?;
        self.emit_inline_commands(ep, &sid, &resp).await;
        self.flush_events().await;
        Ok(sid)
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
        let (resp, ep) = self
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
            self.emit(
                Some(ep),
                RedstartEvent::ConfigOptionsUpdated { options: opts },
            )
            .await;
        }
        self.emit_inline_commands(ep, &session_id, &resp).await;
        self.flush_events().await;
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
        let (resp, ep) = self
            .call_rpc(
                id,
                build_resume_session_request(id, &session_id, &cwd, &additional_dirs, &mapped_mcp),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.emit(
                Some(ep),
                RedstartEvent::ConfigOptionsUpdated { options: opts },
            )
            .await;
        }
        self.emit_inline_commands(ep, &session_id, &resp).await;
        self.flush_events().await;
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
        let (resp, ep) = self
            .call_rpc(
                id,
                build_fork_session_request(id, &session_id, &cwd, &additional_dirs, &mapped_mcp),
            )
            .await?;
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.emit(
                Some(ep),
                RedstartEvent::ConfigOptionsUpdated { options: opts },
            )
            .await;
        }
        let sid = resp
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: format!(
                    "missing sessionId in fork response: {}",
                    truncate_chars(&resp.to_string(), MAX_FFI_ERROR_CHARS)
                ),
            })?;
        self.emit_inline_commands(ep, &sid, &resp).await;
        self.flush_events().await;
        Ok(sid)
    }

    /// Closes an ACP session by ID (`session/close`).
    pub async fn close_session(&self, session_id: String) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self
            .call_rpc(id, build_close_session_request(id, &session_id))
            .await?;
        Ok(())
    }

    /// Compacts session context via `session/compact` (bridged by the host to `/compact` on v1 agents).
    pub async fn compact_session(&self, session_id: String) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (resp, _ep) = self
            .call_rpc(id, build_compact_session_request(id, &session_id))
            .await?;
        self.flush_events().await;
        Ok(resp.to_string())
    }

    /// Initiates ACP authentication using `method_id` (`authenticate` RPC).
    pub async fn authenticate(&self, method_id: String) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (resp, _ep) = self
            .call_rpc(id, build_authenticate_request(id, &method_id))
            .await?;
        Ok(resp.to_string())
    }

    /// Terminates active agent authentication via stabilized ACP `auth/logout`.
    pub async fn logout(&self) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.call_rpc(id, build_logout_request(id)).await?;
        Ok(())
    }

    /// Updates an ACP session config option (e.g., model, mode, or thinking effort).
    ///
    /// Automatically falls back to legacy `session/set_mode` or `session/set_model` when an
    /// ACP agent (such as Gemini CLI) does not implement `session/set_config_option`.
    pub async fn set_config_option(
        &self,
        session_id: String,
        config_id: String,
        value: String,
    ) -> Result<(), RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let res = self
            .call_rpc(
                id,
                build_set_config_option_request(id, &session_id, &config_id, &value),
            )
            .await;
        let (resp, ep) = match res {
            Ok(pair) => pair,
            Err(RedstartError::RequestFailed { reason })
                if is_method_not_found(&reason)
                    && matches!(config_id.as_str(), "mode" | "model") =>
            {
                let fb_id = self.next_id.fetch_add(1, Ordering::Relaxed);
                let fb_req = if config_id == "mode" {
                    build_set_mode_request(fb_id, &session_id, &value)
                } else {
                    build_set_model_request(fb_id, &session_id, &value)
                };
                self.call_rpc(fb_id, fb_req).await?
            }
            Err(err) => return Err(err),
        };
        let opts = map_config_options(&resp);
        if !opts.is_empty() {
            self.emit(
                Some(ep),
                RedstartEvent::ConfigOptionsUpdated { options: opts },
            )
            .await;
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
        self.send_prompt_with_queue_mode(session_id, prompt, images, audio, resources, None)
            .await
    }

    /// Sends a multimodal prompt with an optional Redstart `prompt_queue`/`steer` directive
    /// (`"queue"`, `"steer"`, or `"auto"`).
    pub async fn send_prompt_with_queue_mode(
        &self,
        session_id: String,
        prompt: String,
        images: Vec<PromptImageAttachment>,
        audio: Vec<PromptAudioAttachment>,
        resources: Vec<PromptResourceAttachment>,
        queue_mode: Option<String>,
    ) -> Result<String, RedstartError> {
        self.send_prompt_with_queue_mode_and_cwd(
            session_id, prompt, images, audio, resources, queue_mode, None,
        )
        .await
    }

    /// Sends a multimodal prompt with an optional Redstart `prompt_queue`/`steer` directive and
    /// session `cwd` metadata so host-side steer/queue recovery preserves the workspace directory.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_prompt_with_queue_mode_and_cwd(
        &self,
        session_id: String,
        prompt: String,
        images: Vec<PromptImageAttachment>,
        audio: Vec<PromptAudioAttachment>,
        resources: Vec<PromptResourceAttachment>,
        queue_mode: Option<String>,
        cwd: Option<String>,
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
        let (resp, ep) = self
            .call_rpc(
                id,
                build_prompt_request_with_queue_mode_and_cwd(
                    id,
                    &session_id,
                    &prompt,
                    &mapped_images,
                    &mapped_audio,
                    &mapped_resources,
                    queue_mode.as_deref(),
                    cwd.as_deref(),
                ),
            )
            .await?;
        if let Some(usage) = parse_context_usage(&resp) {
            self.emit(Some(ep), inbound::usage_to_event(usage)).await;
        }
        let stop_reason = parse_stop_reason(&resp);
        let accepted_async = matches!(stop_reason.as_deref(), Some("queued" | "steered"));
        if !accepted_async {
            self.emit(
                Some(ep),
                RedstartEvent::TurnFinished {
                    session_id,
                    stop_reason,
                },
            )
            .await;
        }
        self.flush_events().await;
        Ok(resp.to_string())
    }

    /// Replies to an ACP `elicitation/create` prompt (`action`: `"accept"`, `"decline"`, or
    /// `"cancel"`, with optional JSON object `content_json` for form-mode `"accept"`).
    pub async fn respond_elicitation(
        &self,
        request_id_json: String,
        action: String,
        content_json: Option<String>,
    ) -> Result<(), RedstartError> {
        let content =
            match content_json
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    let parsed = serde_json::from_str::<Value>(raw).map_err(|err| {
                        RedstartError::RequestFailed {
                            reason: format!("invalid elicitation content JSON: {err}"),
                        }
                    })?;
                    let obj = parsed.as_object().cloned().ok_or_else(|| {
                        RedstartError::RequestFailed {
                            reason: "elicitation content JSON must be an object".to_owned(),
                        }
                    })?;
                    Some(obj)
                }
                None => None,
            };
        self.send_raw(build_elicitation_response(
            &request_id_json,
            &action,
            content,
        ))
        .await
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
        let payload = match self.resolve_permission_id(request_id)? {
            ResolvedPermissionId::RawJson(raw_id) => {
                build_permission_response_raw_id(&raw_id, option_id.as_deref())
            }
            ResolvedPermissionId::Numeric(id) => {
                build_permission_response(id, option_id.as_deref())
            }
        };
        self.send_raw(payload).await
    }

    /// Replies to an agent `AskUserQuestion` permission prompt with structured `answers`.
    pub async fn respond_permission_with_answers(
        &self,
        request_id: u64,
        option_id: Option<String>,
        answers: HashMap<String, String>,
    ) -> Result<(), RedstartError> {
        let payload = match self.resolve_permission_id(request_id)? {
            ResolvedPermissionId::RawJson(raw_id) => build_permission_response_raw_id_with_answers(
                &raw_id,
                option_id.as_deref(),
                Some(&answers),
            ),
            ResolvedPermissionId::Numeric(id) => {
                build_permission_response_with_answers(id, option_id.as_deref(), Some(&answers))
            }
        };
        self.send_raw(payload).await
    }
}

impl RedstartClient {
    fn resolve_permission_id(
        &self,
        request_id: u64,
    ) -> Result<ResolvedPermissionId, RedstartError> {
        self.permission_ids
            .lock()
            .ok()
            .and_then(|g| g.resolve_outbound(request_id))
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: "permission request handle expired or unknown".to_owned(),
            })
    }
    fn ensure_dispatcher(&self) {
        let rx = self.event_rx.lock().ok().and_then(|mut g| g.take());
        let Some(mut rx) = rx else {
            return;
        };
        let listener = Arc::clone(&self.listener);
        let epoch_ref = Arc::clone(&self.epoch);
        tokio::spawn(async move {
            while let Some(item) = rx.recv().await {
                match item {
                    EventEnvelope::Event(ev_epoch, event) => {
                        if ev_epoch.is_some_and(|ep| epoch_ref.load(Ordering::SeqCst) != ep) {
                            continue;
                        }
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            listener.on_event(*event);
                        }))
                        .is_err()
                        {
                            tracing::warn!(
                                "RedstartEventListener::on_event panicked; continuing event dispatch"
                            );
                        }
                    }
                    EventEnvelope::Barrier(tx) => {
                        let _ = tx.send(());
                    }
                }
            }
        });
    }

    async fn emit(&self, ev_epoch: Option<u64>, event: RedstartEvent) {
        let _ = self
            .event_tx
            .send(EventEnvelope::Event(ev_epoch, Box::new(event)))
            .await;
    }

    async fn emit_inline_commands(&self, ev_epoch: u64, session_id: &str, resp: &Value) {
        let cmds = parse_inline_available_commands(resp);
        if !cmds.is_empty() {
            self.emit(
                Some(ev_epoch),
                RedstartEvent::AvailableCommands {
                    session_id: session_id.to_owned(),
                    commands: cmds
                        .into_iter()
                        .map(|c| SlashCommandInfo {
                            name: c.name,
                            description: c.description,
                        })
                        .collect(),
                },
            )
            .await;
        }
    }

    async fn flush_events(&self) {
        let (tx, rx) = oneshot::channel();
        if self.event_tx.send(EventEnvelope::Barrier(tx)).await.is_ok() {
            let _ = rx.await;
        }
    }

    async fn emit_conn_error(&self, ep: u64, msg: &str) {
        self.emit(
            Some(ep),
            RedstartEvent::ConnectionChanged {
                state: ConnectionState::Error {
                    message: msg.to_owned(),
                },
            },
        )
        .await;
    }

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

    async fn call_rpc(&self, id: u64, payload: String) -> Result<(Value, u64), RedstartError> {
        let (outbound_tx, pending, ep) = {
            let guard = self.conn.lock().await;
            let active = guard.as_ref().ok_or(RedstartError::NotConnected)?;
            (
                active.outbound_tx.clone(),
                Arc::clone(&active.pending),
                active.epoch,
            )
        };

        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut guard = pending.lock().map_err(|_| RedstartError::NotConnected)?;
            guard.insert(id, resp_tx)?;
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
        Ok((value, ep))
    }
}
