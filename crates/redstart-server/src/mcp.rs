use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::sync::broadcast;
use tracing::info;

use crate::workspace::{collect_host_stats, git_file_diff, git_status_summary};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Handles a single JSON-RPC 2.0 MCP Streamable HTTP request (`POST /mcp`).
///
/// Returns `None` for notifications (no `id`) or `Some(response)` for requests.
pub async fn handle_mcp_request(
    payload: &Value,
    default_cwd: &Path,
    running_agents: Vec<String>,
    phone_action_tx: &broadcast::Sender<String>,
) -> Option<Value> {
    let id = payload.get("id")?.clone();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = payload.get("params").cloned().unwrap_or(Value::Null);

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "redstart-server",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": tool_definitions()
            }
        }),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(name, &args, default_cwd, running_agents, phone_action_tx).await {
                Ok(text) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }
                }),
                Err(msg) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": msg }],
                        "isError": true
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
            }
        }),
    };

    Some(response)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "host_stats",
            "description": "Returns live workstation telemetry (CPU cores, load avg, RAM, disk, GPU temp/VRAM, uptime, and running ACP agents).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional directory path to check disk usage for." }
                }
            }
        },
        {
            "name": "git_summary",
            "description": "Returns the current git branch, ahead/behind counts, and changed files with +N/-M line counts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional repository directory path." }
                }
            }
        },
        {
            "name": "git_diff",
            "description": "Returns the unified git diff for a specific file inside the repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional repository directory path." },
                    "path": { "type": "string", "description": "Relative file path inside the repository." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "notify_phone",
            "description": "Sends a high-priority notification to the user's connected Redstart Android phone (e.g., when a long build or deploy finishes).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short notification title." },
                    "body": { "type": "string", "description": "Notification message body." }
                },
                "required": ["title", "body"]
            }
        },
        {
            "name": "open_url_on_phone",
            "description": "Opens an HTTP/HTTPS URL on the user's connected Redstart Android phone (e.g., a local preview or dashboard).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP or HTTPS URL to open on the phone." },
                    "label": { "type": "string", "description": "Optional short description of the URL." }
                },
                "required": ["url"]
            }
        }
    ])
}

async fn call_tool(
    name: &str,
    args: &Value,
    default_cwd: &Path,
    running_agents: Vec<String>,
    phone_action_tx: &broadcast::Sender<String>,
) -> Result<String, String> {
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| default_cwd.to_path_buf(), PathBuf::from);

    match name {
        "host_stats" => {
            let stats = collect_host_stats(&cwd, running_agents).await;
            serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())
        }
        "git_summary" => {
            let status = git_status_summary(&cwd).await;
            serde_json::to_string_pretty(&status).map_err(|e| e.to_string())
        }
        "git_diff" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `path` argument".to_owned())?;
            let diff = git_file_diff(&cwd, path).await?;
            Ok(diff.diff)
        }
        "notify_phone" => {
            let title = truncate_mcp_text(
                args.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Redstart"),
                200,
            );
            let body =
                truncate_mcp_text(args.get("body").and_then(Value::as_str).unwrap_or(""), 2000);
            let frame = json!({
                "jsonrpc": "2.0",
                "method": "redstart/phone_action",
                "params": {
                    "action": "notify",
                    "title": title,
                    "body": body
                }
            })
            .to_string();
            let receivers = phone_action_tx.send(frame).unwrap_or(0);
            info!(title = %title, receivers, "Dispatched MCP notify_phone action");
            Ok(format!(
                "Notification dispatched to {receivers} connected phone client(s)."
            ))
        }
        "open_url_on_phone" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| is_valid_http_url(u))
                .ok_or_else(|| {
                    "url must be a valid http:// or https:// URL (<= 2048 chars, no control characters)"
                        .to_owned()
                })?;
            let label = truncate_mcp_text(
                args.get("label").and_then(Value::as_str).unwrap_or(url),
                200,
            );
            let frame = json!({
                "jsonrpc": "2.0",
                "method": "redstart/phone_action",
                "params": {
                    "action": "open_url",
                    "url": url,
                    "label": label
                }
            })
            .to_string();
            let receivers = phone_action_tx.send(frame).unwrap_or(0);
            info!(url, receivers, "Dispatched MCP open_url_on_phone action");
            Ok(format!(
                "Sent URL open request to {receivers} connected phone client(s)."
            ))
        }
        _ => Err(format!("unknown tool `{name}`")),
    }
}

fn is_valid_http_url(url: &str) -> bool {
    if url.len() > 2048 || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.starts_with('.')
}

fn truncate_mcp_text(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lists_tools_and_dispatches_phone_actions() {
        let (tx, mut rx) = broadcast::channel::<String>(8);
        let cwd = std::env::current_dir().expect("cwd");

        let list_resp = handle_mcp_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            &cwd,
            vec!["Antigravity".to_owned()],
            &tx,
        )
        .await
        .expect("list response");
        let tools = list_resp["result"]["tools"].as_array().expect("tools");
        assert!(tools.iter().any(|t| t["name"] == "host_stats"));
        assert!(tools.iter().any(|t| t["name"] == "notify_phone"));

        let call_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "notify_phone",
                    "arguments": { "title": "Build done", "body": "All tests green" }
                }
            }),
            &cwd,
            vec![],
            &tx,
        )
        .await
        .expect("call response");
        assert_eq!(call_resp["result"]["isError"], false);
        let pushed = rx.recv().await.expect("broadcast frame");
        assert!(pushed.contains("redstart/phone_action"));
        assert!(pushed.contains("Build done"));
    }
}
