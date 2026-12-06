use serde_json::{Map, Value, json};
use tracing::debug;

use crate::agent_dialect_config::normalize_config_options_in_container;
use crate::agent_frame_security::{
    MethodSanitizeResult, canonicalize_jsonrpc_id, frame_has_json_escapes,
    is_reserved_host_session_update, sanitize_outbound_method, strip_untrusted_redstart_meta_map,
};

pub const CANONICAL_ACP_V1: u32 = 1;
pub const SUPPORTED_CANONICAL_VERSIONS: &[u32] = &[CANONICAL_ACP_V1];
const OVERSIZED_COMMANDS_UPDATE_BYTES: usize = 32 * 1024;

/// Result of stateless canonical ACP v1 normalization on an outbound agent frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutboundAction {
    Forward(String),
    Drop,
}

/// Extracts client-advertised canonical Redstart ACP versions from an `initialize` request.
#[must_use]
pub(crate) fn extract_client_canonical_versions(line: &str) -> Vec<u32> {
    if !line.contains("supportedCanonicalVersions") {
        return vec![CANONICAL_ACP_V1];
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return vec![CANONICAL_ACP_V1];
    };
    let versions: Vec<u32> = val
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("redstart"))
        .and_then(|r| r.get("supportedCanonicalVersions"))
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_u64)
                .filter_map(|v| u32::try_from(v).ok())
                .collect()
        });
    if versions.is_empty() {
        vec![CANONICAL_ACP_V1]
    } else {
        versions
    }
}

/// Picks the highest canonical version mutually supported by client and host.
#[must_use]
pub(crate) fn negotiate_canonical_version(client_supported: &[u32]) -> u32 {
    SUPPORTED_CANONICAL_VERSIONS
        .iter()
        .copied()
        .filter(|v| client_supported.contains(v))
        .max()
        .unwrap_or(CANONICAL_ACP_V1)
}

/// Stamps `result._meta.redstart` on an `initialize` response with the negotiated canonical
/// version so clients can confirm host-normalized ACP and upgrade cleanly when v2 reaches GA.
pub(crate) fn stamp_canonical_init_meta(result: &mut Value, negotiated_version: u32) {
    let Some(obj) = result.as_object_mut() else {
        return;
    };
    let meta = obj
        .entry("_meta".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !meta.is_object() {
        *meta = Value::Object(Map::new());
    }
    if let Some(meta_obj) = meta.as_object_mut() {
        let rs = meta_obj
            .entry("redstart".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !rs.is_object() {
            *rs = Value::Object(Map::new());
        }
        if let Some(rs_obj) = rs.as_object_mut() {
            rs_obj.insert(
                "canonicalVersion".to_owned(),
                Value::from(negotiated_version),
            );
            rs_obj.insert(
                "supportedCanonicalVersions".to_owned(),
                json!(SUPPORTED_CANONICAL_VERSIONS),
            );
            rs_obj.insert("normalized".to_owned(), Value::Bool(true));
            redstart_protocol::stamp_server_handshake_meta(
                rs_obj,
                crate::SERVER_VERSION,
                std::env::consts::OS,
            );
            rs_obj.insert(
                "capabilities".to_owned(),
                json!(crate::self_update_guard::advertised_server_capabilities()),
            );
        }
    }
}

/// Canonicalizes `params.cwd` for session lifecycle RPCs (`session/new`, `session/load`,
/// `session/resume`, `session/fork`, `session/list`) when the path exists on disk.
#[must_use]
pub(crate) fn canonicalize_session_cwd(line: String) -> String {
    if !line.contains("\"cwd\"") {
        return line;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    let is_session_rpc = matches!(
        value.get("method").and_then(Value::as_str),
        Some("session/new" | "session/load" | "session/resume" | "session/fork" | "session/list")
    );
    if !is_session_rpc {
        return line;
    }
    let Some(raw_cwd) = value
        .get("params")
        .and_then(|p| p.get("cwd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    else {
        return line;
    };
    let Some(canon_str) = resolve_abs_cwd(&raw_cwd) else {
        return line;
    };
    if canon_str == raw_cwd {
        return line;
    }
    if let Some(params) = value.get_mut("params").and_then(Value::as_object_mut) {
        params.insert("cwd".to_owned(), Value::String(canon_str));
        if let Ok(rewritten) = serde_json::to_string(&value) {
            return rewritten;
        }
    }
    line
}

pub(crate) fn resolve_abs_cwd(raw_cwd: &str) -> Option<String> {
    #[cfg(unix)]
    {
        let canon = std::fs::canonicalize(raw_cwd).ok()?;
        canon.to_str().map(str::to_owned)
    }
    #[cfg(not(unix))]
    {
        let path = std::path::Path::new(raw_cwd);
        if path.is_absolute() {
            return Some(raw_cwd.to_owned());
        }
        let abs = std::env::current_dir().ok()?.join(path);
        abs.to_str().map(str::to_owned)
    }
}

/// Replies immediately with JSON-RPC `-32601` (`Method not found`) to unsupported agent-initiated
/// JSON-RPC requests (`craft/*`, `qwen/control/*`, `fs/*`, `_vendor/*`).
/// Also auto-declines `elicitation/create` (`mode: "url"`) requests carrying an unsafe URL.
#[must_use]
pub(crate) fn try_handle_unsupported_agent_request(line: &str) -> Option<String> {
    if !frame_has_json_escapes(line) && (!line.contains("\"method\"") || !line.contains("\"id\"")) {
        return None;
    }
    let value = serde_json::from_str::<Value>(line).ok()?;
    let method = value.get("method").and_then(Value::as_str)?;
    let id = value.get("id")?;
    if !matches!(id, Value::Number(_) | Value::String(_)) {
        return None;
    }
    if method == "$/ping" {
        return serde_json::to_string(&json!({ "jsonrpc": "2.0", "id": id, "result": {} })).ok();
    }
    if let Some(decline) =
        crate::agent_elicitation::try_reject_unsafe_url_elicitation(&value, method, id)
    {
        return Some(decline);
    }
    let is_unsupported_client_surface = method.starts_with("craft/")
        || method.starts_with("qwen/control/")
        || method.starts_with("fs/")
        || method.starts_with('_');
    if !is_unsupported_client_surface {
        return None;
    }
    debug!(
        method,
        ?id,
        "Replying -32601 to unsupported agent->client request"
    );
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32601, "message": format!("Method not found: {method}") }
    }))
    .ok()
}

/// Normalizes outbound ACP stdout frames into canonical ACP v1 before replay buffering,
/// SQLite indexing, and WebSocket fan-out. Fails closed by dropping any frame that is not
/// a strict JSON object accepted by `serde_json` (closing JS `JSON.parse` differentials).
#[must_use]
pub(crate) fn normalize_outbound_frame(line: String) -> OutboundAction {
    let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
        debug!("Dropping outbound ACP frame that failed strict JSON parsing");
        return OutboundAction::Drop;
    };
    if !value.is_object() {
        debug!("Dropping non-object outbound ACP JSON frame");
        return OutboundAction::Drop;
    }

    let mut modified = match sanitize_outbound_method(&mut value) {
        MethodSanitizeResult::Drop => return OutboundAction::Drop,
        MethodSanitizeResult::Modified => true,
        MethodSanitizeResult::Unchanged => frame_has_json_escapes(&line),
    };

    if value.get("method").and_then(Value::as_str) == Some("session/update") {
        return normalize_session_update_frame(line, &mut value, modified);
    }
    modified |= canonicalize_jsonrpc_id(&mut value);
    if let Some(params_obj) = value.get_mut("params").and_then(Value::as_object_mut) {
        modified |= strip_untrusted_redstart_meta_map(params_obj);
    }
    modified |= crate::agent_elicitation::normalize_elicitation_frame(&mut value);

    if let Some(err_obj) = value.get_mut("error").and_then(Value::as_object_mut) {
        modified |= normalize_rpc_error(err_obj);
    }
    if let Some(res_obj) = value.get_mut("result").and_then(Value::as_object_mut) {
        modified |= strip_untrusted_redstart_meta_map(res_obj);
        modified |= normalize_config_options_in_container(res_obj);
    }
    forward_maybe_rewritten(line, &value, modified)
}

fn normalize_session_update_frame(
    orig: String,
    value: &mut Value,
    mut modified: bool,
) -> OutboundAction {
    if let Some(params_obj) = value.get_mut("params").and_then(Value::as_object_mut) {
        modified |= strip_untrusted_redstart_meta_map(params_obj);
    }
    let Some(update) = value
        .get_mut("params")
        .and_then(|p| p.get_mut("update"))
        .and_then(Value::as_object_mut)
    else {
        return forward_maybe_rewritten(orig, value, modified);
    };
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if is_reserved_host_session_update(&kind) {
        return OutboundAction::Drop;
    }
    modified |= strip_untrusted_redstart_meta_map(update);

    match kind.as_str() {
        "agent_message_chunk" => {
            let text_empty = update
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .is_some_and(str::is_empty);
            let has_usage = update
                .get("_meta")
                .and_then(|m| m.get("usage"))
                .is_some_and(|u| !u.is_null());
            if text_empty && !has_usage {
                return OutboundAction::Drop;
            }
        }
        "tool_call" | "tool_call_update" => {
            modified |= normalize_tool_update_fields(update);
            if kind == "tool_call_update" && is_metadata_only_tool_update(update) {
                return OutboundAction::Drop;
            }
            modified |= crate::tool_classify::enrich_tool_update_meta(update);
        }
        "available_commands_update" => {
            if orig.len() > OVERSIZED_COMMANDS_UPDATE_BYTES
                && let Some(meta) = update.get_mut("_meta").and_then(Value::as_object_mut)
                && meta.remove("availableSkillDetails").is_some()
            {
                modified = true;
                debug!(
                    before_bytes = orig.len(),
                    "Compacted oversized available_commands_update payload"
                );
            }
        }
        "config_option_update" => {
            modified |= normalize_config_options_in_container(update);
        }
        _ => {}
    }
    forward_maybe_rewritten(orig, value, modified)
}

fn forward_maybe_rewritten(orig: String, value: &Value, modified: bool) -> OutboundAction {
    if modified && let Ok(rewritten) = serde_json::to_string(value) {
        return OutboundAction::Forward(rewritten);
    }
    OutboundAction::Forward(orig)
}

fn normalize_tool_update_fields(update: &mut Map<String, Value>) -> bool {
    let mut modified = false;
    if update
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        update.remove("content");
        modified = true;
    } else if let Some(arr) = update.get_mut("content").and_then(Value::as_array_mut) {
        for item in arr.iter_mut() {
            if let Some(obj) = item.as_object_mut()
                && obj.get("type").and_then(Value::as_str) == Some("diff")
                && obj.get("oldText").is_some_and(Value::is_null)
            {
                obj.insert("oldText".to_owned(), Value::String(String::new()));
                modified = true;
            }
        }
    }
    for key in ["rawInput", "rawOutput"] {
        let is_empty = match update.get(key) {
            Some(Value::Object(m)) => m.is_empty(),
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        };
        if is_empty {
            update.remove(key);
            modified = true;
        }
    }
    modified
}

fn is_metadata_only_tool_update(update: &Map<String, Value>) -> bool {
    let has_title = update
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_kind = update
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_status = update
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_payload = update.contains_key("content")
        || update.contains_key("rawOutput")
        || update.contains_key("rawInput");
    !has_title && !has_kind && !has_status && !has_payload
}

fn normalize_rpc_error(err: &mut Map<String, Value>) -> bool {
    let details = err
        .get("data")
        .and_then(|d| {
            d.as_str()
                .or_else(|| d.get("details").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(detail) = details else {
        return false;
    };
    let msg = err
        .get("message")
        .and_then(Value::as_str)
        .map_or("", str::trim);
    if msg.is_empty()
        || msg.eq_ignore_ascii_case("internal error")
        || msg.eq_ignore_ascii_case("server error")
        || msg.eq_ignore_ascii_case("invalid params")
    {
        err.insert("message".to_owned(), Value::String(detail));
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_canonical_version_and_stamps_init_meta() {
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"_meta":{"redstart":{"supportedCanonicalVersions":[1,2]}}}}"#;
        let versions = extract_client_canonical_versions(req);
        assert_eq!(versions, vec![1, 2]);
        let negotiated = negotiate_canonical_version(&versions);
        assert_eq!(negotiated, 1);

        let mut res = json!({ "protocolVersion": 1, "agentInfo": { "name": "qwen-code" } });
        stamp_canonical_init_meta(&mut res, negotiated);
        assert_eq!(res["_meta"]["redstart"]["canonicalVersion"], 1);
        assert_eq!(res["_meta"]["redstart"]["normalized"], true);
    }

    #[test]
    fn normalizes_outbound_noise_config_options_diffs_and_errors() {
        // Empty lifecycle chunk dropped; usage chunk kept.
        let empty_chunk = json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": ""}, "_meta": {"executionLifecycle": {"phase": "started"}}}}
        })
        .to_string();
        assert_eq!(normalize_outbound_frame(empty_chunk), OutboundAction::Drop);

        // Metadata-only tool_call_update dropped.
        let life_tool = json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc1", "_meta": {"toolLifecycle": {"phase": "started"}}}}
        })
        .to_string();
        assert_eq!(normalize_outbound_frame(life_tool), OutboundAction::Drop);

        // Tool diff oldText: null -> "" and empty rawInput stripped.
        let diff_tool = json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc1", "status": "completed", "rawInput": {}, "content": [{"type": "diff", "path": "a.rs", "oldText": null, "newText": "hi"}]}}
        })
        .to_string();
        let OutboundAction::Forward(norm_diff) = normalize_outbound_frame(diff_tool) else {
            panic!("expected forward");
        };
        let v: Value = serde_json::from_str(&norm_diff).expect("json");
        assert_eq!(v["params"]["update"]["content"][0]["oldText"], "");
        assert!(v["params"]["update"].get("rawInput").is_none());

        // Legacy Gemini modes/models synthesized into canonical configOptions.
        let gemini_new = json!({
            "jsonrpc": "2.0", "id": 2,
            "result": {
                "sessionId": "g-1",
                "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}]},
                "models": {"currentModelId": "gemini-2.5-pro", "availableModels": [{"modelId": "gemini-2.5-pro", "name": "Pro"}]}
            }
        })
        .to_string();
        let OutboundAction::Forward(norm_gem) = normalize_outbound_frame(gemini_new) else {
            panic!("expected forward");
        };
        let gv: Value = serde_json::from_str(&norm_gem).expect("json");
        assert_eq!(gv["result"]["configOptions"].as_array().unwrap().len(), 2);

        // Goose bare-string error.data promoted to error.message.
        let goose_err = json!({
            "jsonrpc": "2.0", "id": 3,
            "error": {"code": -32603, "message": "Internal error", "data": "Provider unavailable"}
        })
        .to_string();
        let OutboundAction::Forward(norm_err) = normalize_outbound_frame(goose_err) else {
            panic!("expected forward");
        };
        let ev: Value = serde_json::from_str(&norm_err).expect("json");
        assert_eq!(ev["error"]["message"], "Provider unavailable");
    }

    #[test]
    fn rejects_unsupported_vendor_agent_requests_with_method_not_found() {
        for req in [
            r#"{"jsonrpc":"2.0","id":0,"method":"craft/drainMidTurnQueue","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"_goose/unstable/recipe_params","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"fs/read_text_file","params":{}}"#,
        ] {
            let reply = try_handle_unsupported_agent_request(req).expect("should reject");
            assert!(reply.contains("-32601"));
        }
        assert!(
            try_handle_unsupported_agent_request(
                r#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{}}"#
            )
            .is_none()
        );
        assert!(
            try_handle_unsupported_agent_request(
                r#"{"jsonrpc":"2.0","id":2,"method":"elicitation/create","params":{}}"#
            )
            .is_none()
        );
    }
}
