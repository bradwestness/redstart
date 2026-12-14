//! Shared typed REST API client and parsers for `/api/host/manifest` and `/api/hosts`.

use reqwest::Url;
use serde_json::Value;

use super::fleet_menu_models::{
    CoreHostManifest, CoreTailnetDiscoveredHost, CoreTailnetHostsSnapshot,
};
use crate::http_client::{MAX_CONTROL_RESPONSE_BYTES, get_json_with_cap, is_valid_ws_url};
use crate::workspace_api_parse::{opt_bool, opt_non_blank};

const MANIFEST_READ_TIMEOUT_MS: u64 = 6_000;
const HOSTS_READ_TIMEOUT_MS: u64 = 8_000;
const MAX_DISCOVERED_PEERS: usize = 256;
const MAX_HOST_TAGS: usize = 128;

fn opt_trimmed(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn opt_clean_non_null(val: &Value, key: &str) -> Option<String> {
    opt_trimmed(val, key).filter(|s| s != "null")
}

fn parse_trimmed_string_list(val: &Value, key: &str) -> Vec<String> {
    val.get(key)
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_HOST_TAGS)
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
}

/// Parses a `GET /api/host/manifest` JSON payload.
#[uniffi::export]
#[must_use]
pub fn core_parse_host_manifest(raw_json: &str) -> Option<CoreHostManifest> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let host_id = opt_trimmed(&root, "host_id")?;
    let caller = root.get("caller");
    let caller_auth_kind = caller
        .and_then(|c| opt_trimmed(c, "auth_kind"))
        .unwrap_or_else(|| "unknown".to_owned());
    Some(CoreHostManifest {
        host_id,
        host_name: opt_trimmed(&root, "host_name").unwrap_or_default(),
        role: opt_trimmed(&root, "role").unwrap_or_else(|| "host".to_owned()),
        tailscale_auth_mode: opt_trimmed(&root, "tailscale_auth_mode")
            .unwrap_or_else(|| "auto".to_owned()),
        tailscale_auth_active: opt_bool(&root, "tailscale_auth_active", false),
        tailscale_tags: parse_trimmed_string_list(&root, "tailscale_tags"),
        caller_auth_kind,
        caller_login: caller.and_then(|c| opt_clean_non_null(c, "login")),
        caller_node_name: caller.and_then(|c| opt_clean_non_null(c, "node_name")),
        caller_capabilities: caller
            .map_or_default(|c| parse_trimmed_string_list(c, "capabilities")),
    })
}

/// Fetches host identity & caller capabilities via `GET /api/host/manifest`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_host_manifest(ws_url: &str, token: Option<String>) -> Option<CoreHostManifest> {
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/host/manifest",
        "",
        MANIFEST_READ_TIMEOUT_MS,
        MAX_CONTROL_RESPONSE_BYTES,
    )?;
    core_parse_host_manifest(&raw)
}

fn default_host_name_for_ws_url(ws_url: &str) -> String {
    Url::parse(ws_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "Redstart Host".to_owned())
}

/// Parses a `GET /api/hosts` JSON payload, filtering out invalid or non-`ws(s)://` peers.
#[uniffi::export]
#[must_use]
pub fn core_parse_tailnet_hosts(raw_json: &str) -> Option<CoreTailnetHostsSnapshot> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    if !root.is_object() {
        return None;
    }
    let self_obj = root.get("self_host");
    let discovered_peers = root
        .get("discovered_peers")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_DISCOVERED_PEERS)
                .filter_map(|obj| {
                    let ws_url = opt_trimmed(obj, "ws_url")?;
                    if !is_valid_ws_url(&ws_url) {
                        return None;
                    }
                    let host_name = opt_trimmed(obj, "host_name")
                        .unwrap_or_else(|| default_host_name_for_ws_url(&ws_url));
                    Some(CoreTailnetDiscoveredHost {
                        host_name,
                        dns_name: opt_trimmed(obj, "dns_name").unwrap_or_default(),
                        os: opt_trimmed(obj, "os").unwrap_or_default(),
                        web_url: opt_trimmed(obj, "web_url").unwrap_or_default(),
                        ws_url,
                        auth_required: opt_bool(obj, "auth_required", true),
                        agent_running: opt_bool(obj, "agent_running", false),
                        online: opt_bool(obj, "online", true),
                        relay: opt_clean_non_null(obj, "relay"),
                        tailscale_auth: opt_bool(obj, "tailscale_auth", false),
                        host_id: opt_clean_non_null(obj, "host_id"),
                        role: opt_clean_non_null(obj, "role"),
                        tags: parse_trimmed_string_list(obj, "tags"),
                        mesh_verified: opt_bool(obj, "mesh_verified", false),
                    })
                })
                .collect()
        });
    Some(CoreTailnetHostsSnapshot {
        self_host_id: self_obj.and_then(|s| opt_non_blank(s, "host_id")),
        self_host_name: self_obj.and_then(|s| opt_non_blank(s, "host_name")),
        self_tailnet_dns_name: self_obj.and_then(|s| opt_non_blank(s, "tailnet_dns_name")),
        tailnet_name: opt_non_blank(&root, "tailnet_name"),
        tailscale_available: opt_bool(&root, "tailscale_available", false),
        discovered_peers,
    })
}

/// Fetches sibling Tailscale hosts via `GET /api/hosts`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_tailnet_hosts(
    ws_url: &str,
    token: Option<String>,
    refresh: bool,
) -> Option<CoreTailnetHostsSnapshot> {
    let qs = if refresh { "refresh=1" } else { "" };
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/hosts",
        qs,
        HOSTS_READ_TIMEOUT_MS,
        MAX_CONTROL_RESPONSE_BYTES,
    )?;
    core_parse_tailnet_hosts(&raw)
}
