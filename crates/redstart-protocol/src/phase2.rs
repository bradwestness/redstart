use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{McpServerSpec, SlashCommand};

/// Normalized session compaction event emitted via `session_compaction` / `_redstart_compaction_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionEvent {
    pub session_id: String,
    pub summary: String,
    pub freed_tokens: Option<u64>,
}

/// Builds a canonical ACP `session/compact` request.
#[must_use]
pub fn build_compact_session_request(id: u64, session_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/compact",
        "params": {
            "sessionId": session_id
        }
    })
    .to_string()
}

/// Builds a `session/new` request with optional `additionalDirectories`, `mcpServers`, and
/// canonical Redstart `system_prompt` append instructions (`params._meta.redstart.systemPromptAppend`).
#[must_use]
pub fn build_new_session_request_with_system_prompt(
    id: u64,
    cwd: &str,
    additional_directories: &[String],
    mcp_servers: &[McpServerSpec],
    system_prompt_append: Option<&str>,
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
        if !additional_directories.is_empty() {
            obj.insert(
                "additionalDirectories".to_owned(),
                json!(additional_directories),
            );
        }
        if let Some(prompt) = system_prompt_append
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "_meta".to_owned(),
                json!({
                    "redstart": {
                        "systemPromptAppend": prompt
                    }
                }),
            );
        }
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": params
    })
    .to_string()
}

/// Parses a canonical compaction update (`session_compaction`, `compaction`, or
/// `_redstart_compaction_update`) from a `session/update` notification.
#[must_use]
pub fn parse_compaction_update(notification: &Value) -> Option<CompactionEvent> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    let kind = update.get("sessionUpdate")?.as_str()?;
    if !matches!(
        kind,
        "session_compaction" | "compaction" | "_redstart_compaction_update"
    ) {
        return None;
    }
    let summary = update
        .get("summary")
        .or_else(|| update.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Context compacted")
        .to_owned();
    let freed_tokens = update
        .get("freedTokens")
        .or_else(|| update.get("tokensFreed"))
        .or_else(|| update.get("freed_tokens"))
        .and_then(Value::as_u64);
    Some(CompactionEvent {
        session_id,
        summary,
        freed_tokens,
    })
}

/// Extracts inline `availableCommands` from a `session/new`, `session/load`, or `session/resume`
/// JSON-RPC response (ACP v2 / Redstart `inline_commands` extension).
#[must_use]
pub fn parse_inline_available_commands(response: &Value) -> Vec<SlashCommand> {
    let Some(arr) = response
        .get("result")
        .and_then(|r| r.get("availableCommands"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    arr.iter()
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
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_compact_and_system_prompt_requests() {
        let compact: Value =
            serde_json::from_str(&build_compact_session_request(5, "s-1")).expect("json");
        assert_eq!(compact["method"], "session/compact");
        assert_eq!(compact["params"]["sessionId"], "s-1");

        let new_req: Value = serde_json::from_str(&build_new_session_request_with_system_prompt(
            6,
            "/repo",
            &[],
            &[],
            Some("Keep replies concise for voice."),
        ))
        .expect("json");
        assert_eq!(new_req["method"], "session/new");
        assert_eq!(
            new_req["params"]["_meta"]["redstart"]["systemPromptAppend"],
            "Keep replies concise for voice."
        );
    }

    #[test]
    fn parses_compaction_update_and_inline_commands() {
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-2",
                "update": {
                    "sessionUpdate": "_redstart_compaction_update",
                    "summary": "Context compacted",
                    "freedTokens": 12400
                }
            }
        });
        let ev = parse_compaction_update(&notif).expect("compaction");
        assert_eq!(ev.session_id, "s-2");
        assert_eq!(ev.freed_tokens, Some(12400));

        let resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "sessionId": "s-2",
                "availableCommands": [
                    { "name": "compact", "description": "Compact context" },
                    { "name": "/plan", "description": "Plan mode" }
                ]
            }
        });
        let cmds = parse_inline_available_commands(&resp);
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].name, "/compact");
        assert_eq!(cmds[1].name, "/plan");
    }
}
