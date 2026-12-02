use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Metadata about a connected ACP agent server returned by `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub name: String,
    pub version: String,
}

/// Summary of an ACP session returned by `session/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// Pairing payload encoded in `redstart://connect?...` QR codes and deep links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub url: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub token: Option<String>,
}

impl PairingUri {
    /// Serializes this pairing config as a `redstart://connect?...` URI.
    #[must_use]
    pub fn to_uri_string(&self) -> String {
        let mut params = vec![format!("url={}", percent_encode(&self.url))];
        if let Some(name) = &self.name
            && !name.is_empty()
        {
            params.push(format!("name={}", percent_encode(name)));
        }
        if let Some(cwd) = &self.cwd
            && !cwd.is_empty()
        {
            params.push(format!("cwd={}", percent_encode(cwd)));
        }
        if let Some(token) = &self.token
            && !token.is_empty()
        {
            params.push(format!("token={}", percent_encode(token)));
        }
        format!("redstart://connect?{}", params.join("&"))
    }

    /// Parses a `redstart://connect?...` URI back into a `PairingUri`.
    #[must_use]
    pub fn parse_uri(raw: &str) -> Option<Self> {
        let rest = raw.trim().strip_prefix("redstart://connect?")?;
        let mut url = None;
        let mut name = None;
        let mut cwd = None;
        let mut token = None;

        for pair in rest.split('&') {
            let (k, v) = pair.split_once('=')?;
            let decoded = percent_decode(v)?;
            match k {
                "url" => url = Some(decoded),
                "name" => name = Some(decoded),
                "cwd" => cwd = Some(decoded),
                "token" => token = Some(decoded),
                _ => {}
            }
        }

        let url = url.filter(|u| !u.is_empty())?;
        Some(Self {
            url,
            name,
            cwd,
            token,
        })
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = hex_val(bytes[i + 1])?;
                let lo = hex_val(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Builds a JSON-RPC 2.0 `initialize` request for ACP protocol version 1.
#[must_use]
pub fn build_initialize_request(id: u64, client_name: &str, client_version: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {
                "name": client_name,
                "version": client_version
            }
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/new` request.
#[must_use]
pub fn build_new_session_request(id: u64, cwd: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": {
            "cwd": cwd,
            "mcpServers": []
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/load` request.
#[must_use]
pub fn build_load_session_request(id: u64, session_id: &str, cwd: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/load",
        "params": {
            "sessionId": session_id,
            "cwd": cwd,
            "mcpServers": []
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/list` request.
#[must_use]
pub fn build_list_sessions_request(id: u64) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/list",
        "params": {}
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/prompt` request with a single text block.
#[must_use]
pub fn build_prompt_request(id: u64, session_id: &str, text: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [
                {
                    "type": "text",
                    "text": text
                }
            ]
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `$/ping` heartbeat request.
#[must_use]
pub fn build_ping_request(id: u64) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "$/ping"
    })
    .to_string()
}

/// If `raw` is a JSON-RPC `$/ping` request with an `id`, returns the serialized pong response.
#[must_use]
pub fn try_handle_ping(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let method = value.get("method")?.as_str()?;
    if method != "$/ping" {
        return None;
    }
    let id = value.get("id")?;
    Some(
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })
        .to_string(),
    )
}

/// Trims trailing whitespace/newlines and returns `None` for empty payloads.
#[must_use]
pub fn normalize_inbound_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Extracts `AgentInfo` from an ACP `initialize` JSON-RPC response payload.
#[must_use]
pub fn parse_agent_info(response: &Value) -> Option<AgentInfo> {
    let info = response.get("result")?.get("agentInfo")?;
    let name = info.get("name")?.as_str()?.to_owned();
    let version = info
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    Some(AgentInfo { name, version })
}

/// Extracts text delta from a `session/update` ACP notification when present.
#[must_use]
pub fn parse_session_text_delta(notification: &Value) -> Option<(String, String)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    let kind = update.get("sessionUpdate")?.as_str()?;
    if kind != "agent_message_chunk" {
        return None;
    }
    let text = update.get("content")?.get("text")?.as_str()?.to_owned();
    Some((session_id, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_ping_requests() {
        let req = build_ping_request(42);
        let reply = try_handle_ping(&req).expect("pong reply");
        let parsed: Value = serde_json::from_str(&reply).expect("valid json");
        assert_eq!(parsed["id"], 42);
        assert_eq!(parsed["result"], json!({}));
    }

    #[test]
    fn ignores_non_ping_and_notifications() {
        assert!(try_handle_ping(&build_initialize_request(1, "redstart", "0.1.0")).is_none());
        assert!(try_handle_ping(r#"{"jsonrpc":"2.0","method":"$/ping"}"#).is_none());
        assert!(try_handle_ping("bad").is_none());
    }

    #[test]
    fn parses_agent_info_and_text_deltas() {
        let init_resp = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "agentInfo": { "name": "Antigravity ACP Server", "version": "1.5.22" }
            }
        });
        assert_eq!(
            parse_agent_info(&init_resp),
            Some(AgentInfo {
                name: "Antigravity ACP Server".to_owned(),
                version: "1.5.22".to_owned()
            })
        );

        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Hello!" }
                }
            }
        });
        assert_eq!(
            parse_session_text_delta(&notif),
            Some(("sess-1".to_owned(), "Hello!".to_owned()))
        );
    }

    #[test]
    fn round_trips_pairing_uri() {
        let pairing = PairingUri {
            url: "wss://bazzite.tailc8ba29.ts.net/acp".to_owned(),
            name: Some("bazzite dev".to_owned()),
            cwd: Some("/home/brad/source/repos".to_owned()),
            token: Some("tok+123/abc=".to_owned()),
        };
        let encoded = pairing.to_uri_string();
        assert!(encoded.starts_with("redstart://connect?url="));
        assert_eq!(PairingUri::parse_uri(&encoded), Some(pairing));
        assert_eq!(PairingUri::parse_uri("https://example.com"), None);
    }
}
