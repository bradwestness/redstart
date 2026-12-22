use std::path::Path;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
use crate::fleet_store::{FleetPeerPublic, FleetPeerRecord, list_fleet_peers};
use crate::host_identity::current_host_identity;
use crate::mcp::McpContext;

/// Maximum fleet MCP forwarding hops permitted before rejecting as a loop.
pub const MAX_FLEET_MCP_HOP: u8 = 1;
const MAX_PEER_MCP_RESPONSE_BYTES: usize = 512 * 1024;
const DEFAULT_PEER_MCP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PEER_MCP_TIMEOUT_SECS: u64 = 620;

/// MCP tools that accept an optional `host` argument to forward execution to a trusted fleet peer.
const HOST_FORWARDABLE_TOOLS: &[&str] = &[
    "delegate_prompt",
    "host_stats",
    "homelab_services",
    "gpu_processes",
    "watch_threshold",
    "shared_blackboard",
    "homelab_op",
    "search_sessions",
    "read_session_history",
];

/// Tools whose schema is augmented with an optional `host` property when returned by `tools/list`.
const HOST_AUGMENTED_TOOLS: &[&str] = &[
    "host_stats",
    "homelab_services",
    "gpu_processes",
    "delegate_prompt",
    "search_sessions",
    "read_session_history",
];

pub use crate::fleet_sessions_types::parse_fleet_hop;

/// Returns `true` when an MCP JSON-RPC request requires access to `ServerDb`.
#[must_use]
pub fn mcp_request_needs_db(payload: &Value) -> bool {
    if payload.get("method").and_then(Value::as_str) != Some("tools/call") {
        return false;
    }
    let Some(params) = payload.get("params") else {
        return false;
    };
    let has_host_target = params
        .get("arguments")
        .and_then(|a| a.get("host"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_host_target {
        return true;
    }
    matches!(
        params.get("name").and_then(Value::as_str),
        Some(
            "list_schedules"
                | "save_schedule"
                | "delete_schedule"
                | "run_schedule"
                | "list_sessions"
                | "search_sessions"
                | "manage_session"
                | "read_session_history"
                | "delegate_prompt"
                | "memory_store"
                | "memory_search"
                | "list_fleet_hosts"
                | "transfer_workspace_file"
                | "watch_threshold"
                | "shared_blackboard"
                | "ask_council"
                | "wait_for_human"
                | "sleep_run"
                | "wait_for_event"
                | "teleport_worktree"
                | "run_matrix_verify"
                | "upsert_panel"
                | "remove_panel"
                | "list_panels"
                | "desktop_request_human_takeover"
        )
    )
}

/// Augments existing host/delegation tool schemas with the optional cross-host `host` argument.
pub fn attach_host_param_to_tools(tools: &mut [Value]) {
    let host_prop = json!({
        "type": "string",
        "description": "Optional trusted fleet peer ID, host_id, or name (from `list_fleet_hosts`) to execute this tool on a sibling tailnet host instead of locally."
    });
    for tool in tools {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !HOST_AUGMENTED_TOOLS.contains(&name) {
            continue;
        }
        if let Some(props) = tool
            .get_mut("inputSchema")
            .and_then(|s| s.get_mut("properties"))
            .and_then(Value::as_object_mut)
        {
            props.insert("host".to_owned(), host_prop.clone());
        }
    }
}

/// Fleet MCP, multi-agent team, and approval-gated homelab tool definitions.
#[must_use]
pub fn fleet_tool_definitions() -> Vec<Value> {
    let mut defs = fleet_core_tool_definitions();
    defs.extend(fleet_team_and_ops_tool_definitions());
    defs.extend(crate::fleet_matrix_types::teleport_and_matrix_tool_definitions());
    defs
}

fn fleet_core_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_fleet_hosts",
            "description": "Lists this host and all configured trusted fleet sibling hosts (IDs, names, Tailnet URLs, enabled status; tokens redacted) that can be targeted via the `host` parameter on fleet MCP tools.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "transfer_workspace_file",
            "description": "Transfers a regular workspace file (up to 16 MiB) directly peer-to-peer to a trusted fleet sibling host with SHA-256 verification and atomic placement.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "Target trusted fleet peer ID, host_id, or name (from `list_fleet_hosts`)." },
                    "source_path": { "type": "string", "description": "Path to the local file inside `source_cwd` (relative or contained absolute path)." },
                    "source_cwd": { "type": "string", "description": "Optional local workspace directory containing `source_path` (defaults to server default_cwd)." },
                    "dest_path": { "type": "string", "description": "Optional relative destination path inside the peer's workspace (defaults to the local relative path or filename)." },
                    "dest_cwd": { "type": "string", "description": "Optional existing destination directory on the target peer (defaults to the peer's current working directory)." },
                    "overwrite": { "type": "boolean", "description": "If true, replace an existing regular file at `dest_path` (default false)." }
                },
                "required": ["host", "source_path"]
            }
        }),
        json!({
            "name": "watch_threshold",
            "description": "Manages event-driven metric threshold watchers (`cpu_pct`, `mem_pct`, `disk_pct`, `gpu_temp_c`, `gpu_vram_pct`, `load_1m`) that alert your phone and/or trigger a background agent prompt when breached.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "description": "'create', 'list', 'delete', or 'check'." },
                    "host": { "type": "string", "description": "Optional trusted fleet peer to manage/run this watcher on remotely." },
                    "id": { "type": "string", "description": "Watcher ID (for 'delete' or single-watcher 'check')." },
                    "name": { "type": "string", "description": "Human-friendly watcher name (required for 'create')." },
                    "metric": { "type": "string", "description": "Metric to monitor: 'cpu_pct', 'mem_pct', 'disk_pct', 'gpu_temp_c', 'gpu_vram_pct', or 'load_1m'." },
                    "comparator": { "type": "string", "description": "Comparison operator: '>', '>=', '<', or '<=' (default '>=')." },
                    "threshold": { "type": "number", "description": "Numeric threshold value (required for 'create')." },
                    "cooldown_secs": { "type": "integer", "description": "Minimum seconds between repeated alerts (default 300, range 30..86400)." },
                    "notify_phone": { "type": "boolean", "description": "Send a phone notification when breached (default true)." },
                    "action_prompt": { "type": "string", "description": "Optional background agent prompt to dispatch when the threshold is breached." },
                    "agent_id": { "type": "string", "description": "Optional ACP agent ID to handle `action_prompt`." },
                    "cwd": { "type": "string", "description": "Optional working directory for `action_prompt` and disk metric checks." },
                    "trigger": { "type": "boolean", "description": "For 'check': if true, fire phone notification / action_prompt when breached (default false)." },
                    "force": { "type": "boolean", "description": "For 'check' with trigger=true: bypass cooldown check (default false)." }
                },
                "required": ["action"]
            }
        }),
    ]
}

fn fleet_team_and_ops_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "shared_blackboard",
            "description": "Fleet-capable shared key-value coordination blackboard for multi-agent teams with monotonic sequence numbers (`since_seq`) for incremental polling.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "description": "'post', 'read', 'delete', or 'list_boards'." },
                    "host": { "type": "string", "description": "Optional trusted fleet peer hosting the shared blackboard." },
                    "board": { "type": "string", "description": "Board name (default 'default'; alphanumeric plus . _ : / -)." },
                    "key": { "type": "string", "description": "Entry key (required for 'post' and 'delete')." },
                    "author": { "type": "string", "description": "Author label (e.g. 'claude', 'codex', 'planner')." },
                    "content": { "type": "string", "description": "Entry body (max 16 KiB; required for 'post')." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tags." },
                    "since_seq": { "type": "integer", "description": "For 'read': return only entries with seq > since_seq." },
                    "limit": { "type": "integer", "description": "For 'read': maximum entries to return (default 50, max 200)." }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "ask_council",
            "description": "Fans out a review or architecture prompt in parallel across multiple local and/or sibling-host ACP agents (agy, qwen, claude, codex, gemini, opencode, goose, omp) and returns structured per-agent replies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "Question, diff, or design prompt to send to each council member." },
                    "members": {
                        "type": "array",
                        "description": "Optional list of up to 6 council members (agent ID strings like 'claude' or objects { agent_id, host?, role? }). Defaults to up to 4 available local agents.",
                        "items": {}
                    },
                    "cwd": { "type": "string", "description": "Optional working directory for council sessions." },
                    "system_context": { "type": "string", "description": "Optional brief context prepended to each member's prompt." },
                    "timeout_secs": { "type": "integer", "description": "Per-member timeout in seconds (default 120, range 10..300)." },
                    "durable": { "type": "boolean", "description": "If true, fan out durable child runs tracked in SQLite and park the parent in `waiting_children` until all or `quorum` children settle." },
                    "isolate_worktree": { "type": "boolean", "description": "When durable=true, isolate each local council child in its own Git worktree." },
                    "quorum": { "type": "integer", "description": "When durable=true, wake parent once this many children succeed (or quorum becomes impossible); omit to wait for all." },
                    "blackboard_prefix": { "type": "string", "description": "When durable=true, shared_blackboard board/key prefix aggregated into the parent wake prompt." }
                },
                "required": ["prompt"]
            }
        }),
        json!({
            "name": "request_phone_input",
            "description": "Prompts the user on their connected Redstart Android phone or Web UI for a quick confirmation, text answer, camera photo, or ML Kit document scan, waiting until the user responds or times out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "description": "'confirm', 'text', 'photo', or 'document_scan'." },
                    "prompt": { "type": "string", "description": "Clear question or instruction shown to the user." },
                    "title": { "type": "string", "description": "Optional short dialog title." },
                    "options": { "type": "array", "items": { "type": "string" }, "description": "Optional quick-reply button labels (up to 6)." },
                    "timeout_secs": { "type": "integer", "description": "How long to wait for the user's response in seconds (default 120, range 1..300)." }
                },
                "required": ["kind", "prompt"]
            }
        }),
        json!({
            "name": "homelab_op",
            "description": "Executes a structured, human-approval-gated homelab operation (`restart_service`, `restart_container`, `run_backup`, or `deploy_build`). Always sends an explicit Approve/Deny request with the exact command preview to the user's phone/Web UI before running.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "description": "'restart_service', 'restart_container', 'run_backup', or 'deploy_build'." },
                    "target": { "type": "string", "description": "Systemd service unit, container name, or allowlisted script name under ~/.config/redstart/ops/{backup,deploy}/." },
                    "reason": { "type": "string", "description": "Human-readable reason displayed in the approval dialog." },
                    "scope": { "type": "string", "description": "For 'restart_service': 'user' (default) or 'system'." },
                    "runtime": { "type": "string", "description": "For 'restart_container': 'podman' or 'docker' (auto-detected if omitted)." },
                    "host": { "type": "string", "description": "Optional trusted fleet peer to run this approval-gated operation on." },
                    "timeout_secs": { "type": "integer", "description": "Approval wait timeout in seconds (default 120, range 1..300)." }
                },
                "required": ["op", "target", "reason"]
            }
        }),
    ]
}

/// Resolves whether `target` names the local host itself.
#[must_use]
pub fn is_local_host_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("self")
        || trimmed.eq_ignore_ascii_case("local")
    {
        return true;
    }
    let self_id = current_host_identity();
    trimmed == self_id.host_id || trimmed.eq_ignore_ascii_case(&self_id.host_name)
}

/// Resolves an enabled trusted fleet peer by `id`, `host_id`, or case-insensitive `name`.
async fn load_effective_mcp_peers(
    ctx: &McpContext<'_>,
    self_id: &str,
) -> Result<Vec<FleetPeerRecord>, String> {
    let manual = match ctx.db {
        Some(db) => list_fleet_peers(db.pool())
            .await
            .map_err(|e| format!("failed listing fleet peers: {e}"))?,
        None => Vec::new(),
    };
    let mesh = match ctx.mesh {
        Some(m) => m.cached_peers(),
        None => Vec::new(),
    };
    Ok(crate::mesh_registry::merge_effective_peers(
        manual, &mesh, self_id, false,
    ))
}
pub async fn resolve_enabled_fleet_peer(
    host: &str,
    ctx: &McpContext<'_>,
) -> Result<FleetPeerRecord, String> {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return Err("missing target `host`".to_owned());
    }
    let self_id = current_host_identity().host_id;
    let peers = load_effective_mcp_peers(ctx, &self_id).await?;
    match crate::mesh_registry::find_effective_peer(peers, trimmed) {
        Some(peer) if peer.enabled => Ok(peer),
        Some(peer) => Err(format!("fleet peer `{}` is disabled", peer.name)),
        None => Err(format!(
            "unknown fleet host `{trimmed}` (call `list_fleet_hosts` to see trusted peers)"
        )),
    }
}

/// Forwards a supported MCP tool call to a trusted sibling peer when `args["host"]` is remote.
pub async fn maybe_forward_to_fleet_host(
    tool_name: &str,
    args: &Value,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    if !HOST_FORWARDABLE_TOOLS.contains(&tool_name) {
        return None;
    }
    let target = args
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if is_local_host_target(target) {
        return None;
    }
    Some(forward_tool_to_host_name(target, tool_name, args, ctx).await)
}

/// Resolves `host` and invokes `tool_name` on that trusted peer via `POST /mcp`.
pub async fn forward_tool_to_host_name(
    host: &str,
    tool_name: &str,
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    if ctx.fleet_hop >= MAX_FLEET_MCP_HOP {
        return Err(format!(
            "cross-host MCP forwarding hop limit ({MAX_FLEET_MCP_HOP}) exceeded; refusing to relay `{tool_name}` to `{host}`"
        ));
    }
    let peer = resolve_enabled_fleet_peer(host, ctx).await?;
    let mut forwarded_args = args.clone();
    if let Some(obj) = forwarded_args.as_object_mut() {
        obj.remove("host");
    }
    let timeout = compute_forward_timeout(tool_name, &forwarded_args);
    peer_call_mcp_tool(
        &peer,
        tool_name,
        &forwarded_args,
        ctx.fleet_hop + 1,
        timeout,
    )
    .await
}

fn compute_forward_timeout(tool_name: &str, args: &Value) -> Duration {
    match tool_name {
        "delegate_prompt" | "homelab_op" => {
            let secs = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(180)
                .saturating_add(20)
                .clamp(20, MAX_PEER_MCP_TIMEOUT_SECS);
            Duration::from_secs(secs)
        }
        _ => DEFAULT_PEER_MCP_TIMEOUT,
    }
}

/// Calls a trusted sibling peer's `POST /mcp` endpoint with hop tracking and bounded decoding.
pub async fn peer_call_mcp_tool(
    peer: &FleetPeerRecord,
    tool_name: &str,
    args: &Value,
    next_hop: u8,
    timeout: Duration,
) -> Result<String, String> {
    let url = peer_endpoint_url(peer, "/mcp").map_err(|e| format!("invalid peer URL: {e}"))?;
    let self_id = current_host_identity();
    let mut headers = peer_headers(peer, Some(&self_id.host_id))
        .map_err(|e| format!("failed building peer headers: {e}"))?;
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Ok(hop_val) = HeaderValue::from_str(&next_hop.to_string()) {
        headers.insert("x-redstart-fleet-hop", hop_val);
    }
    let rpc_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": args
        }
    });
    let resp = peer_http_client()
        .post(&url)
        .headers(headers)
        .timeout(timeout)
        .json(&rpc_body)
        .send()
        .await
        .map_err(|e| {
            format!(
                "remote MCP call `{tool_name}` on `{}` failed: {e}",
                peer.name
            )
        })?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_PEER_MCP_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("reading remote MCP response from `{}`: {e}", peer.name))?;
    if !status.is_success() {
        let preview = String::from_utf8_lossy(&bytes);
        return Err(format!(
            "peer `{}` returned HTTP {} for `{tool_name}`: {}",
            peer.name,
            status.as_u16(),
            preview.chars().take(180).collect::<String>()
        ));
    }
    extract_mcp_tool_text(&peer.name, &bytes)
}

fn extract_mcp_tool_text(peer_name: &str, bytes: &[u8]) -> Result<String, String> {
    let payload: Value = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid JSON-RPC response from peer `{peer_name}`: {e}"))?;
    if let Some(err) = payload.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("remote MCP error");
        return Err(format!("peer `{peer_name}` MCP error: {msg}"));
    }
    let result = payload
        .get("result")
        .ok_or_else(|| format!("peer `{peer_name}` returned malformed MCP response"))?;
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(if text.is_empty() {
            format!("peer `{peer_name}` tool call failed")
        } else {
            text
        });
    }
    Ok(text)
}

/// Dispatches Fleet MCP, team, watcher, and approval-gated homelab tools.
pub async fn try_call_fleet_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    match name {
        "list_fleet_hosts" => Some(handle_list_fleet_hosts(ctx).await),
        "transfer_workspace_file" => {
            Some(crate::fleet_transfer::handle_transfer_workspace_file(args, cwd, ctx).await)
        }
        "watch_threshold" => Some(crate::mcp_watch::handle_watch_threshold(args, cwd, ctx).await),
        "shared_blackboard" => Some(crate::mcp_team::handle_shared_blackboard(args, ctx).await),
        "ask_council" => Some(crate::mcp_team::handle_ask_council(args, cwd, ctx).await),
        "request_phone_input" => Some(crate::mcp_ops::handle_request_phone_input(args, ctx).await),
        "homelab_op" => Some(crate::mcp_homelab_op::handle_homelab_op(args, ctx).await),
        "teleport_worktree" => {
            Some(crate::mcp_teleport::handle_teleport_worktree(args, cwd, ctx).await)
        }
        "run_matrix_verify" => {
            Some(crate::mcp_teleport::handle_run_matrix_verify(args, cwd, ctx).await)
        }
        _ => None,
    }
}

async fn handle_list_fleet_hosts(ctx: &McpContext<'_>) -> Result<String, String> {
    let self_id = current_host_identity();
    let peers: Vec<FleetPeerPublic> = load_effective_mcp_peers(ctx, &self_id.host_id)
        .await?
        .iter()
        .map(FleetPeerPublic::from)
        .collect();
    serde_json::to_string_pretty(&json!({
        "self": {
            "host_id": self_id.host_id,
            "host_name": self_id.host_name,
            "tailnet_dns_name": self_id.tailnet_dns_name
        },
        "peers": peers
    }))
    .map_err(|e| e.to_string())
}
