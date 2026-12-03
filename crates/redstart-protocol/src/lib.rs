use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Metadata about a connected ACP agent server returned by `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub name: String,
    pub version: String,
}

/// Capabilities advertised by an ACP agent in `initialize.result.agentCapabilities`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct AgentCapabilities {
    pub load_session: bool,
    pub list_sessions: bool,
    pub resume_session: bool,
    pub fork_session: bool,
    pub close_session: bool,
    pub image_prompt: bool,
    pub audio_prompt: bool,
    pub embedded_context: bool,
}

/// Summary of an ACP session returned by `session/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// A single step inside an ACP `plan` session update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

/// A slash command advertised via `available_commands_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
}

/// A tool-call update emitted via `session/update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallUpdate {
    pub session_id: String,
    pub tool_call_id: String,
    pub title: String,
    pub kind: Option<String>,
    pub status: String,
    pub detail: Option<String>,
}

/// An option presented in an agent `session/request_permission` prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionChoice {
    pub option_id: String,
    pub name: String,
    pub kind: Option<String>,
}

/// A selectable choice within an ACP `configOption` (model, mode, reasoning effort, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

/// An ACP session configuration option (e.g., model, mode, or thinking effort).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfigOption {
    pub id: String,
    pub name: String,
    pub category: Option<String>,
    pub current_value: String,
    pub options: Vec<ConfigChoice>,
}

/// Context window / token usage reported by an ACP agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used_tokens: u64,
    pub max_tokens: u64,
}

/// A selectable option inside an agent `AskUserQuestion` prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestionOption {
    pub label: String,
    pub description: Option<String>,
}

/// A structured question attached to an ACP `session/request_permission` prompt
/// (e.g., `qwen-code` `ask_user_question`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestion {
    pub question: String,
    pub header: Option<String>,
    pub options: Vec<UserQuestionOption>,
    pub multi_select: bool,
}

/// An inbound `session/request_permission` request from the ACP agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionPrompt {
    pub request_id: u64,
    pub session_id: String,
    pub title: String,
    pub options: Vec<PermissionChoice>,
    pub questions: Vec<UserQuestion>,
}

/// Pairing payload encoded in `redstart://connect?...` QR codes and deep links.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub url: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub token: Option<String>,
}

impl std::fmt::Debug for PairingUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingUri")
            .field("url", &self.url)
            .field("name", &self.name)
            .field("cwd", &self.cwd)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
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
        let trimmed = raw.trim();
        let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
        let rest = without_fragment.strip_prefix("redstart://connect?")?;
        let mut url = None;
        let mut name = None;
        let mut cwd = None;
        let mut token = None;

        for pair in rest.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=')?;
            let decoded = percent_decode(v)?;
            let non_empty = if decoded.is_empty() {
                None
            } else {
                Some(decoded)
            };
            match k {
                "url" => url = non_empty,
                "name" => name = non_empty,
                "cwd" => cwd = non_empty,
                "token" => token = non_empty,
                _ => {}
            }
        }

        let url = url.filter(|u| {
            let lower = u.to_ascii_lowercase();
            (lower.starts_with("wss://") || lower.starts_with("ws://"))
                && !u.chars().any(char::is_control)
        })?;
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
            "clientCapabilities": {
                "terminal": true
            },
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
    build_new_session_request_with_dirs(id, cwd, &[])
}

/// Builds a JSON-RPC 2.0 `session/new` request with optional `additionalDirectories`.
#[must_use]
pub fn build_new_session_request_with_dirs(
    id: u64,
    cwd: &str,
    additional_directories: &[String],
) -> String {
    let mut params = json!({
        "cwd": cwd,
        "mcpServers": []
    });
    if !additional_directories.is_empty()
        && let Some(obj) = params.as_object_mut()
    {
        obj.insert(
            "additionalDirectories".to_owned(),
            json!(additional_directories),
        );
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": params
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/load` request.
#[must_use]
pub fn build_load_session_request(id: u64, session_id: &str, cwd: &str) -> String {
    build_load_session_request_with_dirs(id, session_id, cwd, &[])
}

/// Builds a JSON-RPC 2.0 `session/load` request with optional `additionalDirectories`.
#[must_use]
pub fn build_load_session_request_with_dirs(
    id: u64,
    session_id: &str,
    cwd: &str,
    additional_directories: &[String],
) -> String {
    let mut params = json!({
        "sessionId": session_id,
        "cwd": cwd,
        "mcpServers": []
    });
    if !additional_directories.is_empty()
        && let Some(obj) = params.as_object_mut()
    {
        obj.insert(
            "additionalDirectories".to_owned(),
            json!(additional_directories),
        );
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/load",
        "params": params
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/close` request.
#[must_use]
pub fn build_close_session_request(id: u64, session_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/close",
        "params": {
            "sessionId": session_id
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

/// HTTP/SSE MCP server specification attached to an ACP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerSpec {
    pub name: String,
    pub url: String,
}

/// Base64-encoded audio attachment included in a multimodal ACP `session/prompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptAudio {
    pub mime_type: String,
    pub data_base64: String,
}

/// Structured embedded context / resource link included in an ACP `session/prompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptResource {
    pub uri: String,
    pub name: Option<String>,
    pub mime_type: Option<String>,
    pub text: Option<String>,
}

/// Base64-encoded image attachment included in a multimodal ACP `session/prompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptImage {
    pub mime_type: String,
    pub data_base64: String,
}

/// Builds a JSON-RPC 2.0 `session/resume` request (lightweight re-attach without full history replay).
#[must_use]
pub fn build_resume_session_request(
    id: u64,
    session_id: &str,
    cwd: &str,
    additional_directories: &[String],
    mcp_servers: &[McpServerSpec],
) -> String {
    build_session_lifecycle_request(
        id,
        "session/resume",
        Some(session_id),
        cwd,
        additional_directories,
        mcp_servers,
    )
}

/// Builds a JSON-RPC 2.0 `session/fork` request (branches an existing session).
#[must_use]
pub fn build_fork_session_request(
    id: u64,
    session_id: &str,
    cwd: &str,
    additional_directories: &[String],
    mcp_servers: &[McpServerSpec],
) -> String {
    build_session_lifecycle_request(
        id,
        "session/fork",
        Some(session_id),
        cwd,
        additional_directories,
        mcp_servers,
    )
}

/// Builds a `session/new`, `session/load`, `session/resume`, or `session/fork` request with
/// optional `additionalDirectories` and HTTP/SSE `mcpServers`.
#[must_use]
pub fn build_session_lifecycle_request(
    id: u64,
    method: &str,
    session_id: Option<&str>,
    cwd: &str,
    additional_directories: &[String],
    mcp_servers: &[McpServerSpec],
) -> String {
    let mcp_json: Vec<Value> = mcp_servers
        .iter()
        .map(|s| {
            json!({
                "type": "http",
                "name": s.name,
                "url": s.url,
                "headers": []
            })
        })
        .collect();
    let mut params = json!({
        "cwd": cwd,
        "mcpServers": mcp_json
    });
    if let Some(obj) = params.as_object_mut() {
        if let Some(sid) = session_id {
            obj.insert("sessionId".to_owned(), json!(sid));
        }
        if !additional_directories.is_empty() {
            obj.insert(
                "additionalDirectories".to_owned(),
                json!(additional_directories),
            );
        }
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/prompt` request with a single text block.
#[must_use]
pub fn build_prompt_request(id: u64, session_id: &str, text: &str) -> String {
    build_prompt_request_full(id, session_id, text, &[], &[], &[])
}

/// Builds a JSON-RPC 2.0 `session/prompt` request with optional image content blocks.
#[must_use]
pub fn build_prompt_request_with_images(
    id: u64,
    session_id: &str,
    text: &str,
    images: &[PromptImage],
) -> String {
    build_prompt_request_full(id, session_id, text, images, &[], &[])
}

/// Builds a full multimodal JSON-RPC 2.0 `session/prompt` request supporting text, images,
/// audio, and structured `resource` / `resource_link` embedded context blocks.
#[must_use]
pub fn build_prompt_request_full(
    id: u64,
    session_id: &str,
    text: &str,
    images: &[PromptImage],
    audio: &[PromptAudio],
    resources: &[PromptResource],
) -> String {
    let mut blocks = Vec::with_capacity(images.len() + audio.len() + resources.len() + 1);
    for img in images {
        blocks.push(json!({
            "type": "image",
            "mimeType": img.mime_type,
            "data": img.data_base64
        }));
    }
    for clip in audio {
        blocks.push(json!({
            "type": "audio",
            "mimeType": clip.mime_type,
            "data": clip.data_base64
        }));
    }
    for res in resources {
        if let Some(body) = &res.text {
            let mut inner = json!({
                "uri": res.uri,
                "text": body
            });
            if let Some(mime) = &res.mime_type
                && let Some(obj) = inner.as_object_mut()
            {
                obj.insert("mimeType".to_owned(), json!(mime));
            }
            blocks.push(json!({
                "type": "resource",
                "resource": inner
            }));
        } else {
            let mut link = json!({
                "type": "resource_link",
                "uri": res.uri,
                "name": res.name.as_deref().unwrap_or(res.uri.as_str())
            });
            if let Some(mime) = &res.mime_type
                && let Some(obj) = link.as_object_mut()
            {
                obj.insert("mimeType".to_owned(), json!(mime));
            }
            blocks.push(link);
        }
    }
    if !text.is_empty() || blocks.is_empty() {
        blocks.push(json!({
            "type": "text",
            "text": text
        }));
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": blocks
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

/// Builds a JSON-RPC 2.0 `session/set_config_option` request.
#[must_use]
pub fn build_set_config_option_request(
    id: u64,
    session_id: &str,
    config_id: &str,
    value: &str,
) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/set_config_option",
        "params": {
            "sessionId": session_id,
            "configId": config_id,
            "value": value
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/cancel` notification to interrupt an active turn.
#[must_use]
pub fn build_cancel_notification(session_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": "session/cancel",
        "params": {
            "sessionId": session_id
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 response to an agent `session/request_permission` request.
#[must_use]
pub fn build_permission_response(request_id: u64, option_id: Option<&str>) -> String {
    build_permission_response_with_answers(
        request_id,
        option_id,
        None::<&std::collections::HashMap<String, String>>,
    )
}

/// Builds a JSON-RPC 2.0 response to an agent `session/request_permission` request,
/// optionally attaching structured `answers` (used by `AskUserQuestion` tools).
#[must_use]
pub fn build_permission_response_with_answers<S: std::hash::BuildHasher>(
    request_id: u64,
    option_id: Option<&str>,
    answers: Option<&std::collections::HashMap<String, String, S>>,
) -> String {
    let outcome = match option_id {
        Some(selected) => json!({
            "outcome": "selected",
            "optionId": selected
        }),
        None => json!({
            "outcome": "cancelled"
        }),
    };
    let mut result = serde_json::Map::new();
    result.insert("outcome".to_owned(), outcome);
    if let Some(map) = answers
        && !map.is_empty()
    {
        result.insert("answers".to_owned(), json!(map));
    }
    json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "result": Value::Object(result)
    })
    .to_string()
}

/// If `raw` is a JSON-RPC `$/ping` request with a valid string or numeric `id`, returns the
/// serialized pong response.
#[must_use]
pub fn try_handle_ping(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let method = value.get("method")?.as_str()?;
    if method != "$/ping" {
        return None;
    }
    let id = value.get("id")?;
    if !matches!(id, Value::Number(_) | Value::String(_)) {
        return None;
    }
    Some(
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })
        .to_string(),
    )
}

/// Normalizes an inbound JSON-RPC message into a single NDJSON-safe line.
///
/// Rejects empty payloads and multi-line NDJSON smuggling (multiple JSON objects separated by
/// newlines). Valid pretty-printed single JSON messages containing newlines are re-serialized
/// compactly onto a single line.
#[must_use]
pub fn normalize_inbound_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('\n') && !trimmed.contains('\r') {
        return Some(trimmed.to_owned());
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    serde_json::to_string(&value).ok()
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

fn capability_enabled(parent: Option<&Value>, key: &str) -> bool {
    match parent.and_then(|obj| obj.get(key)) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Object(_)) => true,
        _ => false,
    }
}

/// Extracts `AgentCapabilities` from an ACP `initialize` JSON-RPC response payload.
#[must_use]
pub fn parse_agent_capabilities(response: &Value) -> AgentCapabilities {
    let caps = response
        .get("result")
        .and_then(|r| r.get("agentCapabilities"));
    let session_caps = caps.and_then(|c| c.get("sessionCapabilities"));
    let prompt_caps = caps.and_then(|c| c.get("promptCapabilities"));
    AgentCapabilities {
        load_session: capability_enabled(caps, "loadSession"),
        list_sessions: capability_enabled(session_caps, "list"),
        resume_session: capability_enabled(session_caps, "resume"),
        fork_session: capability_enabled(session_caps, "fork"),
        close_session: capability_enabled(session_caps, "close"),
        image_prompt: capability_enabled(prompt_caps, "image"),
        audio_prompt: capability_enabled(prompt_caps, "audio"),
        embedded_context: capability_enabled(prompt_caps, "embeddedContext"),
    }
}

/// Formats a JSON-RPC 2.0 `error` object into a concise, human-readable message.
#[must_use]
pub fn format_rpc_error(err: &Value) -> String {
    let code = err.get("code").and_then(Value::as_i64);
    let method = err
        .get("data")
        .and_then(|d| d.get("method"))
        .and_then(Value::as_str);
    if code == Some(-32601) {
        return match method {
            Some(m) => format!("Not supported by this agent ({m})"),
            None => "Method not supported by this agent".to_owned(),
        };
    }
    if let Some(msg) = err.get("message").and_then(Value::as_str) {
        let cleaned = msg.replace("\\\"", "\"").trim().to_owned();
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    err.to_string()
}

/// Extracts user prompt text delta from `user_message_chunk` (emitted during `session/load` replay).
#[must_use]
pub fn parse_user_text_delta(notification: &Value) -> Option<(String, String)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "user_message_chunk" {
        return None;
    }
    let text = update.get("content")?.get("text")?.as_str()?.to_owned();
    Some((session_id, text))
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

/// Extracts a thought/reasoning text delta from `agent_thought_chunk`.
#[must_use]
pub fn parse_session_thought_delta(notification: &Value) -> Option<(String, String)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "agent_thought_chunk" {
        return None;
    }
    let text = update.get("content")?.get("text")?.as_str()?.to_owned();
    Some((session_id, text))
}

/// Extracts a tool-call event from `tool_call` or `tool_call_update` notifications.
#[must_use]
pub fn parse_tool_call_update(notification: &Value) -> Option<ToolCallUpdate> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    let kind_tag = update.get("sessionUpdate")?.as_str()?;
    if kind_tag != "tool_call" && kind_tag != "tool_call_update" {
        return None;
    }
    let is_partial_update = kind_tag == "tool_call_update";
    let tool_call_id = update.get("toolCallId")?.as_str()?.to_owned();
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(if is_partial_update { "" } else { "Tool call" })
        .to_owned();
    let kind = update
        .get("kind")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let status = update
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or(if is_partial_update { "" } else { "in_progress" })
        .to_owned();
    let detail = extract_tool_detail(update);
    Some(ToolCallUpdate {
        session_id,
        tool_call_id,
        title,
        kind,
        status,
        detail,
    })
}

fn extract_tool_detail(update: &Value) -> Option<String> {
    const MAX_CONTENT_ITEMS: usize = 16;
    const MAX_DIFF_LINE_CHARS: usize = 240;
    const MAX_TOTAL_DETAIL_CHARS: usize = 4096;

    let mut sections = Vec::new();
    let mut total_chars = 0usize;

    if let Some(content_arr) = update.get("content").and_then(Value::as_array) {
        for item in content_arr.iter().take(MAX_CONTENT_ITEMS) {
            if total_chars >= MAX_TOTAL_DETAIL_CHARS {
                break;
            }
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type == "diff" {
                let path = item.get("path").and_then(Value::as_str).unwrap_or("file");
                let old_text = item.get("oldText").and_then(Value::as_str).unwrap_or("");
                let new_text = item.get("newText").and_then(Value::as_str).unwrap_or("");
                let mut diff = format!("--- {path}\n+++ {path}\n");
                for line in old_text.lines().take(20) {
                    diff.push('-');
                    diff.push_str(&truncate_inline(line, MAX_DIFF_LINE_CHARS));
                    diff.push('\n');
                }
                for line in new_text.lines().take(20) {
                    diff.push('+');
                    diff.push_str(&truncate_inline(line, MAX_DIFF_LINE_CHARS));
                    diff.push('\n');
                }
                let clipped = truncate_detail(&diff, 2000);
                total_chars += clipped.chars().count();
                sections.push(clipped);
            } else if let Some(text) = item
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .or_else(|| item.get("text").and_then(Value::as_str))
                && !text.trim().is_empty()
            {
                let clipped = truncate_detail(text, 1200);
                total_chars += clipped.chars().count();
                sections.push(clipped);
            } else if item_type == "image"
                || item
                    .get("content")
                    .and_then(|c| c.get("type"))
                    .and_then(Value::as_str)
                    == Some("image")
            {
                let mime = item
                    .get("content")
                    .and_then(|c| c.get("mimeType"))
                    .and_then(Value::as_str)
                    .or_else(|| item.get("mimeType").and_then(Value::as_str))
                    .unwrap_or("image/png");
                let summary = format!("Showing binary file of type {mime}");
                total_chars += summary.chars().count();
                sections.push(summary);
            }
        }
    }

    if sections.is_empty()
        && let Some(raw_output) = update.get("rawOutput")
        && !raw_output.is_null()
    {
        let text = format_tool_value(raw_output);
        if !text.trim().is_empty() {
            sections.push(truncate_detail(&text, 1600));
        }
    }

    if sections.is_empty()
        && let Some(raw_input) = update.get("rawInput")
        && !raw_input.is_null()
    {
        let text = format_tool_value(raw_input);
        if !text.trim().is_empty() {
            sections.push(truncate_detail(&text, 1200));
        }
    }

    if sections.is_empty() {
        None
    } else {
        Some(truncate_detail(
            &sections.join("\n"),
            MAX_TOTAL_DETAIL_CHARS,
        ))
    }
}

fn format_tool_value(value: &Value) -> String {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('['))
                && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
                && matches!(parsed, Value::Object(_) | Value::Array(_))
            {
                let mut out = String::new();
                write_kv_value(&parsed, 0, &mut out);
                return out.trim_end().to_owned();
            }
            s.clone()
        }
        Value::Object(_) | Value::Array(_) => {
            let mut out = String::new();
            write_kv_value(value, 0, &mut out);
            out.trim_end().to_owned()
        }
        other => other.to_string(),
    }
}

fn write_kv_entry(prefix: &str, key: &str, value: &Value, child_indent: usize, out: &mut String) {
    match value {
        Value::Object(sub) if !sub.is_empty() => {
            out.push_str(prefix);
            out.push_str(key);
            out.push_str(":\n");
            write_kv_value(value, child_indent, out);
        }
        Value::Array(sub) if !sub.is_empty() => {
            out.push_str(prefix);
            out.push_str(key);
            out.push_str(":\n");
            write_kv_value(value, child_indent, out);
        }
        _ => {
            out.push_str(prefix);
            out.push_str(key);
            out.push_str(": ");
            write_kv_scalar(value, child_indent, out);
            out.push('\n');
        }
    }
}

fn write_kv_value(value: &Value, indent: usize, out: &mut String) {
    if out.len() >= 4096 || indent > 6 {
        return;
    }
    let pad = "  ".repeat(indent);
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str(&pad);
                out.push_str("{}\n");
                return;
            }
            for (k, v) in map {
                if out.len() >= 4096 {
                    break;
                }
                write_kv_entry(&pad, k, v, indent + 1, out);
            }
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                out.push_str(&pad);
                out.push_str("[]\n");
                return;
            }
            for item in arr.iter().take(24) {
                if out.len() >= 4096 {
                    break;
                }
                match item {
                    Value::Object(map) if !map.is_empty() => {
                        let first_prefix = format!("{pad}- ");
                        let next_prefix = format!("{pad}  ");
                        for (idx, (k, v)) in map.iter().enumerate() {
                            if out.len() >= 4096 {
                                break;
                            }
                            let prefix = if idx == 0 {
                                first_prefix.as_str()
                            } else {
                                next_prefix.as_str()
                            };
                            write_kv_entry(prefix, k, v, indent + 2, out);
                        }
                    }
                    Value::Array(_) => {
                        out.push_str(&pad);
                        out.push_str("-\n");
                        write_kv_value(item, indent + 1, out);
                    }
                    _ => {
                        out.push_str(&pad);
                        out.push_str("- ");
                        write_kv_scalar(item, indent + 1, out);
                        out.push('\n');
                    }
                }
            }
        }
        other => {
            out.push_str(&pad);
            write_kv_scalar(other, indent, out);
            out.push('\n');
        }
    }
}

fn write_kv_scalar(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => {
            if s.contains('\n') {
                let sub_pad = "  ".repeat(indent);
                out.push('\n');
                for line in s.lines().take(20) {
                    out.push_str(&sub_pad);
                    out.push_str(&truncate_inline(line, 240));
                    out.push('\n');
                }
                if out.ends_with('\n') {
                    out.pop();
                }
            } else {
                out.push_str(&truncate_inline(s, 400));
            }
        }
        Value::Object(_) => out.push_str("{}"),
        Value::Array(_) => out.push_str("[]"),
    }
}

fn truncate_inline(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn truncate_detail(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push_str("\n… (truncated)");
        out
    }
}

/// Extracts a `plan` checklist from a `session/update` notification.
#[must_use]
pub fn parse_plan_update(notification: &Value) -> Option<(String, Vec<PlanEntry>)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "plan" {
        return None;
    }
    let entries = update
        .get("entries")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            let content = item.get("content")?.as_str()?.to_owned();
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .to_owned();
            Some(PlanEntry { content, status })
        })
        .collect();
    Some((session_id, entries))
}

/// Extracts advertised slash commands from `available_commands_update`.
#[must_use]
pub fn parse_available_commands(notification: &Value) -> Option<(String, Vec<SlashCommand>)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "available_commands_update" {
        return None;
    }
    let commands = update
        .get("availableCommands")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            let raw = item.get("name")?.as_str()?.trim();
            if raw.is_empty() {
                return None;
            }
            let name = if raw.starts_with('/') {
                raw.to_owned()
            } else {
                format!("/{raw}")
            };
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            Some(SlashCommand { name, description })
        })
        .collect();
    Some((session_id, commands))
}

/// Parses an inbound `session/request_permission` JSON-RPC request from the agent.
#[must_use]
pub fn parse_permission_request(request: &Value) -> Option<PermissionPrompt> {
    if request.get("method")?.as_str()? != "session/request_permission" {
        return None;
    }
    let request_id = request.get("id")?.as_u64()?;
    let params = request.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let title = params
        .get("toolCall")
        .and_then(|tc| tc.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("Permission requested")
        .to_owned();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let option_id = opt.get("optionId")?.as_str()?.to_owned();
                    let name = opt.get("name")?.as_str()?.to_owned();
                    let kind = opt
                        .get("kind")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(PermissionChoice {
                        option_id,
                        name,
                        kind,
                    })
                })
                .collect()
        });
    let tool_call = params.get("toolCall");
    let raw_questions = tool_call
        .and_then(|tc| tc.get("_meta"))
        .and_then(|m| m.get("qwenQuestions"))
        .and_then(Value::as_array)
        .or_else(|| {
            tool_call
                .and_then(|tc| tc.get("rawInput"))
                .and_then(|ri| ri.get("questions"))
                .and_then(Value::as_array)
        });
    let questions = raw_questions.map_or_default(|arr| {
        arr.iter()
            .filter_map(|q| {
                let question = q.get("question")?.as_str()?.trim().to_owned();
                if question.is_empty() {
                    return None;
                }
                let header = q
                    .get("header")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let multi_select = q
                    .get("multiSelect")
                    .and_then(Value::as_bool)
                    .or_else(|| q.get("multi_select").and_then(Value::as_bool))
                    .unwrap_or(false);
                let q_options = q
                    .get("options")
                    .and_then(Value::as_array)
                    .map_or_default(|opts| {
                        opts.iter()
                            .filter_map(|o| {
                                let label = o.get("label")?.as_str()?.trim().to_owned();
                                if label.is_empty() {
                                    return None;
                                }
                                let description = o
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .map(|s| s.trim().to_owned())
                                    .filter(|s| !s.is_empty());
                                Some(UserQuestionOption { label, description })
                            })
                            .collect()
                    });
                Some(UserQuestion {
                    question,
                    header,
                    options: q_options,
                    multi_select,
                })
            })
            .collect()
    });
    Some(PermissionPrompt {
        request_id,
        session_id,
        title,
        options,
        questions,
    })
}

/// Parses ACP `configOptions` (or legacy `models`/`modes`) from a `session/new`, `session/load`,
/// `session/set_config_option` response, or `config_option_update` notification.
#[must_use]
pub fn parse_config_options(payload: &Value) -> Vec<SessionConfigOption> {
    if let Some(method) = payload.get("method").and_then(Value::as_str)
        && method != "session/update"
    {
        return Vec::new();
    }
    let container = payload
        .get("result")
        .filter(|v| v.is_object())
        .or_else(|| {
            let update = payload.get("params")?.get("update")?;
            if let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str)
                && kind != "config_option_update"
                && kind != "current_mode_update"
            {
                return None;
            }
            Some(update)
        })
        .unwrap_or(payload);

    if let Some(arr) = container.get("configOptions").and_then(Value::as_array) {
        let parsed: Vec<SessionConfigOption> = arr
            .iter()
            .filter_map(|item| {
                let id = item.get("id")?.as_str()?.to_owned();
                let name = item.get("name")?.as_str()?.to_owned();
                let category = item
                    .get("category")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let current_value = item.get("currentValue")?.as_str()?.to_owned();
                let options = item
                    .get("options")
                    .and_then(Value::as_array)
                    .map_or_default(|opts| parse_config_choices(opts));
                Some(SessionConfigOption {
                    id,
                    name,
                    category,
                    current_value,
                    options,
                })
            })
            .collect();
        if !parsed.is_empty() {
            return parsed;
        }
    }

    parse_legacy_models_and_modes(container)
}

fn parse_config_choices(opts: &[Value]) -> Vec<ConfigChoice> {
    let mut out = Vec::new();
    for opt in opts {
        if let Some(group_opts) = opt.get("options").and_then(Value::as_array) {
            out.extend(parse_config_choices(group_opts));
            continue;
        }
        let Some(value) = opt.get("value").and_then(Value::as_str) else {
            continue;
        };
        let Some(opt_name) = opt.get("name").and_then(Value::as_str) else {
            continue;
        };
        let description = opt
            .get("description")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        out.push(ConfigChoice {
            value: value.to_owned(),
            name: opt_name.to_owned(),
            description,
        });
    }
    out
}

fn parse_legacy_models_and_modes(container: &Value) -> Vec<SessionConfigOption> {
    let mut synthesized = Vec::new();
    if let Some(models) = container.get("models")
        && let Some(current) = models.get("currentModelId").and_then(Value::as_str)
    {
        let opts = models
            .get("availableModels")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        let value = m.get("modelId")?.as_str()?.to_owned();
                        let name = m
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(&value)
                            .to_owned();
                        let description = m
                            .get("description")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        Some(ConfigChoice {
                            value,
                            name,
                            description,
                        })
                    })
                    .collect()
            });
        synthesized.push(SessionConfigOption {
            id: "model".to_owned(),
            name: "Model".to_owned(),
            category: Some("model".to_owned()),
            current_value: current.to_owned(),
            options: opts,
        });
    }
    if let Some(modes) = container.get("modes")
        && let Some(current) = modes.get("currentModeId").and_then(Value::as_str)
    {
        let opts = modes
            .get("availableModes")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        let value = m.get("id")?.as_str()?.to_owned();
                        let name = m
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(&value)
                            .to_owned();
                        let description = m
                            .get("description")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        Some(ConfigChoice {
                            value,
                            name,
                            description,
                        })
                    })
                    .collect()
            });
        synthesized.push(SessionConfigOption {
            id: "mode".to_owned(),
            name: "Mode".to_owned(),
            category: Some("mode".to_owned()),
            current_value: current.to_owned(),
            options: opts,
        });
    }
    synthesized
}

/// Extracts context token usage from a `usage_update` notification or `session/prompt` result.
#[must_use]
pub fn parse_context_usage(payload: &Value) -> Option<ContextUsage> {
    // 1) `session/update` with `sessionUpdate == "usage_update"` (`used` / `size`)
    if let Some(update) = payload.get("params").and_then(|p| p.get("update"))
        && update.get("sessionUpdate").and_then(Value::as_str) == Some("usage_update")
    {
        let used = update.get("used").and_then(Value::as_u64)?;
        let size = update.get("size").and_then(Value::as_u64)?;
        if size > 0 {
            return Some(ContextUsage {
                used_tokens: used,
                max_tokens: size,
            });
        }
    }

    // 2) `result.usage` on `session/prompt` response (`totalTokens` / `contextWindow` or `inputTokens`)
    let usage = payload.get("result").and_then(|r| r.get("usage"))?;
    let used = usage
        .get("totalTokens")
        .and_then(Value::as_u64)
        .or_else(|| usage.get("inputTokens").and_then(Value::as_u64))?;
    let max = usage
        .get("contextWindow")
        .and_then(Value::as_u64)
        .or_else(|| usage.get("size").and_then(Value::as_u64))
        .unwrap_or(0);
    Some(ContextUsage {
        used_tokens: used,
        max_tokens: max,
    })
}

/// Extracts session summaries from an ACP `session/list` JSON-RPC response.
#[must_use]
pub fn parse_session_list(response: &Value) -> Vec<SessionSummary> {
    response
        .get("result")
        .and_then(|r| r.get("sessions"))
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("id").and_then(Value::as_str))?
                        .to_owned();
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let cwd = item
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(SessionSummary { id, title, cwd })
                })
                .collect()
        })
}

/// Extracts a live `session_info_update` title change `(session_id, title)` from a `session/update`.
#[must_use]
pub fn parse_session_info_update(notification: &Value) -> Option<(String, String)> {
    if notification.get("method").and_then(Value::as_str) != Some("session/update") {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId").and_then(Value::as_str)?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("session_info_update") {
        return None;
    }
    let title = update.get("title").and_then(Value::as_str)?.trim();
    if title.is_empty() {
        return None;
    }
    Some((session_id, title.to_owned()))
}

/// Extracts the `stopReason` string from an ACP `session/prompt` JSON-RPC response.
#[must_use]
pub fn parse_stop_reason(response: &Value) -> Option<String> {
    response
        .get("result")
        .and_then(|r| r.get("stopReason"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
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

    #[test]
    fn builds_full_multimodal_prompt_and_session_lifecycle_requests() {
        let prompt = build_prompt_request_full(
            7,
            "sess-1",
            "Check this",
            &[PromptImage {
                mime_type: "image/jpeg".to_owned(),
                data_base64: "AAAA".to_owned(),
            }],
            &[PromptAudio {
                mime_type: "audio/wav".to_owned(),
                data_base64: "BBBB".to_owned(),
            }],
            &[PromptResource {
                uri: "https://redstart.westness.cc".to_owned(),
                name: Some("Redstart Site".to_owned()),
                mime_type: Some("text/html".to_owned()),
                text: None,
            }],
        );
        let parsed: Value = serde_json::from_str(&prompt).expect("valid json");
        let blocks = parsed["params"]["prompt"].as_array().expect("blocks");
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[1]["type"], "audio");
        assert_eq!(blocks[2]["type"], "resource_link");
        assert_eq!(blocks[3]["type"], "text");

        let fork = build_fork_session_request(
            8,
            "sess-1",
            "/repos",
            &["/extra".to_owned()],
            &[McpServerSpec {
                name: "docs".to_owned(),
                url: "http://127.0.0.1:4001/mcp".to_owned(),
            }],
        );
        let fork_val: Value = serde_json::from_str(&fork).expect("valid fork json");
        assert_eq!(fork_val["method"], "session/fork");
        assert_eq!(fork_val["params"]["mcpServers"][0]["name"], "docs");
        assert_eq!(fork_val["params"]["additionalDirectories"][0], "/extra");

        let info_notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-1",
                "update": {
                    "sessionUpdate": "session_info_update",
                    "title": "Build Redstart ACP"
                }
            }
        });
        assert_eq!(
            parse_session_info_update(&info_notif),
            Some(("sess-1".to_owned(), "Build Redstart ACP".to_owned()))
        );
        assert_eq!(
            parse_stop_reason(&json!({"result": {"stopReason": "max_tokens"}})).as_deref(),
            Some("max_tokens")
        );
    }

    #[test]
    fn parses_agent_capabilities_and_formats_rpc_errors() {
        let init_resp = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "agentCapabilities": {
                    "loadSession": true,
                    "sessionCapabilities": {
                        "list": {},
                        "resume": {},
                        "fork": null
                    },
                    "promptCapabilities": {
                        "image": true,
                        "audio": false,
                        "embeddedContext": true
                    }
                }
            }
        });
        let caps = parse_agent_capabilities(&init_resp);
        assert!(caps.load_session);
        assert!(caps.list_sessions);
        assert!(caps.resume_session);
        assert!(!caps.fork_session);
        assert!(!caps.close_session);
        assert!(caps.image_prompt);
        assert!(!caps.audio_prompt);
        assert!(caps.embedded_context);

        let err = json!({
            "code": -32601,
            "data": { "method": "session/close" },
            "message": "\"Method not found\": session/close"
        });
        assert_eq!(
            format_rpc_error(&err),
            "Not supported by this agent (session/close)"
        );
    }

    #[test]
    fn parses_ask_user_question_permission_and_builds_answers_response() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s-1",
                "options": [
                    { "optionId": "proceed_once", "name": "Submit", "kind": "allow_once" },
                    { "optionId": "cancel", "name": "Cancel", "kind": "reject_once" }
                ],
                "toolCall": {
                    "title": "Ask user 1 question",
                    "_meta": {
                        "qwenInteractionKind": "user_question",
                        "qwenQuestions": [
                            {
                                "question": "Which shell config should I update?",
                                "header": "Shell",
                                "multiSelect": false,
                                "options": [
                                    { "label": "~/.bashrc (Recommended)", "description": "Standard bash config" },
                                    { "label": "~/.profile", "description": "POSIX login shell" }
                                ]
                            }
                        ]
                    }
                }
            }
        });
        let parsed = parse_permission_request(&req).expect("parsed permission");
        assert_eq!(parsed.questions.len(), 1);
        assert_eq!(parsed.questions[0].header.as_deref(), Some("Shell"));
        assert_eq!(parsed.questions[0].options.len(), 2);
        assert!(!parsed.questions[0].multi_select);

        let mut answers = std::collections::HashMap::new();
        answers.insert("0".to_owned(), "~/.bashrc (Recommended)".to_owned());
        let resp: Value = serde_json::from_str(&build_permission_response_with_answers(
            42,
            Some("proceed_once"),
            Some(&answers),
        ))
        .expect("valid json");
        assert_eq!(resp["result"]["outcome"]["optionId"], "proceed_once");
        assert_eq!(resp["result"]["answers"]["0"], "~/.bashrc (Recommended)");
    }

    #[test]
    fn rejects_ndjson_smuggling_and_compacts_multiline_json() {
        // Two JSON objects separated by newline must be rejected.
        assert!(
            normalize_inbound_message(
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$/ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"initialize\"}"
            )
            .is_none()
        );
        // Pretty-printed single JSON object is safely compacted to one line.
        let pretty = "{\n  \"jsonrpc\": \"2.0\",\n  \"id\": 1,\n  \"method\": \"$/ping\"\n}";
        let normalized = normalize_inbound_message(pretty).expect("compacted json");
        assert!(!normalized.contains('\n'));
        assert!(!normalized.contains('\r'));
    }

    #[test]
    fn rejects_invalid_ping_ids() {
        assert!(try_handle_ping(r#"{"jsonrpc":"2.0","method":"$/ping","id":null}"#).is_none());
        assert!(try_handle_ping(r#"{"jsonrpc":"2.0","method":"$/ping","id":true}"#).is_none());
        assert!(try_handle_ping(r#"{"jsonrpc":"2.0","method":"$/ping","id":[1]}"#).is_none());
        assert!(try_handle_ping(r#"{"jsonrpc":"2.0","method":"$/ping","id":"abc"}"#).is_some());
    }

    #[test]
    fn pairing_uri_handles_fragments_plus_schemes_and_redacts_debug() {
        let parsed = PairingUri::parse_uri(
            "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&token=a+b%2Bc&name=&cwd=#frag",
        )
        .expect("valid uri");
        assert_eq!(parsed.url, "wss://host.ts.net/acp");
        assert_eq!(parsed.token.as_deref(), Some("a+b+c"));
        assert_eq!(parsed.name, None);
        assert_eq!(parsed.cwd, None);

        let dbg = format!("{parsed:?}");
        assert!(!dbg.contains("a+b+c"));
        assert!(dbg.contains("[REDACTED]"));

        // Non-ws scheme must be rejected.
        assert!(
            PairingUri::parse_uri("redstart://connect?url=https%3A%2F%2Fevil.example").is_none()
        );
    }

    #[test]
    fn parses_grouped_config_options_and_null_fallbacks() {
        let grouped = json!({
            "result": {
                "configOptions": [{
                    "id": "model",
                    "name": "Model",
                    "currentValue": "g3",
                    "options": [{
                        "group": "gemini",
                        "name": "Gemini",
                        "options": [
                            { "value": "g3", "name": "Gemini 3" }
                        ]
                    }]
                }]
            }
        });
        let opts = parse_config_options(&grouped);
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].options.len(), 1);
        assert_eq!(opts[0].options[0].value, "g3");

        let usage = parse_context_usage(&json!({
            "result": { "usage": { "totalTokens": null, "inputTokens": 420, "contextWindow": null, "size": 1000 } }
        }))
        .expect("usage");
        assert_eq!(usage.used_tokens, 420);
        assert_eq!(usage.max_tokens, 1000);

        let sessions = parse_session_list(&json!({
            "result": { "sessions": [{ "sessionId": null, "id": "s-42", "title": "T" }] }
        }));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "s-42");
    }

    #[test]
    fn partial_tool_call_update_preserves_absent_fields_and_bounds_diffs() {
        let partial = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-1",
                    "status": "completed",
                    "content": [{
                        "type": "diff",
                        "path": "big.min.js",
                        "oldText": "x".repeat(50_000),
                        "newText": "y".repeat(50_000)
                    }]
                }
            }
        });
        let parsed = parse_tool_call_update(&partial).expect("parsed");
        assert_eq!(parsed.title, "");
        assert_eq!(parsed.status, "completed");
        assert!(parsed.detail.as_ref().expect("detail").len() < 4500);
    }

    #[test]
    fn formats_structured_tool_json_as_readable_kv_lines() {
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-2",
                    "title": "Run update_steps",
                    "kind": "other",
                    "rawInput": {
                        "steps": [
                            { "status": "in_progress", "title": "Audit codebase" },
                            { "status": "pending", "title": "Fix issues" }
                        ]
                    }
                }
            }
        });
        let parsed = parse_tool_call_update(&notif).expect("parsed");
        let detail = parsed.detail.expect("detail");
        assert!(detail.contains("steps:"));
        assert!(detail.contains("status: in_progress"));
        assert!(detail.contains("title: Audit codebase"));
        assert!(!detail.starts_with('{'));
    }

    #[test]
    fn summarizes_inline_image_content_blocks_in_tool_calls() {
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-img",
                    "title": "File assets/icon.png",
                    "kind": "read",
                    "status": "completed",
                    "content": [{
                        "type": "content",
                        "content": {
                            "type": "image",
                            "mimeType": "image/png",
                            "data": "iVBORw0KGgo="
                        }
                    }]
                }
            }
        });
        let parsed = parse_tool_call_update(&notif).expect("parsed");
        assert_eq!(
            parsed.detail.as_deref(),
            Some("Showing binary file of type image/png")
        );
    }

    #[test]
    fn normalizes_slash_commands_with_or_without_leading_slash() {
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        { "name": "compact", "description": "Compact context" },
                        { "name": "/plan", "description": "Plan work" },
                        { "name": "   ", "description": "Blank ignored" }
                    ]
                }
            }
        });
        let (sid, cmds) = parse_available_commands(&notif).expect("commands");
        assert_eq!(sid, "s-1");
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].name, "/compact");
        assert_eq!(cmds[1].name, "/plan");
    }
}
