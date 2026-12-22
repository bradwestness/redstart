//! Shared typed REST API client and `UniFFI` models for Redstart's sandboxed virtual browser
//! viewport (`/api/vdisplay/*`).

use redstart_protocol::is_secure_pty_url;
use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayReticle, VirtualDisplaySessionSummary, validate_sandbox_url,
};
use reqwest::Method;
use serde_json::{Value, json};

use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, HttpRequestSpec, MAX_CONTROL_RESPONSE_BYTES, MAX_JSON_RESPONSE_BYTES,
    delete_discard_body, derive_ws_endpoint_url, encode_path_segment, get_json_with_cap,
    request_bytes,
};

/// UniFFI-exported summary of an active host sandboxed virtual display session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreVirtualDisplaySummary {
    pub id: String,
    pub backend: String,
    pub url: String,
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub control_mode: String,
    pub computer_use_enabled: bool,
    pub viewer_count: u32,
    pub created_at_ms: i64,
    pub last_activity_ms: i64,
    pub takeover_reason: Option<String>,
}

impl From<VirtualDisplaySessionSummary> for CoreVirtualDisplaySummary {
    fn from(s: VirtualDisplaySessionSummary) -> Self {
        Self {
            id: s.id,
            backend: s.backend,
            url: s.url,
            title: s.title,
            width: s.width,
            height: s.height,
            control_mode: s.control_mode.as_str().to_owned(),
            computer_use_enabled: s.computer_use_enabled,
            viewer_count: s.viewer_count,
            created_at_ms: s.created_at_ms,
            last_activity_ms: s.last_activity_ms,
            takeover_reason: s.takeover_reason,
        }
    }
}

/// UniFFI-exported payload returned by `GET /api/vdisplay/sessions`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreVirtualDisplayList {
    pub computer_use_enabled: bool,
    pub browser_available: bool,
    pub sessions: Vec<CoreVirtualDisplaySummary>,
}

/// UniFFI-exported action reticle overlay emitted when an agent acts on the viewport.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreDisplayReticle {
    pub x: f64,
    pub y: f64,
    pub action: String,
    pub label: Option<String>,
    pub expires_ms: u32,
}

impl From<DisplayReticle> for CoreDisplayReticle {
    fn from(r: DisplayReticle) -> Self {
        Self {
            x: r.x,
            y: r.y,
            action: r.action,
            label: r.label,
            expires_ms: r.expires_ms,
        }
    }
}

/// Validates a URL against the strict virtual browser sandbox allowlist (`http://`, `https://`,
/// `about:blank`). Returns `None` for blocked schemes (`file://`, `javascript:`, `chrome://`, etc.).
#[uniffi::export]
#[must_use]
pub fn core_validate_sandbox_url(raw: &str) -> Option<String> {
    validate_sandbox_url(raw).ok()
}

/// Derives the `/ws/vdisplay` WebSocket endpoint URL from a host's base ACP/HTTP URL,
/// preserving subpath mounts (such as `/host/acp` or `/host/acp/agy`) and mapping
/// `https://`/`http://` to `wss://`/`ws://`.
#[uniffi::export]
#[must_use]
pub fn core_derive_vdisplay_ws_url(ws_url: &str) -> Option<String> {
    let trimmed = ws_url.trim();
    if !is_secure_pty_url(trimmed) {
        return None;
    }
    let derived = derive_ws_endpoint_url(trimmed, "/ws/vdisplay")?;
    is_secure_pty_url(&derived).then_some(derived)
}

/// Parses a `GET /api/vdisplay/sessions` JSON payload into a typed [`CoreVirtualDisplayList`].
#[uniffi::export]
#[must_use]
pub fn core_parse_virtual_displays_json(raw_json: &str) -> Option<CoreVirtualDisplayList> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    let computer_use_enabled = val
        .get("computer_use_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let browser_available = val
        .get("browser_available")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let sessions = val
        .get("sessions")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|item| {
                    serde_json::from_value::<VirtualDisplaySessionSummary>(item.clone()).ok()
                })
                .map(CoreVirtualDisplaySummary::from)
                .collect()
        });
    Some(CoreVirtualDisplayList {
        computer_use_enabled,
        browser_available,
        sessions,
    })
}

/// Fetches all active sandboxed virtual display sessions on the host.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_virtual_displays(
    ws_url: String,
    token: Option<String>,
) -> Option<CoreVirtualDisplayList> {
    if !is_secure_pty_url(&ws_url) {
        return None;
    }
    let raw = get_json_with_cap(
        &ws_url,
        token.as_deref(),
        "/api/vdisplay/sessions",
        "",
        DEFAULT_READ_TIMEOUT_MS,
        MAX_JSON_RESPONSE_BYTES,
    )?;
    core_parse_virtual_displays_json(&raw)
}

/// Launches a new isolated sandboxed virtual browser session on the host.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_create_virtual_display(
    ws_url: String,
    token: Option<String>,
    url: Option<String>,
    width: Option<u16>,
    height: Option<u16>,
) -> Option<CoreVirtualDisplaySummary> {
    if !is_secure_pty_url(&ws_url) {
        return None;
    }
    let body = json!({
        "url": url,
        "width": width,
        "height": height,
        "control_mode": DisplayControlMode::HumanControl,
    })
    .to_string();
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint: "/api/vdisplay/sessions",
        query_string: "",
        body: Some(&body),
        read_timeout_ms: 20_000,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let summary: VirtualDisplaySessionSummary = serde_json::from_slice(&bytes).ok()?;
    Some(CoreVirtualDisplaySummary::from(summary))
}

/// Transitions control mode (`agent_autonomous`, `human_control`, `paused`) on a virtual display.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_set_virtual_display_control(
    ws_url: String,
    token: Option<String>,
    display_id: String,
    mode: String,
) -> Option<CoreVirtualDisplaySummary> {
    if !is_secure_pty_url(&ws_url) {
        return None;
    }
    let parsed_mode = DisplayControlMode::from_wire(&mode)?;
    let id_seg = encode_path_segment(display_id.trim())?;
    let endpoint = format!("/api/vdisplay/sessions/{id_seg}/control");
    let body = json!({ "mode": parsed_mode }).to_string();
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint: &endpoint,
        query_string: "",
        body: Some(&body),
        read_timeout_ms: DEFAULT_READ_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let summary: VirtualDisplaySessionSummary = serde_json::from_slice(&bytes).ok()?;
    Some(CoreVirtualDisplaySummary::from(summary))
}

/// Explicitly closes a sandboxed virtual display session and tears down its browser process.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_close_virtual_display(
    ws_url: String,
    token: Option<String>,
    display_id: String,
) -> bool {
    if !is_secure_pty_url(&ws_url) {
        return false;
    }
    let Some(id_seg) = encode_path_segment(display_id.trim()) else {
        return false;
    };
    let endpoint = format!("/api/vdisplay/sessions/{id_seg}");
    delete_discard_body(
        &ws_url,
        token.as_deref(),
        &endpoint,
        DEFAULT_READ_TIMEOUT_MS,
    )
}
