use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::mcp_hub_url::{
    is_always_blocked_ip, is_loopback_host_str, is_metadata_domain, is_private_or_internal_ip,
    parse_ip_host,
};

pub const MAX_PUSH_ENDPOINTS: usize = 16;
pub const MAX_PUSH_URL_BYTES: usize = 1024;
pub const MAX_PUSH_LABEL_BYTES: usize = 128;
pub const MAX_PUSH_TOKEN_BYTES: usize = 512;
pub const MAX_PUSH_DEVICE_ID_BYTES: usize = 128;
const MAX_PUSH_ID_BYTES: usize = 128;

/// All supported wake-up push notification event types.
pub const ALL_PUSH_EVENTS: &[&str] = &[
    "permission",
    "elicitation",
    "turn_completed",
    "schedule",
    "notify",
    "watch",
];

/// Transport kind for a self-hosted zero-relay push or LAN smart speaker endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PushEndpointKind {
    Ntfy,
    UnifiedPush,
    Webhook,
    Cast,
}

impl PushEndpointKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ntfy => "ntfy",
            Self::UnifiedPush => "unifiedpush",
            Self::Webhook => "webhook",
            Self::Cast => "cast",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ntfy" => Ok(Self::Ntfy),
            "unifiedpush" | "unified_push" => Ok(Self::UnifiedPush),
            "webhook" => Ok(Self::Webhook),
            "cast" | "chromecast" | "google_cast" | "speaker" => Ok(Self::Cast),
            other => bail!(
                "unsupported push endpoint kind `{other}` (expected ntfy, unifiedpush, webhook, or cast)"
            ),
        }
    }
}

/// Full stored push endpoint record (server-internal; contains optional `auth_token`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushEndpointRecord {
    pub id: String,
    pub label: String,
    pub kind: PushEndpointKind,
    pub url: String,
    pub auth_token: Option<String>,
    pub events: Vec<String>,
    pub enabled: bool,
    pub device_id: Option<String>,
    pub last_sent_at: Option<i64>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl PushEndpointRecord {
    /// Returns `true` when this endpoint is enabled and subscribed to `event_name`.
    #[must_use]
    pub fn subscribes_to(&self, event_name: &str) -> bool {
        self.enabled && self.events.iter().any(|e| e == event_name)
    }
}

/// Redacted push endpoint metadata safe to return over HTTP APIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushEndpointPublic {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub url: String,
    pub has_auth_token: bool,
    pub events: Vec<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sent_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<&PushEndpointRecord> for PushEndpointPublic {
    fn from(rec: &PushEndpointRecord) -> Self {
        Self {
            id: rec.id.clone(),
            label: rec.label.clone(),
            kind: rec.kind.as_str().to_owned(),
            url: rec.url.clone(),
            has_auth_token: rec.auth_token.as_deref().is_some_and(|t| !t.is_empty()),
            events: rec.events.clone(),
            enabled: rec.enabled,
            device_id: rec.device_id.clone(),
            last_sent_at: rec.last_sent_at,
            last_status: rec.last_status.clone(),
            last_error: rec.last_error.clone(),
            created_at: rec.created_at,
            updated_at: rec.updated_at,
        }
    }
}

/// Request payload for creating or updating a push endpoint.
#[derive(Debug, Clone, Deserialize)]
pub struct UpsertPushEndpointRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub label: String,
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub auth_token: Option<String>,
    #[serde(default)]
    pub clear_auth_token: bool,
    #[serde(default)]
    pub events: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub device_id: Option<String>,
}

/// Returns `true` when a hostname/IP is permitted to use plaintext `http://` for self-hosted
/// loopback, LAN, or Tailscale push servers (never public internet endpoints).
#[must_use]
pub(crate) fn is_allowed_private_http_host(host: &str) -> bool {
    if is_metadata_domain(host) {
        return false;
    }
    if is_loopback_host_str(host) {
        return true;
    }
    if let Some(ip) = parse_ip_host(host) {
        return !is_always_blocked_ip(ip) && is_private_or_internal_ip(ip);
    }
    let norm = host.trim_end_matches('.').to_ascii_lowercase();
    if norm.is_empty() {
        return false;
    }
    let has_private_tld = matches!(
        norm.rsplit_once('.').map(|(_, tld)| tld),
        Some("local" | "lan" | "internal")
    );
    !norm.contains('.')
        || norm.ends_with(".ts.net")
        || norm.ends_with(".home.arpa")
        || has_private_tld
}

/// Validates and normalizes a push endpoint URL.
///
/// Rejects embedded credentials, control characters, metadata endpoints, link-local/unspecified
/// addresses, and plaintext `http://` targeting public internet hosts.
pub fn validate_push_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PUSH_URL_BYTES {
        bail!("push url must be 1..={MAX_PUSH_URL_BYTES} bytes");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("push url contains invalid control characters");
    }
    if trimmed.starts_with("cast://") {
        let (ip, port) = crate::speaker_cast_proto::parse_cast_url(trimmed)?;
        return Ok(match ip {
            std::net::IpAddr::V4(v4) => format!("cast://{v4}:{port}"),
            std::net::IpAddr::V6(v6) => format!("cast://[{v6}]:{port}"),
        });
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|e| anyhow::anyhow!("invalid push url: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("push url must not include embedded credentials");
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("push url must include a hostname"))?;
    if is_metadata_domain(host) || parse_ip_host(host).is_some_and(is_always_blocked_ip) {
        bail!("push url host `{host}` is blocked by SSRF policy");
    }
    match parsed.scheme() {
        "https" => {}
        "http" if is_allowed_private_http_host(host) => {}
        "http" => {
            bail!(
                "plaintext http:// push endpoints are only allowed for loopback, LAN, or Tailscale hosts; use https:// for public endpoints"
            )
        }
        other => bail!("unsupported push url scheme `{other}`"),
    }
    Ok(parsed.to_string())
}

pub(crate) fn validate_label(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PUSH_LABEL_BYTES {
        bail!("label must be 1..={MAX_PUSH_LABEL_BYTES} bytes");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("label contains invalid control characters");
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_optional_token(raw: Option<&str>) -> Result<Option<String>> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if val.len() > MAX_PUSH_TOKEN_BYTES {
        bail!("auth_token must be <= {MAX_PUSH_TOKEN_BYTES} bytes");
    }
    if val.chars().any(char::is_control) {
        bail!("auth_token contains invalid control characters");
    }
    Ok(Some(val.to_owned()))
}

pub(crate) fn validate_optional_device_id(raw: Option<&str>) -> Result<Option<String>> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if val.len() > MAX_PUSH_DEVICE_ID_BYTES {
        bail!("device_id must be <= {MAX_PUSH_DEVICE_ID_BYTES} bytes");
    }
    if !val
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    {
        bail!("device_id contains invalid characters");
    }
    Ok(Some(val.to_owned()))
}

pub(crate) fn validate_optional_id(raw: Option<&str>) -> Result<Option<String>> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if val.len() > MAX_PUSH_ID_BYTES {
        bail!("endpoint id must be <= {MAX_PUSH_ID_BYTES} bytes");
    }
    if !val
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("endpoint id contains invalid characters");
    }
    Ok(Some(val.to_owned()))
}

pub(crate) fn normalize_events(
    raw: Option<&[String]>,
    fallback: Option<&[String]>,
) -> Result<Vec<String>> {
    let Some(items) = raw else {
        return Ok(fallback.map_or_else(
            || ALL_PUSH_EVENTS.iter().map(|s| (*s).to_owned()).collect(),
            ToOwned::to_owned,
        ));
    };
    let mut out = Vec::with_capacity(items.len().min(ALL_PUSH_EVENTS.len()));
    for item in items {
        let norm = item.trim().to_ascii_lowercase();
        if !ALL_PUSH_EVENTS.contains(&norm.as_str()) {
            bail!("unsupported push event `{norm}`");
        }
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    if out.is_empty() {
        bail!("at least one push event must be selected");
    }
    Ok(out)
}
