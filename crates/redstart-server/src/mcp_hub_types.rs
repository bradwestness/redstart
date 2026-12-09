use std::sync::atomic::{AtomicI64, Ordering};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::fleet_store::now_epoch_secs;
use crate::host_identity::current_host_identity;
pub use crate::mcp_hub_oauth::{PendingOAuthFlow, PendingOAuthStore, pkce_s256_challenge};
pub use crate::mcp_hub_url::{
    default_oauth_callback_url, is_loopback_url, oauth_issuers_match, resolve_oauth_callback_url,
    validate_mcp_endpoint_url, validate_oauth_discovered_url,
};

pub const MAX_HUB_SERVERS: i64 = 64;

static MONOTONIC_EPOCH: AtomicI64 = AtomicI64::new(1);

pub(crate) fn next_monotonic_epoch(min_exclusive: i64) -> i64 {
    let mut cur = MONOTONIC_EPOCH.load(Ordering::Relaxed);
    loop {
        let next = cur.max(min_exclusive).saturating_add(1);
        match MONOTONIC_EPOCH.compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::Relaxed)
        {
            Ok(_) => return next,
            Err(observed) => cur = observed,
        }
    }
}

pub(crate) struct PreparedUpsert {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) transport: String,
    pub(crate) auth_mode: String,
    pub(crate) endpoint_url: Option<String>,
    pub(crate) stdio_command: Option<String>,
    pub(crate) stdio_args: Vec<String>,
    pub(crate) allowlist: Option<Vec<String>>,
    pub(crate) approval: Option<Vec<String>>,
}

pub(crate) fn prepare_upsert(req: &UpsertMcpHubServerRequest) -> Result<PreparedUpsert> {
    let name: String = req.name.trim().chars().take(80).collect();
    if name.is_empty() {
        bail!("missing required `name`");
    }
    let raw_id = req
        .id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(req.catalog_id.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or(&name);
    let id = normalize_hub_server_id(raw_id)?;
    let transport = match req.transport.trim().to_ascii_lowercase().as_str() {
        "http" | "" => "http".to_owned(),
        "stdio" => "stdio".to_owned(),
        other => bail!("unsupported transport `{other}` (expected 'http' or 'stdio')"),
    };
    let auth_mode = match req.auth_mode.trim().to_ascii_lowercase().as_str() {
        "oauth2" => "oauth2".to_owned(),
        "bearer" => "bearer".to_owned(),
        "none" => "none".to_owned(),
        other => bail!("unsupported auth_mode `{other}` (expected 'oauth2', 'bearer', or 'none')"),
    };
    let endpoint_url = if transport == "http" {
        let raw = req
            .endpoint_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("`endpoint_url` is required for http transport"))?;
        Some(validate_mcp_endpoint_url(raw)?)
    } else {
        None
    };
    let stdio_command = if transport == "stdio" {
        let cmd = req
            .stdio_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("`stdio_command` is required for stdio transport"))?;
        if cmd.len() > 256 || cmd.chars().any(char::is_control) {
            bail!("invalid `stdio_command`");
        }
        Some(cmd.to_owned())
    } else {
        None
    };
    Ok(PreparedUpsert {
        id,
        name,
        transport,
        auth_mode,
        endpoint_url,
        stdio_command,
        stdio_args: req
            .stdio_args
            .iter()
            .take(32)
            .map(|s| s.chars().take(256).collect())
            .collect(),
        allowlist: req
            .tool_allowlist
            .as_deref()
            .map(|items| sanitize_name_list(items, 128)),
        approval: req
            .require_approval
            .as_deref()
            .map(|items| sanitize_name_list(items, 128)),
    })
}

pub(crate) fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn sanitize_name_list(items: &[String], max_items: usize) -> Vec<String> {
    items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .take(max_items)
        .map(ToOwned::to_owned)
        .collect()
}

/// Internal SQLite record for a managed MCP server (contains secret tokens — NEVER serialize to clients).
#[derive(Debug, Clone)]
pub struct McpHubServerRecord {
    pub id: String,
    pub name: String,
    pub catalog_id: Option<String>,
    pub transport: String,
    pub endpoint_url: Option<String>,
    pub stdio_command: Option<String>,
    pub stdio_args: Vec<String>,
    pub auth_mode: String,
    pub oauth_issuer: Option<String>,
    pub oauth_auth_endpoint: Option<String>,
    pub oauth_token_endpoint: Option<String>,
    pub oauth_registration_endpoint: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_client_secret: Option<String>,
    pub oauth_scopes: Option<String>,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_expires_at: Option<i64>,
    pub bearer_token: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub attach_default: bool,
    pub share_with_fleet: bool,
    pub tool_allowlist: Vec<String>,
    pub require_approval: Vec<String>,
    pub enabled: bool,
    pub auth_epoch: i64,
    pub token_epoch: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Client-safe public projection of a managed MCP server (all credentials strictly redacted).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpHubServerPublic {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdio_command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stdio_args: Vec<String>,
    pub auth_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_scopes: Option<String>,
    pub has_tokens: bool,
    pub has_refresh_token: bool,
    pub has_bearer_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expires_at: Option<i64>,
    pub status: String,
    pub needs_reconnect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub attach_default: bool,
    pub share_with_fleet: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_allowlist: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub require_approval: Vec<String>,
    pub enabled: bool,
    pub proxy_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_proxy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides_remote_hosts: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<&McpHubServerRecord> for McpHubServerPublic {
    fn from(r: &McpHubServerRecord) -> Self {
        let proxy_path = format!("/mcp-proxy/{}", r.id);
        let tailnet_proxy_url = r.share_with_fleet.then(|| {
            let base = current_host_identity()
                .web_url
                .trim_end_matches('/')
                .to_owned();
            format!("{base}{proxy_path}")
        });
        let has_tokens = r.access_token.as_deref().is_some_and(|s| !s.is_empty());
        let has_refresh_token = r.refresh_token.as_deref().is_some_and(|s| !s.is_empty());
        let has_bearer_token = r.bearer_token.as_deref().is_some_and(|s| !s.is_empty());
        let needs_reconnect = r.auth_mode == "oauth2"
            && (!has_tokens || matches!(r.status.as_str(), "needs_auth" | "auth_expired"));
        Self {
            id: r.id.clone(),
            name: r.name.clone(),
            catalog_id: r.catalog_id.clone(),
            transport: r.transport.clone(),
            endpoint_url: r.endpoint_url.clone(),
            stdio_command: r.stdio_command.clone(),
            stdio_args: r.stdio_args.clone(),
            auth_mode: r.auth_mode.clone(),
            oauth_issuer: r.oauth_issuer.clone(),
            oauth_client_id: r.oauth_client_id.clone(),
            oauth_scopes: r.oauth_scopes.clone(),
            has_tokens,
            has_refresh_token,
            has_bearer_token,
            token_expires_at: r.token_expires_at,
            status: r.status.clone(),
            needs_reconnect,
            last_error: r.last_error.clone(),
            attach_default: r.attach_default,
            share_with_fleet: r.share_with_fleet,
            tool_allowlist: r.tool_allowlist.clone(),
            require_approval: r.require_approval.clone(),
            enabled: r.enabled,
            proxy_path,
            tailnet_proxy_url,
            overrides_remote_hosts: Vec::new(),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// Request payload for creating or updating a managed MCP hub server.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Deserialize)]
pub struct UpsertMcpHubServerRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub catalog_id: Option<String>,
    #[serde(default = "default_http_transport")]
    pub transport: String,
    #[serde(default)]
    pub endpoint_url: Option<String>,
    #[serde(default)]
    pub stdio_command: Option<String>,
    #[serde(default)]
    pub stdio_args: Vec<String>,
    #[serde(default = "default_oauth_mode")]
    pub auth_mode: String,
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    #[serde(default)]
    pub oauth_client_secret: Option<String>,
    #[serde(default)]
    pub oauth_scopes: Option<String>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub clear_credentials: bool,
    #[serde(default)]
    pub attach_default: Option<bool>,
    #[serde(default)]
    pub share_with_fleet: Option<bool>,
    #[serde(default)]
    pub tool_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub require_approval: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn default_http_transport() -> String {
    "http".to_owned()
}
fn default_oauth_mode() -> String {
    "oauth2".to_owned()
}

/// Lightweight in-memory descriptor used by synchronous ACP `mcpServers` injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubInjectableServer {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub stdio_command: Option<String>,
    pub stdio_args: Vec<String>,
    pub attach_default: bool,
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct MergedUpsert {
    pub(crate) catalog_id: Option<String>,
    pub(crate) oauth_issuer: Option<String>,
    pub(crate) oauth_auth_endpoint: Option<String>,
    pub(crate) oauth_token_endpoint: Option<String>,
    pub(crate) oauth_registration_endpoint: Option<String>,
    pub(crate) oauth_client_id: Option<String>,
    pub(crate) oauth_client_secret: Option<String>,
    pub(crate) oauth_scopes: Option<String>,
    pub(crate) access_token: Option<String>,
    pub(crate) refresh_token: Option<String>,
    pub(crate) token_expires_at: Option<i64>,
    pub(crate) bearer_token: Option<String>,
    pub(crate) status: String,
    pub(crate) attach_default: bool,
    pub(crate) share_with_fleet: bool,
    pub(crate) allowlist: Vec<String>,
    pub(crate) approval: Vec<String>,
    pub(crate) enabled: bool,
    pub(crate) auth_epoch: i64,
    pub(crate) token_epoch: i64,
    pub(crate) created_at: i64,
    pub(crate) now: i64,
}

pub(crate) fn merge_existing_credentials(
    req: &UpsertMcpHubServerRequest,
    p: &PreparedUpsert,
    existing: Option<&McpHubServerRecord>,
) -> MergedUpsert {
    let now = now_epoch_secs();
    let drop_creds = req.clear_credentials
        || existing.is_some_and(|e| e.endpoint_url != p.endpoint_url || e.auth_mode != p.auth_mode);
    let oauth_client_changed = existing.is_some_and(|e| {
        clean_opt(req.oauth_client_id.as_deref())
            .is_some_and(|cid| e.oauth_client_id.as_deref() != Some(cid.as_str()))
            || clean_opt(req.oauth_client_secret.as_deref())
                .is_some_and(|sec| e.oauth_client_secret.as_deref() != Some(sec.as_str()))
    });
    let auth_epoch = match existing {
        Some(e) if !drop_creds && !oauth_client_changed => e.auth_epoch,
        Some(e) => next_monotonic_epoch(e.auth_epoch),
        None => next_monotonic_epoch(0),
    };
    let token_epoch = match existing {
        Some(e) if !drop_creds => e.token_epoch,
        Some(e) => e.token_epoch.saturating_add(1),
        None => 0,
    };
    let keep = |opt: Option<String>| if drop_creds { None } else { opt };
    let access_token = keep(existing.and_then(|e| e.access_token.clone()));
    let bearer_token = if req.clear_credentials {
        None
    } else {
        clean_opt(req.bearer_token.as_deref())
            .or_else(|| keep(existing.and_then(|e| e.bearer_token.clone())))
    };
    let status = compute_initial_status(
        &p.auth_mode,
        access_token.as_deref(),
        bearer_token.as_deref(),
        existing,
        drop_creds,
    );
    MergedUpsert {
        catalog_id: clean_opt(req.catalog_id.as_deref())
            .or_else(|| existing.and_then(|e| e.catalog_id.clone())),
        oauth_issuer: keep(existing.and_then(|e| e.oauth_issuer.clone())),
        oauth_auth_endpoint: keep(existing.and_then(|e| e.oauth_auth_endpoint.clone())),
        oauth_token_endpoint: keep(existing.and_then(|e| e.oauth_token_endpoint.clone())),
        oauth_registration_endpoint: keep(
            existing.and_then(|e| e.oauth_registration_endpoint.clone()),
        ),
        oauth_client_id: clean_opt(req.oauth_client_id.as_deref())
            .or_else(|| keep(existing.and_then(|e| e.oauth_client_id.clone()))),
        oauth_client_secret: clean_opt(req.oauth_client_secret.as_deref())
            .or_else(|| keep(existing.and_then(|e| e.oauth_client_secret.clone()))),
        oauth_scopes: clean_opt(req.oauth_scopes.as_deref())
            .or_else(|| keep(existing.and_then(|e| e.oauth_scopes.clone()))),
        access_token,
        refresh_token: keep(existing.and_then(|e| e.refresh_token.clone())),
        token_expires_at: (!drop_creds)
            .then(|| existing.and_then(|e| e.token_expires_at))
            .flatten(),
        bearer_token,
        status,
        attach_default: req
            .attach_default
            .unwrap_or_else(|| existing.is_none_or(|e| e.attach_default)),
        share_with_fleet: p.transport == "http"
            && req
                .share_with_fleet
                .unwrap_or_else(|| existing.is_some_and(|e| e.share_with_fleet)),
        allowlist: p
            .allowlist
            .clone()
            .unwrap_or_else(|| existing.map_or_else(Vec::new, |e| e.tool_allowlist.clone())),
        approval: p
            .approval
            .clone()
            .unwrap_or_else(|| existing.map_or_else(Vec::new, |e| e.require_approval.clone())),
        enabled: req
            .enabled
            .unwrap_or_else(|| existing.is_none_or(|e| e.enabled)),
        auth_epoch,
        token_epoch,
        created_at: existing.map_or(now, |e| e.created_at),
        now,
    }
}

fn compute_initial_status(
    auth_mode: &str,
    access_token: Option<&str>,
    bearer_token: Option<&str>,
    existing: Option<&McpHubServerRecord>,
    drop_creds: bool,
) -> String {
    match auth_mode {
        "none" => "ready".to_owned(),
        "bearer" => {
            if bearer_token.is_some_and(|t| !t.is_empty()) {
                "connected".to_owned()
            } else {
                "needs_auth".to_owned()
            }
        }
        _ => {
            if !drop_creds && access_token.is_some_and(|t| !t.is_empty()) {
                existing.map_or_else(|| "connected".to_owned(), |e| e.status.clone())
            } else {
                "needs_auth".to_owned()
            }
        }
    }
}

/// Validates and normalizes a hub server slug ID (`[a-z0-9_-]`, 1..=48 chars).
pub fn normalize_hub_server_id(raw: &str) -> Result<String> {
    let slug: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches(['-', '_']);
    if trimmed.is_empty() || trimmed.len() > 48 {
        bail!("MCP server id must be 1..=48 alphanumeric/hyphen/underscore characters");
    }
    if trimmed == "redstart-server" {
        bail!("`redstart-server` is reserved for the built-in host MCP server");
    }
    Ok(trimmed.to_owned())
}
