//! Core authentication & capability types (`TailscaleAuthMode`, `TailscaleAuthConfig`,
//! `CapabilitySet`, `AuthKind`, `AuthPrincipal`, and Axum `RequestAuth` extractor).

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Json, Response};
use clap::ValueEnum;
use maud::html;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::tailscale_whois::{CliWhoIsProvider, WhoIsProvider};

/// Default Tailscale node tags automatically trusted as Redstart mesh peers.
pub const DEFAULT_TAILSCALE_PEER_TAGS: &[&str] = &["tag:redstart", "tag:redstart-sandbox"];

/// Server policy for zero-token Tailscale identity authentication.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TailscaleAuthMode {
    /// Automatically enable zero-token Tailscale auth when requests arrive over Tailscale
    /// (direct Tailscale IP or loopback `tailscale serve` proxy), while keeping `REDSTART_TOKEN`
    /// active as a fallback.
    #[default]
    Auto,
    /// Always enforce Tailscale identity (or bearer token) for remote/proxied requests.
    On,
    /// Disable Tailscale identity authentication (token-only / legacy behavior).
    Off,
}

impl fmt::Display for TailscaleAuthMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::On => f.write_str("on"),
            Self::Off => f.write_str("off"),
        }
    }
}

impl FromStr for TailscaleAuthMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "on" | "true" | "1" | "enabled" => Ok(Self::On),
            "off" | "false" | "0" | "disabled" => Ok(Self::Off),
            other => Err(format!(
                "invalid REDSTART_TAILSCALE_AUTH `{other}` (expected auto, on, or off)"
            )),
        }
    }
}

/// Configuration for Tailscale identity resolution and peer capability mapping.
#[derive(Clone)]
pub struct TailscaleAuthConfig {
    pub mode: TailscaleAuthMode,
    pub trusted_peer_tags: Vec<String>,
    pub owner_logins: Vec<String>,
    pub allow_untagged_same_user_peers: bool,
    pub provider: Arc<dyn WhoIsProvider>,
}

impl Default for TailscaleAuthConfig {
    fn default() -> Self {
        Self {
            mode: TailscaleAuthMode::Auto,
            trusted_peer_tags: DEFAULT_TAILSCALE_PEER_TAGS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            owner_logins: Vec::new(),
            allow_untagged_same_user_peers: true,
            provider: Arc::new(CliWhoIsProvider::new()),
        }
    }
}

impl fmt::Debug for TailscaleAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TailscaleAuthConfig")
            .field("mode", &self.mode)
            .field("trusted_peer_tags", &self.trusted_peer_tags)
            .field("owner_logins", &self.owner_logins)
            .field(
                "allow_untagged_same_user_peers",
                &self.allow_untagged_same_user_peers,
            )
            .finish_non_exhaustive()
    }
}

impl TailscaleAuthConfig {
    /// Parses a comma-separated list of normalized lowercase Tailscale tags or logins.
    #[must_use]
    pub fn parse_csv(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

/// Granular capability bitflags enforced across HTTP, WebSocket, and MCP routes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CapabilitySet(u32);

impl CapabilitySet {
    pub const EMPTY: Self = Self(0);
    pub const SESSIONS: Self = Self(1 << 0);
    pub const WORKSPACE: Self = Self(1 << 1);
    pub const FLEET_READ: Self = Self(1 << 2);
    pub const FLEET_EXEC: Self = Self(1 << 3);
    pub const MCP_PROXY: Self = Self(1 << 4);
    pub const HOST_OPS: Self = Self(1 << 5);
    pub const PEER_ADMIN: Self = Self(1 << 6);
    pub const DESKTOP: Self = Self(1 << 7);

    pub const ALL: Self = Self(
        Self::SESSIONS.0
            | Self::WORKSPACE.0
            | Self::FLEET_READ.0
            | Self::FLEET_EXEC.0
            | Self::MCP_PROXY.0
            | Self::HOST_OPS.0
            | Self::PEER_ADMIN.0
            | Self::DESKTOP.0,
    );

    pub const HOST_PEER_DEFAULT: Self = Self(
        Self::SESSIONS.0
            | Self::WORKSPACE.0
            | Self::FLEET_READ.0
            | Self::FLEET_EXEC.0
            | Self::MCP_PROXY.0,
    );

    pub const SANDBOX_PEER_DEFAULT: Self = Self(Self::FLEET_READ.0 | Self::MCP_PROXY.0);

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    #[must_use]
    pub fn from_names(names: &[String]) -> Self {
        let mut set = Self::EMPTY;
        for name in names {
            set = set.union(match name.trim().to_ascii_lowercase().as_str() {
                "all" | "*" => Self::ALL,
                "sessions" => Self::SESSIONS,
                "workspace" => Self::WORKSPACE,
                "fleet_read" => Self::FLEET_READ,
                "fleet_exec" => Self::FLEET_EXEC,
                "mcp_proxy" => Self::MCP_PROXY,
                "host_ops" => Self::HOST_OPS,
                "peer_admin" => Self::PEER_ADMIN,
                "desktop" => Self::DESKTOP,
                _ => Self::EMPTY,
            });
        }
        set
    }

    #[must_use]
    pub fn to_names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (flag, name) in [
            (Self::SESSIONS, "sessions"),
            (Self::WORKSPACE, "workspace"),
            (Self::FLEET_READ, "fleet_read"),
            (Self::FLEET_EXEC, "fleet_exec"),
            (Self::MCP_PROXY, "mcp_proxy"),
            (Self::HOST_OPS, "host_ops"),
            (Self::PEER_ADMIN, "peer_admin"),
            (Self::DESKTOP, "desktop"),
        ] {
            if self.contains(flag) {
                out.push(name);
            }
        }
        out
    }
}

/// How the current request was authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    Unauthenticated,
    NoAuthConfigured,
    BearerToken,
    SessionCookie,
    QueryToken,
    TailscaleOwner,
    TailscalePeer,
}

/// Resolved request principal stored in Axum request extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPrincipal {
    pub kind: AuthKind,
    pub peer_is_loopback: bool,
    pub capabilities: CapabilitySet,
    pub login: Option<String>,
    pub node_name: Option<String>,
    pub stable_id: Option<String>,
    pub tags: Vec<String>,
    pub role: Option<&'static str>,
}

/// Serializable caller summary returned by `GET /api/host/manifest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallerAuthSummary {
    pub auth_kind: AuthKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl AuthPrincipal {
    #[must_use]
    pub fn unauthenticated() -> Self {
        Self {
            kind: AuthKind::Unauthenticated,
            capabilities: CapabilitySet::EMPTY,
            login: None,
            node_name: None,
            stable_id: None,
            tags: Vec::new(),
            role: None,
            peer_is_loopback: true,
        }
    }

    #[must_use]
    pub fn full_owner(kind: AuthKind) -> Self {
        Self {
            kind,
            capabilities: CapabilitySet::ALL,
            login: None,
            node_name: None,
            stable_id: None,
            tags: Vec::new(),
            role: Some("owner"),
            peer_is_loopback: true,
        }
    }

    #[must_use]
    pub const fn is_authenticated(&self) -> bool {
        !matches!(self.kind, AuthKind::Unauthenticated)
    }

    #[must_use]
    pub const fn has(&self, cap: CapabilitySet) -> bool {
        self.is_authenticated() && self.capabilities.contains(cap)
    }

    #[must_use]
    pub const fn is_tailscale(&self) -> bool {
        matches!(
            self.kind,
            AuthKind::TailscaleOwner | AuthKind::TailscalePeer
        )
    }

    pub fn require_status(&self, cap: CapabilitySet) -> Result<(), StatusCode> {
        if !self.is_authenticated() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if !self.capabilities.contains(cap) {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(())
    }

    pub fn require_json(&self, cap: CapabilitySet) -> Result<(), (StatusCode, Json<Value>)> {
        match self.require_status(cap) {
            Ok(()) => Ok(()),
            Err(StatusCode::UNAUTHORIZED) => Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "Unauthorized"})),
            )),
            Err(_) => Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error": "Insufficient Tailscale capability for this operation"})),
            )),
        }
    }

    pub fn require_html(&self, cap: CapabilitySet) -> Result<(), Response> {
        match self.require_status(cap) {
            Ok(()) => Ok(()),
            Err(StatusCode::UNAUTHORIZED) => Err((
                StatusCode::UNAUTHORIZED,
                axum::response::Html(
                    html! { div class="rs-host-error" { "Unauthorized" } }.into_string(),
                ),
            )
                .into_response()),
            Err(_) => Err((
                StatusCode::FORBIDDEN,
                axum::response::Html(
                    html! { div class="rs-host-error" { "Forbidden: insufficient host capability" } }
                        .into_string(),
                ),
            )
                .into_response()),
        }
    }

    #[must_use]
    pub fn summary(&self) -> CallerAuthSummary {
        CallerAuthSummary {
            auth_kind: self.kind,
            role: self.role.map(ToOwned::to_owned),
            login: self.login.clone(),
            node_name: self.node_name.clone(),
            tags: self.tags.clone(),
            capabilities: self
                .capabilities
                .to_names()
                .into_iter()
                .map(ToOwned::to_owned)
                .collect(),
        }
    }
}

/// Axum extractor retrieving the request's resolved `AuthPrincipal` from middleware extensions.
#[derive(Debug, Clone)]
pub struct RequestAuth(pub AuthPrincipal);

impl<S: Send + Sync> FromRequestParts<S> for RequestAuth {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        let principal = parts
            .extensions
            .get::<AuthPrincipal>()
            .cloned()
            .unwrap_or_else(AuthPrincipal::unauthenticated);
        std::future::ready(Ok(Self(principal)))
    }
}

/// Maps an inbound `/mcp` JSON-RPC request payload to the minimum `CapabilitySet` required
/// for remote non-owner principals (default-deny `CapabilitySet::ALL` for unknown tools).
#[must_use]
pub fn required_capability_for_mcp_payload(payload: &Value) -> CapabilitySet {
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if matches!(
        method,
        "initialize" | "notifications/initialized" | "tools/list" | "ping"
    ) {
        return CapabilitySet::FLEET_READ;
    }
    if method != "tools/call" {
        return CapabilitySet::ALL;
    }
    let name = payload
        .pointer("/params/name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let base = match name {
        "host_stats" | "list_fleet_hosts" | "list_agents" | "agent_quota" | "tailnet_peers"
        | "voice_status" => CapabilitySet::FLEET_READ,
        "homelab_op" | "expose_preview" | "homelab_services" | "gpu_processes"
        | "watch_threshold" => CapabilitySet::HOST_OPS,
        "desktop_list" | "desktop_open_url" | "desktop_screenshot" | "desktop_click"
        | "desktop_type" | "desktop_scroll" | "desktop_key" | "desktop_close" => {
            CapabilitySet::DESKTOP
        }
        "desktop_request_human_takeover" => CapabilitySet::DESKTOP.union(CapabilitySet::SESSIONS),
        "run_matrix_verify" => CapabilitySet::FLEET_EXEC
            .union(CapabilitySet::WORKSPACE)
            .union(CapabilitySet::HOST_OPS),
        "teleport_worktree" => CapabilitySet::FLEET_EXEC.union(CapabilitySet::WORKSPACE),
        "git_diff"
        | "git_summary"
        | "transfer_workspace_file"
        | "send_file_to_phone"
        | "lsp_diagnostics"
        | "lsp_hover"
        | "lsp_definition"
        | "lsp_references"
        | "lsp_symbols" => CapabilitySet::WORKSPACE,
        "delegate_prompt"
        | "ask_council"
        | "manage_session"
        | "shared_blackboard"
        | "save_schedule"
        | "list_schedules"
        | "delete_schedule"
        | "run_schedule"
        | "memory_store"
        | "memory_search"
        | "list_sessions"
        | "search_sessions"
        | "read_session_history"
        | "notify_phone"
        | "open_url_on_phone"
        | "copy_to_phone_clipboard"
        | "speak_on_phone"
        | "speak_on_speaker"
        | "suggest_terminal_command"
        | "request_phone_input"
        | "wait_for_human"
        | "sleep_run"
        | "wait_for_event" => CapabilitySet::SESSIONS,
        _ => CapabilitySet::ALL,
    };
    let mut required = base;
    let has_remote_host = payload
        .pointer("/params/arguments/host")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|h| !h.is_empty());
    let has_remote_council_member = name == "ask_council"
        && payload
            .pointer("/params/arguments/members")
            .and_then(Value::as_array)
            .is_some_and(|members| {
                members.iter().any(|m| {
                    m.get("host")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|h| !h.is_empty())
                })
            });
    if has_remote_host || has_remote_council_member {
        required = required.union(CapabilitySet::FLEET_EXEC);
    }
    let has_taildrop_target = name == "send_file_to_phone"
        && payload
            .pointer("/params/arguments/taildrop_target")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|t| !t.is_empty());
    if has_taildrop_target {
        required = required.union(CapabilitySet::HOST_OPS);
    }
    required
}
