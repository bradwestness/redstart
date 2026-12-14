//! Shared typed REST API client for Fleet peer, health, update, wake, sync, and prefs endpoints.

use reqwest::Method;
use serde_json::{Map, Value, json};

use super::fleet_ops_models::{
    CoreFleetHostHealth, CoreFleetPeer, CoreFleetSyncResult, CoreFleetUpdateResult,
    CoreFleetWakeResult, CoreSaveFleetPeerRequest,
};
use super::fleet_ops_parse::{
    core_parse_fleet_health, core_parse_fleet_peers, parse_fleet_sync_result,
    parse_fleet_update_result, parse_fleet_wake_result, parse_object_or_empty, parse_peer_value,
    parse_synced_prefs,
};
use crate::RedstartError;
use crate::http_client::{
    HttpRequestSpec, MAX_CONTROL_RESPONSE_BYTES, encode_path_segment, get_json_with_cap,
    post_json_checked_with_cap, request_bytes, sanitize_error_text,
};
use crate::workspace_api_models::CoreKeyValuePair;

pub(crate) const FLEET_READ_TIMEOUT_MS: u64 = 10_000;
const FLEET_UPDATE_TIMEOUT_MS: u64 = 35_000;
pub(crate) const MAX_FLEET_RESPONSE_BYTES: usize = 512 * 1024;

pub(crate) fn post_fleet_unit(
    ws_url: &str,
    token: Option<&str>,
    endpoint: &str,
    body_json: &str,
) -> Result<(), RedstartError> {
    let raw = post_json_checked_with_cap(
        ws_url,
        token,
        endpoint,
        body_json,
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    let Some(obj) = parse_object_or_empty(&raw) else {
        return Err(RedstartError::RequestFailed {
            reason: "Unexpected non-JSON response from host".to_owned(),
        });
    };
    if obj.get("ok").and_then(Value::as_bool) == Some(false) {
        let reason = obj
            .get("error")
            .and_then(Value::as_str)
            .map(sanitize_error_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Request rejected by host".to_owned());
        return Err(RedstartError::RequestFailed { reason });
    }
    Ok(())
}

/// Fetches fleet host health telemetry via `GET /api/fleet/health`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_fleet_health(
    ws_url: &str,
    token: Option<String>,
    check_updates: bool,
) -> Option<Vec<CoreFleetHostHealth>> {
    let qs = if check_updates { "check_updates=1" } else { "" };
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/health",
        qs,
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    core_parse_fleet_health(&raw)
}

/// Fetches configured fleet peers via `GET /api/fleet/peers`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_fleet_peers(ws_url: &str, token: Option<String>) -> Option<Vec<CoreFleetPeer>> {
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/peers",
        "",
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    core_parse_fleet_peers(&raw)
}

/// Creates or updates a fleet peer via `POST /api/fleet/peers`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_save_fleet_peer(
    ws_url: &str,
    token: Option<String>,
    req: CoreSaveFleetPeerRequest,
) -> Result<CoreFleetPeer, RedstartError> {
    let trimmed_url = req.url_or_pairing.trim();
    let is_pairing = trimmed_url
        .get(..11)
        .is_some_and(|p| p.eq_ignore_ascii_case("redstart://"));
    let mut map = Map::new();
    if !req.name.trim().is_empty() {
        map.insert("name".to_owned(), json!(req.name.trim()));
    }
    if is_pairing {
        map.insert("pairing_uri".to_owned(), json!(trimmed_url));
    } else {
        map.insert("url".to_owned(), json!(trimmed_url));
    }
    if let Some(t) = req
        .peer_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("token".to_owned(), json!(t));
    }
    if let Some(m) = req
        .mac_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("mac_address".to_owned(), json!(m));
    }
    if let Some(w) = req
        .wol_broadcast
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("wol_broadcast".to_owned(), json!(w));
    }
    if let Some(h) = req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("host_id".to_owned(), json!(h));
    }
    if let Some(d) = req
        .tailnet_dns_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("tailnet_dns_name".to_owned(), json!(d));
    }
    map.insert("enabled".to_owned(), json!(req.enabled));
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/peers",
        &Value::Object(map).to_string(),
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    let root: Value = serde_json::from_str(&raw).map_err(|_| RedstartError::RequestFailed {
        reason: "Malformed peer response".to_owned(),
    })?;
    let peer_obj =
        root.get("peer")
            .filter(|v| v.is_object())
            .ok_or_else(|| RedstartError::RequestFailed {
                reason: "Missing peer in response".to_owned(),
            })?;
    Ok(parse_peer_value(peer_obj))
}

/// Deletes a fleet peer via `DELETE /api/fleet/peers/{peer_id}`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_delete_fleet_peer(ws_url: &str, token: Option<String>, peer_id: &str) -> bool {
    let Some(seg) = encode_path_segment(peer_id) else {
        return false;
    };
    let endpoint = format!("/api/fleet/peers/{seg}");
    let Ok(bytes) = request_bytes(&HttpRequestSpec {
        ws_url,
        token: token.as_deref(),
        method: Method::DELETE,
        endpoint: &endpoint,
        query_string: "",
        body: None,
        read_timeout_ms: FLEET_READ_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    }) else {
        return false;
    };
    let Ok(raw) = String::from_utf8(bytes) else {
        return false;
    };
    let Some(obj) = parse_object_or_empty(&raw) else {
        return false;
    };
    obj.get("ok").and_then(Value::as_bool).unwrap_or(true)
}

/// Triggers self-updates across fleet hosts via `POST /api/fleet/update`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_trigger_fleet_update(
    ws_url: &str,
    token: Option<String>,
    host_id: Option<String>,
    include_self: bool,
) -> Result<CoreFleetUpdateResult, RedstartError> {
    let mut map = Map::new();
    if let Some(h) = host_id.as_deref().filter(|s| !s.trim().is_empty()) {
        map.insert("host_id".to_owned(), json!(h));
    }
    map.insert("include_self".to_owned(), json!(include_self));
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/update",
        &Value::Object(map).to_string(),
        FLEET_UPDATE_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    parse_fleet_update_result(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed fleet update response".to_owned(),
    })
}

/// Sends a Wake-on-LAN packet to a peer via `POST /api/fleet/peers/{peer_id}/wake`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_wake_fleet_peer(
    ws_url: &str,
    token: Option<String>,
    peer_id: &str,
) -> Result<CoreFleetWakeResult, RedstartError> {
    let Some(seg) = encode_path_segment(peer_id) else {
        return Err(RedstartError::RequestFailed {
            reason: "Invalid peer ID".to_owned(),
        });
    };
    let endpoint = format!("/api/fleet/peers/{seg}/wake");
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        &endpoint,
        "{}",
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    parse_fleet_wake_result(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed wake response".to_owned(),
    })
}

/// Triggers an immediate fleet preference/state sync via `POST /api/fleet/sync`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
pub fn core_run_fleet_sync(
    ws_url: &str,
    token: Option<String>,
) -> Result<CoreFleetSyncResult, RedstartError> {
    let raw = post_json_checked_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/sync",
        "{}",
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    parse_fleet_sync_result(&raw).ok_or_else(|| RedstartError::RequestFailed {
        reason: "Malformed fleet sync response".to_owned(),
    })
}

/// Fetches synced UI preferences via `GET /api/fleet/prefs`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_synced_prefs(
    ws_url: &str,
    token: Option<String>,
) -> Option<Vec<CoreKeyValuePair>> {
    let raw = get_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/fleet/prefs",
        "",
        FLEET_READ_TIMEOUT_MS,
        MAX_FLEET_RESPONSE_BYTES,
    )?;
    parse_synced_prefs(&raw)
}

/// Pushes synced UI preferences via `POST /api/fleet/prefs`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_push_synced_prefs(
    ws_url: &str,
    token: Option<String>,
    prefs: Vec<CoreKeyValuePair>,
) -> bool {
    if prefs.is_empty() {
        return true;
    }
    let mut inner = Map::new();
    for pair in prefs {
        inner.insert(pair.key, Value::String(pair.value));
    }
    let payload = json!({ "prefs": Value::Object(inner) }).to_string();
    post_fleet_unit(ws_url, token.as_deref(), "/api/fleet/prefs", &payload).is_ok()
}
