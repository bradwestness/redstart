use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    build_initialize_request, build_list_sessions_request, build_load_session_request,
    build_new_session_request, build_ping_request, build_prompt_request, parse_agent_info,
    parse_session_text_delta,
};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tracing::{debug, warn};

uniffi::setup_scaffolding!();

/// Errors returned across the `UniFFI` boundary to Kotlin/Android.
#[derive(Debug, Error, uniffi::Error)]
pub enum RedstartError {
    #[error("invalid WebSocket URL: {reason}")]
    InvalidUrl { reason: String },

    #[error("not connected to ACP bridge")]
    NotConnected,

    #[error("connection failed: {reason}")]
    ConnectionFailed { reason: String },

    #[error("ACP request failed: {reason}")]
    RequestFailed { reason: String },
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
    ConnectionChanged { state: ConnectionState },
    AgentInitialized { name: String, version: String },
    TextDelta { session_id: String, text: String },
    RawNotification { json: String },
    ProtocolError { message: String },
}

/// Callback implemented in Kotlin (Jetpack Compose `ViewModel`) to observe live ACP events.
#[uniffi::export(callback_interface)]
pub trait RedstartEventListener: Send + Sync {
    fn on_event(&self, event: RedstartEvent);
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, RedstartError>>>>>;

struct ActiveConnection {
    outbound_tx: mpsc::Sender<String>,
    pending: PendingMap,
    task: tokio::task::JoinHandle<()>,
}

/// Stateful ACP WebSocket client exposed to Android via `UniFFI`.
#[derive(uniffi::Object)]
pub struct RedstartClient {
    url: String,
    token: Option<String>,
    listener: Arc<dyn RedstartEventListener>,
    next_id: AtomicU64,
    conn: Mutex<Option<ActiveConnection>>,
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
            next_id: AtomicU64::new(1),
            conn: Mutex::new(None),
        })
    }

    /// Connects the WebSocket to the Redstart host bridge.
    pub async fn connect(&self) -> Result<(), RedstartError> {
        self.listener.on_event(RedstartEvent::ConnectionChanged {
            state: ConnectionState::Connecting,
        });

        let mut request =
            self.url
                .as_str()
                .into_client_request()
                .map_err(|err| RedstartError::InvalidUrl {
                    reason: err.to_string(),
                })?;

        if let Some(tok) = &self.token {
            let header_val = HeaderValue::from_str(&format!("Bearer {tok}")).map_err(|err| {
                RedstartError::InvalidUrl {
                    reason: format!("invalid token header: {err}"),
                }
            })?;
            request.headers_mut().insert("Authorization", header_val);
        }

        let (ws_stream, _) = connect_async(request).await.map_err(|err| {
            let msg = err.to_string();
            self.listener.on_event(RedstartEvent::ConnectionChanged {
                state: ConnectionState::Error {
                    message: msg.clone(),
                },
            });
            RedstartError::ConnectionFailed { reason: msg }
        })?;

        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(128);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

        let listener = Arc::clone(&self.listener);
        let pending_reader = Arc::clone(&pending);

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    maybe_out = outbound_rx.recv() => {
                        let Some(text) = maybe_out else {
                            break;
                        };
                        if ws_tx.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    maybe_in = ws_rx.next() => {
                        match maybe_in {
                            Some(Ok(Message::Text(text))) => {
                                handle_inbound_frame(text.as_str(), &pending_reader, &listener).await;
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                if ws_tx.send(Message::Pong(payload)).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                            Some(Ok(Message::Close(_)) | Err(_)) | None => {
                                break;
                            }
                        }
                    }
                }
            }

            let mut guard = pending_reader.lock().await;
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(RedstartError::NotConnected));
            }
            listener.on_event(RedstartEvent::ConnectionChanged {
                state: ConnectionState::Disconnected,
            });
        });

        {
            let mut guard = self.conn.lock().await;
            if let Some(prev) = guard.replace(ActiveConnection {
                outbound_tx,
                pending,
                task,
            }) {
                prev.task.abort();
            }
        }

        self.listener.on_event(RedstartEvent::ConnectionChanged {
            state: ConnectionState::Connected,
        });

        Ok(())
    }

    /// Disconnects the active WebSocket connection (leaving the remote ACP agent running).
    pub async fn disconnect(&self) {
        let prev = self.conn.lock().await.take();
        if let Some(active) = prev {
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
        Ok(resp.to_string())
    }

    /// Sends a `$/ping` heartbeat to verify bridge liveness.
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

    /// Creates a new ACP session rooted at `cwd` and returns the session ID.
    pub async fn new_session(&self, cwd: String) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .call_rpc(id, build_new_session_request(id, &cwd))
            .await?;
        resp.get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: format!("missing sessionId in response: {resp}"),
            })
    }

    /// Resumes/loads an existing ACP session by ID.
    pub async fn load_session(
        &self,
        session_id: String,
        cwd: String,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .call_rpc(id, build_load_session_request(id, &session_id, &cwd))
            .await?;
        Ok(resp.to_string())
    }

    /// Sends a text prompt to `session_id`; streaming chunks arrive via `RedstartEventListener`.
    pub async fn send_prompt(
        &self,
        session_id: String,
        prompt: String,
    ) -> Result<String, RedstartError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .call_rpc(id, build_prompt_request(id, &session_id, &prompt))
            .await?;
        Ok(resp.to_string())
    }
}

impl RedstartClient {
    async fn call_rpc(&self, id: u64, payload: String) -> Result<Value, RedstartError> {
        let (outbound_tx, pending) = {
            let guard = self.conn.lock().await;
            let active = guard.as_ref().ok_or(RedstartError::NotConnected)?;
            (active.outbound_tx.clone(), Arc::clone(&active.pending))
        };

        let (resp_tx, resp_rx) = oneshot::channel();
        pending.lock().await.insert(id, resp_tx);

        if outbound_tx.send(payload).await.is_err() {
            pending.lock().await.remove(&id);
            return Err(RedstartError::NotConnected);
        }

        let value = resp_rx.await.map_err(|_| RedstartError::NotConnected)??;
        if let Some(err) = value.get("error") {
            return Err(RedstartError::RequestFailed {
                reason: err.to_string(),
            });
        }
        Ok(value)
    }
}

async fn handle_inbound_frame(
    raw: &str,
    pending: &PendingMap,
    listener: &Arc<dyn RedstartEventListener>,
) {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        warn!("Received non-JSON frame from ACP bridge");
        listener.on_event(RedstartEvent::ProtocolError {
            message: format!("invalid JSON frame: {raw}"),
        });
        return;
    };

    // JSON-RPC response (has numeric `id` and no `method`).
    if value.get("method").is_none()
        && let Some(id) = value.get("id").and_then(Value::as_u64)
    {
        if let Some(tx) = pending.lock().await.remove(&id) {
            let _ = tx.send(Ok(value));
        } else {
            debug!(id, "Received response for unknown request id");
        }
        return;
    }

    if let Some((session_id, text)) = parse_session_text_delta(&value) {
        listener.on_event(RedstartEvent::TextDelta { session_id, text });
    } else {
        listener.on_event(RedstartEvent::RawNotification {
            json: raw.to_owned(),
        });
    }
}
