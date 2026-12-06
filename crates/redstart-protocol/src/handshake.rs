use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Current monotonic Redstart server HTTP/ACP-extension API version.
pub const CURRENT_SERVER_API_VERSION: u32 = 1;

/// Minimum client API version required by this server.
pub const CURRENT_MIN_CLIENT_API_VERSION: u32 = 1;

/// Current monotonic API version spoken by this Redstart client.
pub const CLIENT_API_VERSION: u32 = 1;

/// Minimum server API version required by this client for hard compatibility.
/// Servers without `apiVersion` (legacy pre-handshake servers, represented as `0`)
/// receive a soft `ServerUpdateRecommended` warning while this remains `<= 1`, and
/// transition automatically to hard `ServerTooOld` once raised above `1`.
pub const CLIENT_MIN_SERVER_API_VERSION: u32 = 1;

/// Canonical feature capability flags advertised by `redstart-server` in both
/// `initialize._meta.redstart.capabilities` and authenticated `/healthz`.
pub const SERVER_CAPABILITIES: &[&str] = &[
    "version_handshake",
    "prompt_queue",
    "steer",
    "elicitation",
    "session_snapshot",
    "host_charts",
    "schedules",
    "mcp_bridge",
    "phone_bridge",
];

const MAX_CAPABILITIES: usize = 64;
const MAX_CAPABILITY_LEN: usize = 64;
const MAX_VERSION_LEN: usize = 64;

/// Parsed Redstart server version & capability metadata from `initialize._meta.redstart`
/// or authenticated `GET /healthz`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHandshakeInfo {
    pub server_version: Option<String>,
    pub api_version: u32,
    pub min_client_api_version: u32,
    pub capabilities: Vec<String>,
    pub host_os: Option<String>,
    pub legacy_unversioned: bool,
}

/// Compatibility classification produced by comparing client and server handshake versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerCompatibilityStatus {
    /// Client and server API versions match.
    Compatible,
    /// Connection works, but updating `redstart-server` is recommended for full features.
    ServerUpdateRecommended,
    /// Connection works, but updating the client app is recommended for newer server features.
    ClientUpdateRecommended,
    /// Server API version is below the client's hard minimum; server must be updated.
    ServerTooOld,
    /// Client API version is below the server's hard minimum; client app must be updated.
    ClientTooOld,
}

/// Structured result of evaluating client ↔ server API version compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerCompatibilityReport {
    pub status: ServerCompatibilityStatus,
    pub message: Option<String>,
    pub server_version: Option<String>,
    pub server_api_version: u32,
    pub min_client_api_version: u32,
    pub client_api_version: u32,
    pub min_server_api_version: u32,
    pub capabilities: Vec<String>,
    pub host_os: Option<String>,
    pub legacy_unversioned: bool,
    pub supports_self_update: bool,
}

impl ServerCompatibilityReport {
    /// Returns `true` when client and server cannot safely interoperate without an update.
    #[must_use]
    pub const fn is_hard_incompatible(&self) -> bool {
        matches!(
            self.status,
            ServerCompatibilityStatus::ServerTooOld | ServerCompatibilityStatus::ClientTooOld
        )
    }
}

fn sanitize_bounded_token(raw: &str, max_len: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return None;
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
    }) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn sanitize_host_os(raw: Option<&str>) -> Option<String> {
    let norm = raw?.trim().to_ascii_lowercase();
    match norm.as_str() {
        "linux" | "macos" | "windows" | "freebsd" => Some(norm),
        "" => None,
        _ => Some("other".to_owned()),
    }
}

fn parse_capabilities_array(arr: Option<&Vec<Value>>) -> Vec<String> {
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len().min(MAX_CAPABILITIES));
    for item in items.iter().take(MAX_CAPABILITIES) {
        let Some(raw) = item.as_str() else {
            continue;
        };
        let Some(clean) = sanitize_bounded_token(raw, MAX_CAPABILITY_LEN) else {
            continue;
        };
        if !out.contains(&clean) {
            out.push(clean);
        }
    }
    out
}

fn parse_u32_field(obj: &serde_json::Map<String, Value>, key: &str) -> Option<u32> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
}

/// ACP extension names advertised alongside server capabilities in `initialize._meta.redstart`.
pub const SERVER_EXTENSIONS: &[&str] = &[
    "fast_model",
    "prompt_queue",
    "steer",
    "elicitation",
    "session_compact",
    "system_prompt",
    "inline_commands",
    "subagents",
    "auth_lifecycle",
];

/// Stamps Redstart's authoritative host version and capability fields onto `result._meta.redstart`.
pub fn stamp_server_handshake_meta(
    rs_obj: &mut Map<String, Value>,
    server_version: &str,
    host_os: &str,
) {
    rs_obj.insert("serverVersion".to_owned(), Value::from(server_version));
    rs_obj.insert(
        "apiVersion".to_owned(),
        Value::from(CURRENT_SERVER_API_VERSION),
    );
    rs_obj.insert(
        "minClientApiVersion".to_owned(),
        Value::from(CURRENT_MIN_CLIENT_API_VERSION),
    );
    rs_obj.insert("capabilities".to_owned(), json!(SERVER_CAPABILITIES));
    rs_obj.insert("hostOs".to_owned(), Value::from(host_os));
    rs_obj.insert("extensions".to_owned(), json!(SERVER_EXTENSIONS));
}

/// Parses Redstart host version & capability metadata from a pre-parsed ACP `initialize` response `Value`.
#[must_use]
pub fn parse_server_handshake_value(root: &Value) -> ServerHandshakeInfo {
    let rs = root
        .get("result")
        .and_then(|r| r.get("_meta"))
        .and_then(|m| m.get("redstart"))
        .and_then(Value::as_object);
    let Some(rs) = rs else {
        return ServerHandshakeInfo {
            server_version: None,
            api_version: 0,
            min_client_api_version: 1,
            capabilities: Vec::new(),
            host_os: None,
            legacy_unversioned: true,
        };
    };

    let api_version = parse_u32_field(rs, "apiVersion").unwrap_or(0);
    let legacy_unversioned = api_version == 0;
    let min_client_api_version = parse_u32_field(rs, "minClientApiVersion")
        .filter(|&v| v > 0)
        .unwrap_or(1);
    let server_version = rs
        .get("serverVersion")
        .and_then(Value::as_str)
        .and_then(|s| sanitize_bounded_token(s, MAX_VERSION_LEN));
    let capabilities = parse_capabilities_array(rs.get("capabilities").and_then(Value::as_array));
    let host_os = sanitize_host_os(rs.get("hostOs").and_then(Value::as_str));

    ServerHandshakeInfo {
        server_version,
        api_version,
        min_client_api_version,
        capabilities,
        host_os,
        legacy_unversioned,
    }
}

/// Parses Redstart host version & capability metadata from an ACP `initialize` response JSON.
///
/// Legacy pre-handshake servers (missing `result._meta.redstart.apiVersion`) yield
/// `legacy_unversioned = true` and `api_version = 0`.
#[must_use]
pub fn parse_server_handshake(initialize_response_json: &str) -> ServerHandshakeInfo {
    let Ok(root) = serde_json::from_str::<Value>(initialize_response_json) else {
        return ServerHandshakeInfo {
            server_version: None,
            api_version: 0,
            min_client_api_version: 1,
            capabilities: Vec::new(),
            host_os: None,
            legacy_unversioned: true,
        };
    };
    parse_server_handshake_value(&root)
}

/// Parses Redstart host version & capability metadata from an authenticated `GET /healthz` JSON payload.
/// Returns `None` if the JSON is malformed or does not represent a `/healthz` status payload.
#[must_use]
pub fn parse_healthz_handshake(healthz_json: &str) -> Option<ServerHandshakeInfo> {
    let root = serde_json::from_str::<Value>(healthz_json).ok()?;
    let obj = root.as_object()?;
    if obj.get("status").and_then(Value::as_str) != Some("ok") {
        return None;
    }
    let api_version = parse_u32_field(obj, "api_version")
        .or_else(|| parse_u32_field(obj, "apiVersion"))
        .unwrap_or(0);
    let legacy_unversioned = api_version == 0;
    let min_client_api_version = parse_u32_field(obj, "min_client_api_version")
        .or_else(|| parse_u32_field(obj, "minClientApiVersion"))
        .filter(|&v| v > 0)
        .unwrap_or(1);
    let server_version = obj
        .get("server_version")
        .or_else(|| obj.get("serverVersion"))
        .and_then(Value::as_str)
        .and_then(|s| sanitize_bounded_token(s, MAX_VERSION_LEN));
    let capabilities = parse_capabilities_array(obj.get("capabilities").and_then(Value::as_array));
    let host_os = sanitize_host_os(
        obj.get("host_os")
            .or_else(|| obj.get("hostOs"))
            .and_then(Value::as_str),
    );

    Some(ServerHandshakeInfo {
        server_version,
        api_version,
        min_client_api_version,
        capabilities,
        host_os,
        legacy_unversioned,
    })
}

/// Evaluates compatibility between a server's advertised handshake and a client's supported API bounds.
#[must_use]
pub fn evaluate_server_compatibility(
    info: &ServerHandshakeInfo,
    client_api_version: u32,
    min_server_api_version: u32,
) -> ServerCompatibilityReport {
    let version_tag = info
        .server_version
        .as_deref()
        .map_or_else(String::new, |v| format!(" (v{v})"));

    let (status, message) = if info.legacy_unversioned {
        if min_server_api_version > 1 {
            (
                ServerCompatibilityStatus::ServerTooOld,
                Some(format!(
                    "This host is running a legacy redstart-server that does not support API v{min_server_api_version}. Update redstart-server on your host to connect."
                )),
            )
        } else {
            (
                ServerCompatibilityStatus::ServerUpdateRecommended,
                Some(
                    "This host is running an older redstart-server without version negotiation. Update your server for full compatibility."
                        .to_owned(),
                ),
            )
        }
    } else if info.api_version < min_server_api_version {
        (
            ServerCompatibilityStatus::ServerTooOld,
            Some(format!(
                "Host redstart-server{version_tag} speaks API v{}, but this app requires at least API v{min_server_api_version}. Update redstart-server on your host.",
                info.api_version
            )),
        )
    } else if client_api_version < info.min_client_api_version {
        (
            ServerCompatibilityStatus::ClientTooOld,
            Some(format!(
                "Host redstart-server{version_tag} requires client API v{}, but this app speaks API v{client_api_version}. Update the Redstart app to connect.",
                info.min_client_api_version
            )),
        )
    } else if info.api_version < client_api_version {
        (
            ServerCompatibilityStatus::ServerUpdateRecommended,
            Some(format!(
                "Host redstart-server{version_tag} speaks API v{} (client supports v{client_api_version}). Update your server for the latest features.",
                info.api_version
            )),
        )
    } else if info.api_version > client_api_version {
        (
            ServerCompatibilityStatus::ClientUpdateRecommended,
            Some(format!(
                "Host redstart-server{version_tag} speaks newer API v{} (this app supports v{client_api_version}). Update the Redstart app for the latest features.",
                info.api_version
            )),
        )
    } else {
        (ServerCompatibilityStatus::Compatible, None)
    };

    let supports_self_update = info.capabilities.iter().any(|c| c == "self_update");

    ServerCompatibilityReport {
        status,
        message,
        server_version: info.server_version.clone(),
        server_api_version: info.api_version,
        min_client_api_version: info.min_client_api_version,
        client_api_version,
        min_server_api_version,
        capabilities: info.capabilities.clone(),
        host_os: info.host_os.clone(),
        legacy_unversioned: info.legacy_unversioned,
        supports_self_update,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_full_initialize_handshake_and_evaluates_compatible() {
        let resp = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "protocolVersion": 1,
                "_meta": {
                    "redstart": {
                        "canonicalVersion": 1,
                        "serverVersion": "0.1.0",
                        "apiVersion": 1,
                        "minClientApiVersion": 1,
                        "hostOs": "linux",
                        "capabilities": ["version_handshake", "prompt_queue", "prompt_queue", "self_update"]
                    }
                }
            }
        })
        .to_string();

        let info = parse_server_handshake(&resp);
        assert!(!info.legacy_unversioned);
        assert_eq!(info.server_version.as_deref(), Some("0.1.0"));
        assert_eq!(info.api_version, 1);
        assert_eq!(info.min_client_api_version, 1);
        assert_eq!(info.host_os.as_deref(), Some("linux"));
        assert_eq!(
            info.capabilities,
            vec!["version_handshake", "prompt_queue", "self_update"]
        );

        let report = evaluate_server_compatibility(&info, 1, 1);
        assert_eq!(report.status, ServerCompatibilityStatus::Compatible);
        assert!(!report.is_hard_incompatible());
        assert!(report.supports_self_update);
        assert!(report.message.is_none());
    }

    #[test]
    fn classifies_legacy_server_soft_vs_hard_incompatibility() {
        let legacy = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "protocolVersion": 1,
                "_meta": { "redstart": { "canonicalVersion": 1 } }
            }
        })
        .to_string();
        let info = parse_server_handshake(&legacy);
        assert!(info.legacy_unversioned);
        assert_eq!(info.api_version, 0);

        let soft = evaluate_server_compatibility(&info, 1, 1);
        assert_eq!(
            soft.status,
            ServerCompatibilityStatus::ServerUpdateRecommended
        );
        assert!(!soft.is_hard_incompatible());

        let hard = evaluate_server_compatibility(&info, 2, 2);
        assert_eq!(hard.status, ServerCompatibilityStatus::ServerTooOld);
        assert!(hard.is_hard_incompatible());
    }

    #[test]
    fn classifies_server_too_old_client_too_old_and_soft_mismatches() {
        let server_v1 = ServerHandshakeInfo {
            server_version: Some("0.1.0".to_owned()),
            api_version: 1,
            min_client_api_version: 1,
            capabilities: vec!["version_handshake".to_owned()],
            host_os: Some("macos".to_owned()),
            legacy_unversioned: false,
        };
        assert_eq!(
            evaluate_server_compatibility(&server_v1, 2, 2).status,
            ServerCompatibilityStatus::ServerTooOld
        );
        assert_eq!(
            evaluate_server_compatibility(&server_v1, 2, 1).status,
            ServerCompatibilityStatus::ServerUpdateRecommended
        );

        let server_v3_min2 = ServerHandshakeInfo {
            server_version: Some("0.3.0".to_owned()),
            api_version: 3,
            min_client_api_version: 2,
            capabilities: vec!["version_handshake".to_owned()],
            host_os: Some("windows".to_owned()),
            legacy_unversioned: false,
        };
        assert_eq!(
            evaluate_server_compatibility(&server_v3_min2, 1, 1).status,
            ServerCompatibilityStatus::ClientTooOld
        );
        assert_eq!(
            evaluate_server_compatibility(&server_v3_min2, 2, 1).status,
            ServerCompatibilityStatus::ClientUpdateRecommended
        );
    }

    #[test]
    fn parses_authenticated_healthz_and_sanitizes_control_chars_and_bounds() {
        let healthz = json!({
            "status": "ok",
            "agent_running": true,
            "connected_clients": 2,
            "agents": ["agy"],
            "server_version": "0.2.0",
            "api_version": 2,
            "min_client_api_version": 1,
            "host_os": "Windows",
            "capabilities": ["version_handshake", "bad\ncap", "\u{202E}spoof", "\u{200F}rlm", "\u{061C}alm", "host_charts"]
        })
        .to_string();

        let info = parse_healthz_handshake(&healthz).expect("valid healthz");
        assert_eq!(info.server_version.as_deref(), Some("0.2.0"));
        assert_eq!(info.api_version, 2);
        assert_eq!(info.host_os.as_deref(), Some("windows"));
        assert_eq!(info.capabilities, vec!["version_handshake", "host_charts"]);

        assert!(parse_healthz_handshake(r#"{"status":"error"}"#).is_none());
    }
}
