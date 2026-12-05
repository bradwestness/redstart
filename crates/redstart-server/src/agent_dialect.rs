use serde_json::{Value, json};
use tracing::debug;

const OVERSIZED_COMMANDS_UPDATE_BYTES: usize = 32 * 1024;

/// Canonicalizes `params.cwd` for session lifecycle RPCs (`session/new`, `session/load`,
/// `session/resume`, `session/fork`, `session/list`) when the path exists on disk.
///
/// Resolves relative paths like `"."` (required by strict absolute-path agents such as
/// `claude-agent-acp`, `codex-acp`, and `opencode`) and resolves Unix symlink-aliased homes
/// (e.g. `/home/user/...` vs `/var/home/user/...` on ostree Linux or `/var` vs `/private/var`
/// on macOS) so per-`cwd` agent session stores like `qwen` and `gemini` never split.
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

fn resolve_abs_cwd(raw_cwd: &str) -> Option<String> {
    #[cfg(unix)]
    {
        let canon = std::fs::canonicalize(raw_cwd).ok()?;
        canon.to_str().map(str::to_owned)
    }
    #[cfg(not(unix))]
    {
        let path = std::path::Path::new(raw_cwd);
        if path.is_absolute() {
            return None;
        }
        let abs = std::env::current_dir().ok()?.join(path);
        abs.to_str().map(str::to_owned)
    }
}

/// Replies immediately with JSON-RPC `-32601` (`Method not found`) to unsupported agent-initiated
/// JSON-RPC requests (frames carrying both `"method"` and a non-null `"id"` other than
/// `session/request_permission` and `terminal/*`, such as Qwen's `craft/drainMidTurnQueue`).
///
/// Prevents ACP subprocesses from stalling for multi-second RPC timeouts between tool batches.
#[must_use]
pub(crate) fn try_handle_unsupported_agent_request(line: &str) -> Option<String> {
    if !line.contains("\"method\"") || !line.contains("\"id\"") {
        return None;
    }
    let value = serde_json::from_str::<Value>(line).ok()?;
    let method = value.get("method").and_then(Value::as_str)?;
    let id = value.get("id")?;
    if !matches!(id, Value::Number(_) | Value::String(_)) {
        return None;
    }
    if method == "$/ping" {
        return serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }))
        .ok();
    }
    let is_unsupported_client_surface = method.starts_with("craft/")
        || method.starts_with("qwen/control/")
        || method.starts_with("fs/")
        || method.starts_with("elicitation/")
        || method == "session/create_elicitation"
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
        "error": {
            "code": -32601,
            "message": format!("Method not found: {method}")
        }
    }))
    .ok()
}

/// Strips oversized `_meta.availableSkillDetails` payloads (600+ KB of bundled skill markdown
/// emitted by `qwen --acp` on every session open) from `available_commands_update` frames while
/// preserving every command entry and skill name.
#[must_use]
pub(crate) fn compact_oversized_commands_update(line: String) -> String {
    if line.len() <= OVERSIZED_COMMANDS_UPDATE_BYTES
        || !line.contains("\"available_commands_update\"")
        || !line.contains("\"availableSkillDetails\"")
    {
        return line;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    if let Some(meta) = value
        .get_mut("params")
        .and_then(|p| p.get_mut("update"))
        .and_then(|u| u.get_mut("_meta"))
        .and_then(Value::as_object_mut)
        && meta.remove("availableSkillDetails").is_some()
        && let Ok(compacted) = serde_json::to_string(&value)
    {
        debug!(
            before_bytes = line.len(),
            after_bytes = compacted.len(),
            "Compacted oversized available_commands_update payload"
        );
        return compacted;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_qwen_drain_mid_turn_queue_with_method_not_found() {
        let req = r#"{"jsonrpc":"2.0","id":0,"method":"craft/drainMidTurnQueue","params":{"sessionId":"s-1"}}"#;
        let reply = try_handle_unsupported_agent_request(req).expect("should reply -32601");
        let parsed: Value = serde_json::from_str(&reply).expect("valid json");
        assert_eq!(parsed["id"], 0);
        assert_eq!(parsed["error"]["code"], -32601);

        // Vendor `_`-prefixed reverse requests (e.g. Goose) and unadvertised elicitation also reply -32601.
        let goose_req =
            r#"{"jsonrpc":"2.0","id":7,"method":"_goose/unstable/recipe_params","params":{}}"#;
        let goose_reply =
            try_handle_unsupported_agent_request(goose_req).expect("goose ext should reply -32601");
        assert!(goose_reply.contains("-32601"));
        let elicit_req =
            r#"{"jsonrpc":"2.0","id":8,"method":"session/create_elicitation","params":{}}"#;
        assert!(try_handle_unsupported_agent_request(elicit_req).is_some());

        // Allowed client-handled / terminal-handled requests must NOT be intercepted.
        let perm = r#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{}}"#;
        assert!(try_handle_unsupported_agent_request(perm).is_none());
        let term = r#"{"jsonrpc":"2.0","id":2,"method":"terminal/create","params":{}}"#;
        assert!(try_handle_unsupported_agent_request(term).is_none());
        // Notifications (no id) must NOT be intercepted.
        let notif = r#"{"jsonrpc":"2.0","method":"qwen/notify/session/mode-update","params":{}}"#;
        assert!(try_handle_unsupported_agent_request(notif).is_none());
    }

    #[test]
    fn compacts_oversized_available_commands_update_without_dropping_commands() {
        let huge_body = "x".repeat(40_000);
        let raw = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-qwen",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [{"name": "compact", "description": "Compact context"}],
                    "_meta": {
                        "availableSkills": ["review"],
                        "availableSkillDetails": [{"name": "review", "body": huge_body}]
                    }
                }
            }
        })
        .to_string();
        assert!(raw.len() > OVERSIZED_COMMANDS_UPDATE_BYTES);
        let compacted = compact_oversized_commands_update(raw);
        assert!(compacted.len() < 1024);
        let parsed: Value = serde_json::from_str(&compacted).expect("valid json");
        assert_eq!(
            parsed["params"]["update"]["availableCommands"][0]["name"],
            "compact"
        );
        assert_eq!(
            parsed["params"]["update"]["_meta"]["availableSkills"][0],
            "review"
        );
        assert!(
            parsed["params"]["update"]["_meta"]
                .get("availableSkillDetails")
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn canonicalizes_symlink_cwd_on_session_lifecycle_rpcs() {
        let root = std::env::temp_dir().join(format!("redstart-canon-test-{}", std::process::id()));
        let real_dir = root.join("real");
        let link_dir = root.join("link");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&real_dir).expect("mkdir");
        std::os::unix::fs::symlink(&real_dir, &link_dir).expect("symlink");

        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "session/list",
            "params": { "cwd": link_dir.to_string_lossy() }
        })
        .to_string();
        let rewritten = canonicalize_session_cwd(req);
        let parsed: Value = serde_json::from_str(&rewritten).expect("valid json");
        let expected = std::fs::canonicalize(&real_dir)
            .expect("canonical")
            .to_string_lossy()
            .into_owned();
        assert_eq!(parsed["params"]["cwd"], expected);

        let _ = std::fs::remove_dir_all(&root);
    }
}
