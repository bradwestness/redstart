pub mod agent_hub;
pub mod cli_resume;
pub mod code_fold;
pub mod diff_domain;
pub mod diff_structured;
pub mod dynamic_panel;
mod elicitation;
mod handshake;
pub mod lsp;
mod pairing;
mod phase2;
mod phase3;
pub mod pty_crypto;
#[cfg(test)]
mod pty_crypto_tests;
pub mod pty_frames;
pub mod pty_status;
pub mod stream_smooth;
pub mod streaming_markdown;
mod tool_detail;
pub mod unified_menu;
mod usage;
mod user_chunk;
pub mod virtual_display;
pub use elicitation::{
    ElicitationField, ElicitationOption, ElicitationPrompt, QueuedPromptSnapshotItem,
    build_elicitation_response, is_safe_elicitation_url, parse_elicitation_complete,
    parse_elicitation_request, parse_queue_update,
};
pub use handshake::{
    CLIENT_API_VERSION, CLIENT_MIN_SERVER_API_VERSION, CURRENT_MIN_CLIENT_API_VERSION,
    CURRENT_SERVER_API_VERSION, SERVER_CAPABILITIES, ServerCompatibilityReport,
    ServerCompatibilityStatus, ServerHandshakeInfo, build_viewing_session_notification,
    evaluate_server_compatibility, parse_healthz_handshake, parse_server_handshake,
    parse_server_handshake_value, stamp_server_handshake_meta, stamp_server_host_identity,
};
pub use pairing::{PairingUri, has_embedded_token_query, has_url_userinfo, is_valid_host_id};
pub use phase2::{
    CompactionEvent, build_compact_session_request, build_new_session_request_with_system_prompt,
    parse_compaction_update, parse_inline_available_commands,
};
pub use phase3::{
    AuthCapabilities, AuthMethod, SubagentActivity, build_authenticate_request,
    build_logout_request, is_auth_required_error, parse_auth_capabilities,
    parse_auth_methods_array, parse_auth_required_update, parse_raw_auth_capabilities,
    parse_subagent_update,
};
pub use pty_crypto::{
    PtyCipherState, PtyHandshakeKeypair, PtyOpenHalf, PtyRole, PtySealHalf,
    derive_cipher_state_from_shared,
};
pub use pty_frames::{
    MAX_PTY_PLAINTEXT_BYTES, MAX_PTY_WIRE_FRAME_BYTES, MAX_SUGGESTED_COMMAND_CHARS, PTY_MAX_COLS,
    PTY_MAX_ROWS, PTY_MIN_COLS, PTY_MIN_ROWS, PTY_PROTOCOL_VERSION, PtyClientHello, PtyCryptoError,
    PtyFrame, PtyServerHello, clamp_pty_dimensions, is_secure_pty_url,
    is_strict_loopback_authority, sanitize_terminal_command,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tool_detail::extract_tool_detail;
pub use usage::{ContextUsage, parse_context_usage};
pub use user_chunk::{is_user_message_chunk, parse_user_text_delta};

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
    /// Non-negative integer JSON-RPC `id`, if the request used a `u64`-compatible numeric ID.
    pub request_id: Option<u64>,
    /// Raw JSON-serialized JSON-RPC `id` (supports numeric and string IDs cleanly).
    pub request_id_json: String,
    pub session_id: String,
    pub title: String,
    pub options: Vec<PermissionChoice>,
    pub questions: Vec<UserQuestion>,
}

/// Builds a JSON-RPC 2.0 `initialize` request for ACP protocol version 1,
/// advertising Redstart's supported canonical ACP versions for host negotiation.
#[must_use]
pub fn build_initialize_request(id: u64, client_name: &str, client_version: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "terminal": true,
                "elicitation": {
                    "form": {},
                    "url": {}
                }
            },
            "clientInfo": {
                "name": client_name,
                "version": client_version
            },
            "_meta": {
                "redstart": {
                    "supportedCanonicalVersions": [1],
                    "clientApiVersion": CLIENT_API_VERSION,
                    "minServerApiVersion": CLIENT_MIN_SERVER_API_VERSION
                }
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
    build_list_sessions_request_for_cwd(id, None)
}

/// Builds a JSON-RPC 2.0 `session/list` request optionally scoped to `cwd`
/// (needed by per-workspace ACP agents such as `qwen --acp`).
#[must_use]
pub fn build_list_sessions_request_for_cwd(id: u64, cwd: Option<&str>) -> String {
    let params = match cwd.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
        Some(dir) => json!({ "cwd": dir }),
        None => json!({}),
    };
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/list",
        "params": params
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
    build_prompt_request_with_queue_mode(id, session_id, text, images, audio, resources, None)
}

/// Builds a multimodal `session/prompt` request with an optional Redstart `prompt_queue`/`steer`
/// extension directive (`"queue"`, `"steer"`, or `"auto"`) in `params._meta.redstart.queueMode`.
#[must_use]
pub fn build_prompt_request_with_queue_mode(
    id: u64,
    session_id: &str,
    text: &str,
    images: &[PromptImage],
    audio: &[PromptAudio],
    resources: &[PromptResource],
    queue_mode: Option<&str>,
) -> String {
    build_prompt_request_with_queue_mode_and_cwd(
        id, session_id, text, images, audio, resources, queue_mode, None,
    )
}

/// Builds a `session/prompt` request carrying an optional Redstart `queueMode` (`"queue"`,
/// `"steer"`, or `"auto"`) and optional session `cwd` inside `params._meta.redstart`.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn build_prompt_request_with_queue_mode_and_cwd(
    id: u64,
    session_id: &str,
    text: &str,
    images: &[PromptImage],
    audio: &[PromptAudio],
    resources: &[PromptResource],
    queue_mode: Option<&str>,
    cwd: Option<&str>,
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
    let mut params = json!({
        "sessionId": session_id,
        "prompt": blocks
    });
    if let Some(mode) = queue_mode.map(str::trim).filter(|m| !m.is_empty())
        && let Some(obj) = params.as_object_mut()
    {
        let mut rs = serde_json::Map::new();
        rs.insert("queueMode".to_owned(), json!(mode));
        if let Some(dir) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
            rs.insert("cwd".to_owned(), json!(dir));
        }
        obj.insert("_meta".to_owned(), json!({ "redstart": rs }));
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": params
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

/// Builds a JSON-RPC 2.0 `session/set_mode` request (used by legacy ACP agents such as Gemini CLI).
#[must_use]
pub fn build_set_mode_request(id: u64, session_id: &str, mode_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/set_mode",
        "params": {
            "sessionId": session_id,
            "modeId": mode_id
        }
    })
    .to_string()
}

/// Builds a JSON-RPC 2.0 `session/set_model` request (used by legacy ACP agents such as Gemini CLI).
#[must_use]
pub fn build_set_model_request(id: u64, session_id: &str, model_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/set_model",
        "params": {
            "sessionId": session_id,
            "modelId": model_id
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
/// preserving the original raw JSON-serialized JSON-RPC `id` (numeric or string).
#[must_use]
pub fn build_permission_response_raw_id(request_id_json: &str, option_id: Option<&str>) -> String {
    build_permission_response_raw_id_with_answers(
        request_id_json,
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
    build_permission_response_raw_id_with_answers(&request_id.to_string(), option_id, answers)
}

/// Builds a JSON-RPC 2.0 response to an agent `session/request_permission` request with a raw
/// JSON-serialized `id`, optionally attaching structured `answers`.
#[must_use]
pub fn build_permission_response_raw_id_with_answers<S: std::hash::BuildHasher>(
    request_id_json: &str,
    option_id: Option<&str>,
    answers: Option<&std::collections::HashMap<String, String, S>>,
) -> String {
    let id = match serde_json::from_str::<Value>(request_id_json) {
        Ok(Value::String(s)) => Value::String(s),
        Ok(Value::Number(n)) if n.is_i64() || n.is_u64() => Value::Number(n),
        _ => Value::String(request_id_json.to_owned()),
    };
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
        "id": id,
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

/// Normalizes an inbound JSON-RPC message into a canonical single-line JSON object.
///
/// Rejects empty payloads, non-JSON text, non-object JSON (such as batch arrays), and multi-line
/// NDJSON smuggling. Parsing and re-serializing also canonicalizes RFC 8259 escape sequences
/// (e.g. `\u0069d` or `\/`) so downstream host interceptors cannot be bypassed.
#[must_use]
pub fn normalize_inbound_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    if !value.is_object() {
        return None;
    }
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
    let details = err
        .get("data")
        .and_then(|d| {
            d.as_str()
                .or_else(|| d.get("details").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(msg) = err.get("message").and_then(Value::as_str) {
        let cleaned = msg.replace("\\\"", "\"").trim().to_owned();
        if let Some(detail) = details
            && (cleaned.is_empty()
                || cleaned.eq_ignore_ascii_case("internal error")
                || cleaned.eq_ignore_ascii_case("server error")
                || cleaned.eq_ignore_ascii_case("invalid params"))
        {
            return detail.to_owned();
        }
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    if let Some(detail) = details {
        return detail.to_owned();
    }
    err.to_string()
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
    // Ignore metadata-only partial `tool_call_update` pings (e.g. Qwen's `_meta.toolLifecycle`)
    // that carry no title, kind, status, or content/raw payload.
    if is_partial_update
        && title.is_empty()
        && kind.is_none()
        && status.is_empty()
        && detail.is_none()
    {
        return None;
    }
    Some(ToolCallUpdate {
        session_id,
        tool_call_id,
        title,
        kind,
        status,
        detail,
    })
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

/// Maximum byte length accepted for an inbound JSON-RPC string `id`.
pub const MAX_JSONRPC_STRING_ID_BYTES: usize = 256;
/// Maximum serialized JSON byte length accepted for an inbound JSON-RPC `id`.
pub const MAX_JSONRPC_ID_JSON_BYTES: usize = 2048;

/// Validates and canonically serializes an inbound JSON-RPC `id` (integer or bounded string).
#[must_use]
pub fn serialize_valid_jsonrpc_id(id: &Value) -> Option<String> {
    let valid = match id {
        Value::String(s) => s.len() <= MAX_JSONRPC_STRING_ID_BYTES,
        Value::Number(n) => n.is_u64() || n.is_i64(),
        _ => false,
    };
    if !valid {
        return None;
    }
    let encoded = serde_json::to_string(id).ok()?;
    if encoded.len() > MAX_JSONRPC_ID_JSON_BYTES {
        return None;
    }
    Some(encoded)
}

/// Parses an inbound `session/request_permission` JSON-RPC request from the agent.
#[must_use]
pub fn parse_permission_request(request: &Value) -> Option<PermissionPrompt> {
    if request.get("method")?.as_str()? != "session/request_permission" {
        return None;
    }
    let id = request.get("id")?;
    let request_id_json = serialize_valid_jsonrpc_id(id)?;
    let request_id = id.as_u64();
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
    let questions = parse_permission_questions(params.get("toolCall"));
    Some(PermissionPrompt {
        request_id,
        request_id_json,
        session_id,
        title,
        options,
        questions,
    })
}

fn parse_permission_questions(tool_call: Option<&Value>) -> Vec<UserQuestion> {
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
    raw_questions.map_or_default(|arr| {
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
    })
}

/// Extracts `(session_id, current_mode_id)` from a `current_mode_update` `session/update`
/// notification (emitted by Claude, Goose, `OpenCode`, and Gemini when switching modes).
#[must_use]
pub fn parse_current_mode_update(notification: &Value) -> Option<(String, String)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "current_mode_update" {
        return None;
    }
    let mode_id = update
        .get("currentModeId")
        .or_else(|| update.get("modeId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    Some((session_id, mode_id))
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
            .filter(|item| is_config_option_available(item))
            .filter_map(|item| {
                let id = item
                    .get("id")
                    .or_else(|| item.get("configId"))
                    .and_then(Value::as_str)?
                    .to_owned();
                let name = item.get("name")?.as_str()?.to_owned();
                let category = item
                    .get("category")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let current_val = item.get("currentValue")?;
                let (current_value, options) = if let Some(b) = current_val.as_bool() {
                    let cur = if b { "true" } else { "false" }.to_owned();
                    let opts = vec![
                        ConfigChoice {
                            value: "false".to_owned(),
                            name: "Off".to_owned(),
                            description: None,
                        },
                        ConfigChoice {
                            value: "true".to_owned(),
                            name: "On".to_owned(),
                            description: None,
                        },
                    ];
                    (cur, opts)
                } else {
                    let cur = current_val.as_str()?.to_owned();
                    let opts = item
                        .get("options")
                        .and_then(Value::as_array)
                        .map_or_default(|opts| parse_config_choices(opts));
                    (cur, opts)
                };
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

fn is_config_option_available(item: &Value) -> bool {
    let Some(meta) = item.get("_meta").and_then(Value::as_object) else {
        return true;
    };
    !meta
        .values()
        .any(|v| v.get("available").and_then(Value::as_bool) == Some(false))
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

fn is_private_use_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}'
    )
}

/// Normalizes a session display title by trimming whitespace and stripping leading Unicode
/// Private Use Area (e.g. Nerd Font terminal icon) prefixes that render as tofu boxes in browsers
/// and mobile system fonts.
#[must_use]
pub fn sanitize_session_title(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().next().is_some_and(is_private_use_char) {
        let stripped = trimmed
            .trim_start_matches(|c: char| {
                is_private_use_char(c)
                    || matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{200D}')
                    || c.is_whitespace()
            })
            .trim();
        if !stripped.is_empty() {
            return Some(stripped.to_owned());
        }
    }
    Some(trimmed.to_owned())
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
                        .and_then(sanitize_session_title);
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
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .and_then(sanitize_session_title)?;
    Some((session_id, title))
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
            url: "wss://my-host.tail12345.ts.net/acp".to_owned(),
            name: Some("my-host dev".to_owned()),
            cwd: Some("/home/dev/repos".to_owned()),
            token: Some("tok+123/abc=".to_owned()),
            host_id: Some("rs-host-abc".to_owned()),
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
        // Escaped JSON keys and solidus slashes are canonicalized so downstream interceptors work.
        let escaped = r#"{"jsonrpc":"2.0","\u0069d":"qprompt-1-0","method":"session\/load"}"#;
        let canonical = normalize_inbound_message(escaped).expect("canonicalized json");
        assert!(canonical.contains("\"id\":\"qprompt-1-0\""));
        assert!(canonical.contains("\"method\":\"session/load\""));
        // Non-JSON raw text and JSON-RPC batch arrays are rejected.
        assert!(normalize_inbound_message("not json at all").is_none());
        assert!(
            normalize_inbound_message(r#"[{"jsonrpc":"2.0","id":1,"method":"$/ping"}]"#).is_none()
        );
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

    #[test]
    fn qwen_dialect_filters_unavailable_config_options_and_lifecycle_pings() {
        let req = build_list_sessions_request_for_cwd(9, Some("/var/home/user/repo"));
        let req_v: Value = serde_json::from_str(&req).expect("valid json");
        assert_eq!(req_v["params"]["cwd"], "/var/home/user/repo");

        let cfg_payload = json!({
            "result": {
                "configOptions": [
                    {
                        "id": "mode",
                        "name": "Mode",
                        "currentValue": "auto",
                        "options": [{"value": "auto", "name": "Auto"}]
                    },
                    {
                        "id": "workflow_mode",
                        "name": "Workflow mode",
                        "currentValue": "off",
                        "options": [{"value": "off", "name": "Off"}, {"value": "on", "name": "On"}],
                        "_meta": {"qwen.workflowMode": {"available": false, "reason": "workflow_unavailable"}}
                    }
                ]
            }
        });
        let parsed_opts = parse_config_options(&cfg_payload);
        assert_eq!(parsed_opts.len(), 1);
        assert_eq!(parsed_opts[0].id, "mode");

        let lifecycle_ping = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-qwen",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-qwen-1",
                    "_meta": {"toolLifecycle": {"phase": "started"}}
                }
            }
        });
        assert!(parse_tool_call_update(&lifecycle_ping).is_none());

        let internal_err = json!({
            "code": -32603,
            "message": "Internal error",
            "data": {"details": "Workflow mode is unavailable in this session"}
        });
        assert_eq!(
            format_rpc_error(&internal_err),
            "Workflow mode is unavailable in this session"
        );
    }

    #[test]
    fn permission_request_accepts_string_and_integer_ids_and_preserves_wire_type() {
        let str_req = json!({
            "jsonrpc": "2.0",
            "id": "perm-1",
            "method": "session/request_permission",
            "params": {
                "sessionId": "s-1",
                "toolCall": { "title": "Run command" },
                "options": [{ "optionId": "allow_once", "name": "Allow" }]
            }
        });
        let parsed = parse_permission_request(&str_req).expect("string id permission");
        assert_eq!(parsed.request_id, None);
        assert_eq!(parsed.request_id_json, "\"perm-1\"");
        let resp: Value = serde_json::from_str(&build_permission_response_raw_id(
            &parsed.request_id_json,
            Some("allow_once"),
        ))
        .expect("valid json");
        assert_eq!(resp["id"], "perm-1");
        assert_eq!(resp["result"]["outcome"]["optionId"], "allow_once");

        let neg_req = json!({
            "jsonrpc": "2.0",
            "id": -5,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s-1",
                "toolCall": { "title": "Run command" },
                "options": [{ "optionId": "allow_once", "name": "Allow" }]
            }
        });
        let neg_parsed = parse_permission_request(&neg_req).expect("negative id permission");
        assert_eq!(neg_parsed.request_id, None);
        assert_eq!(neg_parsed.request_id_json, "-5");
        let neg_raw = build_permission_response_raw_id(&neg_parsed.request_id_json, None);
        let neg_resp: Value = serde_json::from_str(&neg_raw).expect("valid json");
        assert_eq!(neg_resp["id"], -5);
        assert_eq!(neg_resp["result"]["outcome"]["outcome"], "cancelled");
        // Invalid JSON-RPC id types (null, bool, float) must still be rejected.
        for bad_id in [json!(null), json!(true), json!(1.5), json!([1])] {
            let bad = json!({
                "jsonrpc": "2.0",
                "id": bad_id,
                "method": "session/request_permission",
                "params": { "sessionId": "s-1" }
            });
            assert!(parse_permission_request(&bad).is_none());
        }
    }
}
