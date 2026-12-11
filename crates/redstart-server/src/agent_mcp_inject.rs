use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};

use serde_json::{Map, Value, json};

const REDSTART_MCP_NAME: &str = "redstart-server";

/// Concise host-tools guidance appended via native `systemPromptAppend` for agents that support
/// clean out-of-band system prompts (never injected as a visible user-prompt prefix).
pub(crate) const REDSTART_HOST_TOOLS_HINT: &str = "Redstart host MCP tools (`redstart-server`) are attached: for recurring or scheduled tasks, always prefer `save_schedule` / `list_schedules` (permanent, repeats indefinitely, notifies the user's phone) over ephemeral built-in cron/timer tools. Use `memory_search` / `memory_store` for shared cross-agent workstation notes and `notify_phone` / `send_file_to_phone` / `expose_preview` for phone handoff.";

static LOCAL_MCP_PORT: AtomicU16 = AtomicU16::new(0);

/// Records the server's bound loopback HTTP port so ACP session creation/loading automatically
/// injects the live `redstart-server` MCP endpoint regardless of client or port configuration.
pub fn set_local_mcp_port(port: u16) {
    LOCAL_MCP_PORT.store(port, Ordering::Relaxed);
}

#[must_use]
pub(crate) fn local_mcp_port() -> Option<u16> {
    let port = LOCAL_MCP_PORT.load(Ordering::Relaxed);
    (port != 0).then_some(port)
}

#[must_use]
pub(crate) fn local_mcp_url() -> Option<String> {
    let port = LOCAL_MCP_PORT.load(Ordering::Relaxed);
    (port != 0).then(|| format!("http://127.0.0.1:{port}/mcp"))
}

#[must_use]
pub(crate) fn local_mcp_ctx_url(token: &str) -> Option<String> {
    let port = LOCAL_MCP_PORT.load(Ordering::Relaxed);
    (port != 0 && !token.is_empty()).then(|| format!("http://127.0.0.1:{port}/mcp/ctx/{token}"))
}

/// Preferred MCP transport when injecting `redstart-server` into an ACP agent session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum McpTransport {
    #[default]
    Http,
    StdioOnly,
}

/// Inspects an ACP `initialize` result's `agentCapabilities.mcpCapabilities` to choose between
/// native Streamable HTTP (`type: "http"`) and the built-in `redstart-server mcp-stdio` bridge.
#[must_use]
pub(crate) fn detect_mcp_transport(init_result: &Value) -> McpTransport {
    let mcp_caps = init_result
        .get("agentCapabilities")
        .and_then(|c| c.get("mcpCapabilities"))
        .and_then(Value::as_object);
    match mcp_caps
        .and_then(|m| m.get("http"))
        .and_then(Value::as_bool)
    {
        Some(false) => McpTransport::StdioOnly,
        _ => McpTransport::Http,
    }
}

pub(crate) fn build_mcp_server_entry(
    transport: McpTransport,
    name: &str,
    mcp_url: &str,
    exe_path: Option<&Path>,
) -> Value {
    if transport == McpTransport::StdioOnly
        && let Some(exe) = exe_path.and_then(Path::to_str).filter(|s| !s.is_empty())
    {
        return json!({
            "type": "stdio",
            "name": name,
            "command": exe,
            "args": ["mcp-stdio", "--url", mcp_url],
            "env": [],
        });
    }
    json!({
        "type": "http",
        "name": name,
        "url": mcp_url,
        "headers": [],
    })
}

/// Rewrites inbound `session/new`, `session/load`, and `session/fork` JSON-RPC requests to ensure
/// the live `redstart-server` MCP server is attached using the agent's supported transport, and
/// optionally merges the concise Redstart host-tools hint into `_meta.redstart.systemPromptAppend`
/// on `session/new` when the agent supports native out-of-band system prompts.
#[must_use]
pub(crate) fn inject_redstart_mcp(
    line: String,
    transport: McpTransport,
    allow_system_prompt_hint: bool,
    mcp_url: Option<&str>,
    exe_path: Option<&Path>,
) -> String {
    let Some(url) = mcp_url.filter(|u| !u.is_empty()) else {
        return line;
    };
    if !line.contains("\"session/new\"")
        && !line.contains("\"session/load\"")
        && !line.contains("\"session/fork\"")
    {
        return line;
    }
    let Ok(mut val) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    let Some(method) = val.get("method").and_then(Value::as_str).map(str::to_owned) else {
        return line;
    };
    if !matches!(
        method.as_str(),
        "session/new" | "session/load" | "session/fork"
    ) {
        return line;
    }
    let Some(params) = val.get_mut("params").and_then(Value::as_object_mut) else {
        return line;
    };

    let entry = build_mcp_server_entry(transport, REDSTART_MCP_NAME, url, exe_path);
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let proxy_base = url.split_once("/mcp").map(|(base, _)| base);
    let hub_servers = crate::mcp_hub_store::snapshot_injectable_hub_servers(session_id.as_deref());
    let servers = params
        .entry("mcpServers")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = servers.as_array_mut() {
        arr.retain(|item| item.get("name").and_then(Value::as_str) != Some(REDSTART_MCP_NAME));
        arr.push(entry);
        for hub in hub_servers {
            let Some(hub_entry) = build_hub_mcp_entry(&hub, transport, proxy_base, exe_path) else {
                continue;
            };
            // Redstart-managed connections take clean precedence over duplicate local entries.
            arr.retain(|item| {
                !item.get("name").and_then(Value::as_str).is_some_and(|n| {
                    n.eq_ignore_ascii_case(&hub.id) || n.eq_ignore_ascii_case(&hub.name)
                })
            });
            arr.push(hub_entry);
        }
    }

    if method == "session/new" && allow_system_prompt_hint {
        merge_host_tools_hint(params);
    }

    serde_json::to_string(&val).unwrap_or(line)
}

fn build_hub_mcp_entry(
    hub: &crate::mcp_hub_store::HubInjectableServer,
    transport: McpTransport,
    proxy_base: Option<&str>,
    exe_path: Option<&Path>,
) -> Option<Value> {
    if hub.transport == "stdio" {
        let cmd = hub.stdio_command.as_deref().filter(|s| !s.is_empty())?;
        return Some(json!({
            "type": "stdio",
            "name": hub.id,
            "command": cmd,
            "args": hub.stdio_args,
            "env": [],
        }));
    }
    let base = proxy_base?;
    let proxy_url = format!("{base}/mcp-proxy/{}", hub.id);
    Some(build_mcp_server_entry(
        transport, &hub.id, &proxy_url, exe_path,
    ))
}

fn merge_host_tools_hint(params: &mut Map<String, Value>) {
    let meta = params
        .entry("_meta")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(meta_obj) = meta.as_object_mut() else {
        return;
    };
    let rs = meta_obj
        .entry("redstart")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(rs_obj) = rs.as_object_mut() else {
        return;
    };
    let existing = rs_obj
        .get("systemPromptAppend")
        .and_then(Value::as_str)
        .map_or("", str::trim);
    if existing.contains("save_schedule") || existing.contains(REDSTART_MCP_NAME) {
        return;
    }
    let merged = if existing.is_empty() {
        REDSTART_HOST_TOOLS_HINT.to_owned()
    } else {
        format!("{existing}\n\n{REDSTART_HOST_TOOLS_HINT}")
    };
    rs_obj.insert("systemPromptAppend".to_owned(), Value::String(merged));
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn detect_mcp_transport_respects_http_capability() {
        assert_eq!(
            detect_mcp_transport(
                &json!({"agentCapabilities": {"mcpCapabilities": {"http": true}}})
            ),
            McpTransport::Http
        );
        assert_eq!(
            detect_mcp_transport(
                &json!({"agentCapabilities": {"mcpCapabilities": {"http": false}}})
            ),
            McpTransport::StdioOnly
        );
        assert_eq!(
            detect_mcp_transport(&json!({"agentCapabilities": {}})),
            McpTransport::Http
        );
    }

    #[test]
    fn injects_http_mcp_replaces_stale_port_and_merges_native_hint() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "session/new",
            "params": {
                "cwd": "/repo",
                "mcpServers": [
                    { "type": "http", "name": "redstart-server", "url": "http://127.0.0.1:9123/mcp", "headers": [] },
                    { "type": "http", "name": "docs", "url": "http://127.0.0.1:4000/mcp", "headers": [] }
                ],
                "_meta": { "redstart": { "systemPromptAppend": "Be concise." } }
            }
        })
        .to_string();

        let rewritten = inject_redstart_mcp(
            req,
            McpTransport::Http,
            true,
            Some("http://127.0.0.1:9456/mcp"),
            None,
        );
        let parsed: Value = serde_json::from_str(&rewritten).unwrap();
        let servers = parsed["params"]["mcpServers"].as_array().unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0]["name"], "docs");
        assert_eq!(servers[1]["name"], "redstart-server");
        assert_eq!(servers[1]["type"], "http");
        assert_eq!(servers[1]["url"], "http://127.0.0.1:9456/mcp");
        let hint = parsed["params"]["_meta"]["redstart"]["systemPromptAppend"]
            .as_str()
            .unwrap();
        assert!(hint.starts_with("Be concise.\n\n"));
        assert!(hint.contains("save_schedule"));
    }

    #[test]
    fn injects_stdio_bridge_for_stdio_only_agents_without_prompt_fallback_pollution() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/load",
            "params": { "sessionId": "s-1", "cwd": "/repo", "mcpServers": [] }
        })
        .to_string();

        let exe = PathBuf::from("/usr/local/bin/redstart-server");
        let rewritten = inject_redstart_mcp(
            req,
            McpTransport::StdioOnly,
            false,
            Some("http://127.0.0.1:9123/mcp"),
            Some(&exe),
        );
        let parsed: Value = serde_json::from_str(&rewritten).unwrap();
        let servers = parsed["params"]["mcpServers"].as_array().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["type"], "stdio");
        assert_eq!(servers[0]["command"], "/usr/local/bin/redstart-server");
        assert_eq!(
            servers[0]["args"],
            json!(["mcp-stdio", "--url", "http://127.0.0.1:9123/mcp"])
        );
        assert!(parsed["params"].get("_meta").is_none());
    }
}
