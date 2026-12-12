use thiserror::Error;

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
    pub host_id: Option<String>,
}

impl std::fmt::Debug for PairingConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingConfig")
            .field("url", &self.url)
            .field("name", &self.name)
            .field("cwd", &self.cwd)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("host_id", &self.host_id)
            .finish()
    }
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

/// A selectable option inside an ACP `elicitation/create` form field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ElicitationOptionInfo {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

/// A parsed JSON-Schema field inside an ACP `elicitation/create` form prompt.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ElicitationFieldInfo {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub field_type: String,
    pub required: bool,
    pub options: Vec<ElicitationOptionInfo>,
    pub default_value: Option<String>,
}

/// A queued follow-up prompt snapshot pushed by the Redstart `_redstart_queue_update` extension.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedPromptSnapshot {
    pub id: String,
    pub text: String,
    pub display_label: String,
    pub attachment_count: u32,
}

/// An authentication method advertised by the connected ACP agent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub auth_type: Option<String>,
}

/// A selectable option on an ACP `session/request_permission` card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: Option<String>,
}

/// Compatibility classification between the connected `redstart-server` and this client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ServerCompatibilityKind {
    Compatible,
    ServerUpdateRecommended,
    ClientUpdateRecommended,
    ServerTooOld,
    ClientTooOld,
}

/// Structured server version, capability, and compatibility metadata exported over `UniFFI`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerHandshakeEventInfo {
    pub server_version: Option<String>,
    pub server_api_version: u32,
    pub min_client_api_version: u32,
    pub client_api_version: u32,
    pub min_server_api_version: u32,
    pub capabilities: Vec<String>,
    pub host_os: Option<String>,
    pub host_id: Option<String>,
    pub host_name: Option<String>,
    pub tailnet_dns_name: Option<String>,
    pub legacy_unversioned: bool,
    pub supports_self_update: bool,
    pub compatibility: ServerCompatibilityKind,
    pub message: Option<String>,
}

impl From<redstart_protocol::ServerCompatibilityReport> for ServerHandshakeEventInfo {
    fn from(report: redstart_protocol::ServerCompatibilityReport) -> Self {
        let compatibility = match report.status {
            redstart_protocol::ServerCompatibilityStatus::Compatible => {
                ServerCompatibilityKind::Compatible
            }
            redstart_protocol::ServerCompatibilityStatus::ServerUpdateRecommended => {
                ServerCompatibilityKind::ServerUpdateRecommended
            }
            redstart_protocol::ServerCompatibilityStatus::ClientUpdateRecommended => {
                ServerCompatibilityKind::ClientUpdateRecommended
            }
            redstart_protocol::ServerCompatibilityStatus::ServerTooOld => {
                ServerCompatibilityKind::ServerTooOld
            }
            redstart_protocol::ServerCompatibilityStatus::ClientTooOld => {
                ServerCompatibilityKind::ClientTooOld
            }
        };
        Self {
            server_version: report.server_version,
            server_api_version: report.server_api_version,
            min_client_api_version: report.min_client_api_version,
            client_api_version: report.client_api_version,
            min_server_api_version: report.min_server_api_version,
            capabilities: report.capabilities,
            host_os: report.host_os,
            host_id: report.host_id,
            host_name: report.host_name,
            tailnet_dns_name: report.tailnet_dns_name,
            legacy_unversioned: report.legacy_unversioned,
            supports_self_update: report.supports_self_update,
            compatibility,
            message: report.message,
        }
    }
}

/// High-level connection lifecycle state for UI binding.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error { message: String },
}

/// Streaming events pushed from Rust into the Android Compose layer.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum RedstartEvent {
    ConnectionChanged {
        state: ConnectionState,
    },
    AgentInitialized {
        name: String,
        version: String,
    },
    ServerHandshakeUpdated {
        handshake: ServerHandshakeEventInfo,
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
        session_id: Option<String>,
        options: Vec<ConfigOptionInfo>,
    },
    UsageUpdated {
        session_id: Option<String>,
        used_tokens: u64,
        max_tokens: u64,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        thought_tokens: Option<u64>,
        cached_read_tokens: Option<u64>,
        cached_write_tokens: Option<u64>,
        cost_amount: Option<f64>,
        cost_currency: Option<String>,
        rate_limit_label: Option<String>,
        rate_limit_status: Option<String>,
        rate_limit_utilization: Option<f64>,
        rate_limit_resets_at: Option<String>,
    },
    SessionInfoUpdated {
        session_id: String,
        title: String,
    },
    CurrentModeUpdated {
        session_id: String,
        mode_id: String,
    },
    TurnFinished {
        session_id: String,
        stop_reason: Option<String>,
    },
    PermissionRequest {
        request_id: u64,
        request_id_json: String,
        session_id: String,
        title: String,
        options: Vec<PermissionOption>,
        questions: Vec<UserQuestionInfo>,
    },
    ElicitationRequest {
        request_id_json: String,
        session_id: String,
        mode: String,
        message: String,
        elicitation_id: Option<String>,
        url: Option<String>,
        fields: Vec<ElicitationFieldInfo>,
    },
    ElicitationCompleted {
        session_id: String,
        elicitation_id: String,
    },
    InteractiveResolved {
        session_id: String,
        kind: String,
        request_id: Option<u64>,
        request_id_json: String,
        elicitation_id: Option<String>,
    },
    PromptQueueUpdated {
        session_id: String,
        items: Vec<QueuedPromptSnapshot>,
    },
    SessionCompacted {
        session_id: String,
        summary: String,
        freed_tokens: Option<u64>,
    },
    SubagentUpdated {
        session_id: String,
        subagent_id: String,
        role: String,
        agent_type: Option<String>,
        model: Option<String>,
        status: String,
        summary: Option<String>,
        tool_count: u32,
    },
    AuthCapabilitiesUpdated {
        supports_logout: bool,
        methods: Vec<AuthMethodInfo>,
    },
    AuthRequired {
        message: String,
        methods: Vec<AuthMethodInfo>,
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
