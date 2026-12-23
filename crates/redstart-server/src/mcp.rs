use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::broadcast;
use tracing::info;

use crate::db::{ServerDb, UpsertScheduledTask};
use crate::homelab::{
    collect_homelab_services, list_active_previews, start_tailscale_preview, stop_tailscale_preview,
};
use crate::mcp_delegate::handle_delegate_prompt;
use crate::registry::AgentRegistry;
use crate::scheduler::{SchedulerHandle, compute_next_run};
use crate::workspace::{collect_host_stats, git_file_diff, git_status_summary};

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MCP_LEGACY_PROTOCOL_VERSION: &str = "2024-11-05";
const MCP_INSTRUCTIONS: &str = "You are running inside Redstart (a persistent local ACP host). Always prefer redstart-server's `save_schedule` / `list_schedules` for recurring or cron-scheduled tasks: they persist indefinitely on the host (no 7-day expiry), survive restarts, and notify the user's phone when ready — use them instead of built-in ephemeral session timers. Use `lsp_diagnostics`, `lsp_hover`, `lsp_definition`, `lsp_references`, and `lsp_symbols` for fast semantic code intelligence via the host's pooled language servers instead of noisy full builds or grep guesswork. Use `upsert_panel` / `remove_panel` / `list_panels` to pin declarative workspace panels (metrics, tables, interactive checklists, Mermaid diagrams, code snippets, action controls, or live host bindings including `lsp_diagnostics`) synced across the user's Web UI and Android app. Use `memory_search` / `memory_store` for shared cross-agent workstation notes, `homelab_services` / `host_stats` / `gpu_processes` for live host telemetry, and `notify_phone` / `send_file_to_phone` / `expose_preview` / `copy_to_phone_clipboard` / `speak_on_phone` / `suggest_terminal_command` for phone handoff.";

/// Shared runtime services available to MCP tool handlers.
pub struct McpContext<'a> {
    pub default_cwd: &'a Path,
    pub running_agents: Vec<String>,
    pub phone_action_tx: &'a broadcast::Sender<String>,
    pub db: Option<&'a ServerDb>,
    pub scheduler: Option<&'a SchedulerHandle>,
    pub registry: Option<&'a AgentRegistry>,
    pub host_metrics: Option<&'a crate::host_metrics::HostMetricsHistory>,
    pub fleet_hop: u8,
    pub pending_ops: Option<&'a crate::mcp_ops::PendingHumanOpsStore>,
    pub waits: Option<&'a crate::run_waits::DurableWaitCoordinator>,
    pub correlation: Option<crate::mcp_context_tokens::McpCorrelationContext>,
    pub mesh: Option<&'a crate::mesh_registry::MeshRegistry>,
    pub lsp: Option<&'a std::sync::Arc<crate::lsp_manager::LspManager>>,
    pub vdisplay: Option<&'a std::sync::Arc<crate::vdisplay_manager::VirtualDisplayManager>>,
}

/// Handles a single JSON-RPC 2.0 MCP Streamable HTTP request (`POST /mcp`).
///
/// Returns `None` for notifications (no `id`) or `Some(response)` for requests.
pub async fn handle_mcp_request(payload: &Value, ctx: &McpContext<'_>) -> Option<Value> {
    let id = payload.get("id")?.clone();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = payload.get("params").cloned().unwrap_or(Value::Null);

    let response = match method {
        "initialize" => {
            let negotiated = match params.get("protocolVersion").and_then(Value::as_str) {
                Some(MCP_LEGACY_PROTOCOL_VERSION) => MCP_LEGACY_PROTOCOL_VERSION,
                _ => MCP_PROTOCOL_VERSION,
            };
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "redstart-server",
                        "version": crate::SERVER_VERSION
                    },
                    "instructions": MCP_INSTRUCTIONS
                }
            })
        }
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": tool_definitions(ctx.vdisplay.is_some_and(|v| v.computer_use_enabled()))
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
            let outcome = if let Some(res) =
                crate::mcp_vdisplay::try_call_vdisplay_tool(name, &args, ctx).await
            {
                res
            } else {
                call_tool(name, &args, ctx)
                    .await
                    .map(|text| vec![json!({ "type": "text", "text": text })])
            };
            match outcome {
                Ok(content) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": content,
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

#[allow(clippy::too_many_lines)]
fn tool_definitions(computer_use_enabled: bool) -> Value {
    let mut tools = json!([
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
        },
        {
            "name": "list_schedules",
            "description": "Lists all permanent, indefinitely recurring cron-scheduled prompts configured on redstart-server, including next/last run times and status.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "save_schedule",
            "description": "Creates or updates a permanent, indefinitely recurring cron-scheduled prompt on redstart-server (no 7-day expiry; survives restarts; notifies the user's phone when ready). Always prefer this over built-in ephemeral or session-scoped cron/timer tools.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Optional existing schedule ID to update; omit to create a new schedule." },
                    "name": { "type": "string", "description": "Short human-friendly task name (e.g. 'Morning CI check')." },
                    "prompt": { "type": "string", "description": "Prompt text sent to the ACP agent on each run." },
                    "cron_expr": { "type": "string", "description": "5-field local-time cron expression (e.g. '0 8 * * 1-5') or @hourly/@daily/@weekly." },
                    "agent_id": { "type": "string", "description": "Optional ACP agent ID (e.g. 'agy', 'qwen', 'claude'). Defaults to server default." },
                    "cwd": { "type": "string", "description": "Optional working directory for the scheduled session." },
                    "reuse_session": { "type": "boolean", "description": "If true, reuse the previous run's session instead of creating a new one each run." },
                    "enabled": { "type": "boolean", "description": "Whether the schedule is active (defaults to true)." }
                },
                "required": ["name", "prompt", "cron_expr"]
            }
        },
        {
            "name": "delete_schedule",
            "description": "Deletes a cron-scheduled prompt by its ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Schedule ID to delete." }
                },
                "required": ["id"]
            }
        },
        {
            "name": "run_schedule",
            "description": "Triggers an existing scheduled task immediately in the background.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Schedule ID to run now." }
                },
                "required": ["id"]
            }
        },
        {
            "name": "list_sessions",
            "description": "Lists Redstart sessions with pinned, archived, title, and cwd metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "Optional filter: 'active', 'pinned', 'archived', or 'all' (default 'all')." }
                }
            }
        },
        {
            "name": "search_sessions",
            "description": "Full-text searches past Redstart session transcripts using SQLite FTS5.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query keywords." },
                    "limit": { "type": "integer", "description": "Maximum results (default 10)." }
                },
                "required": ["query"]
            }
        },
        {
            "name": "manage_session",
            "description": "Archives, unarchives, pins, unpins, or renames a Redstart session and syncs connected clients live. Defaults to the currently active session if session_id is omitted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Optional session ID; defaults to the currently active session." },
                    "pinned": { "type": "boolean", "description": "Set pinned state." },
                    "archived": { "type": "boolean", "description": "Set archived state." },
                    "title": { "type": "string", "description": "Optional new title for the session." }
                }
            }
        },
        {
            "name": "list_agents",
            "description": "Lists all configured and live-discovered ACP agents on redstart-server along with any active in-flight turns across sessions.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "read_session_history",
            "description": "Reads structured conversation history (messages, tool calls, latest plan, and active turn status) for a Redstart session ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Session ID to inspect (from list_sessions, search_sessions, or delegate_prompt)." },
                    "limit": { "type": "integer", "description": "Maximum number of recent timeline events to return (default 40, max 200)." }
                },
                "required": ["session_id"]
            }
        },
        {
            "name": "delegate_prompt",
            "description": "Starts a new session or sends a prompt to an existing session on any configured/discovered ACP agent (enabling cross-agent collaboration across agy, qwen, claude, codex, gemini, opencode, goose, omp). Supports waiting for the reply (wait=true) or running asynchronously in the background (wait=false).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "Prompt or task to send to the target agent session." },
                    "agent_id": { "type": "string", "description": "Optional target ACP agent ID (from list_agents, e.g. 'qwen', 'claude', 'codex', 'agy'). Defaults to the server default agent." },
                    "session_id": { "type": "string", "description": "Optional existing session ID to message. Omit to start a brand-new session." },
                    "cwd": { "type": "string", "description": "Optional working directory for a new session." },
                    "title": { "type": "string", "description": "Optional friendly session title when starting a new session." },
                    "wait": { "type": "boolean", "description": "If true (default), wait for the agent's reply and return it. If false, start the turn in the background and return session_id immediately." },
                    "timeout_secs": { "type": "integer", "description": "Optional timeout in seconds when wait=true (default 180, range 10..600)." },
                    "durable": { "type": "boolean", "description": "If true, spawn a durable child run tracked in SQLite (surviving restarts). Parks the parent run in `waiting_children` when wait_for_child is true (default) and wakes the parent automatically upon child completion." },
                    "isolate_worktree": { "type": "boolean", "description": "When durable=true on a local host, isolate the child run in a dedicated Git worktree." },
                    "wait_for_child": { "type": "boolean", "description": "When durable=true, park parent in waiting_children until child settles (default true). Set false for fire-and-forget durable background execution." },
                    "blackboard_prefix": { "type": "string", "description": "Optional shared_blackboard prefix whose entries are injected when waking the parent DAG." },
                    "run_id": { "type": "string", "description": "Optional explicit parent durable run_id fallback when durable=true." }
                },
                "required": ["prompt"]
            }
        },
        {
            "name": "memory_store",
            "description": "Saves, updates, or deletes a persistent shared memory entry in redstart-server's SQLite store so all ACP agents on this workstation (agy, qwen, claude, codex, etc.) share homelab notes, repo conventions, and deployment quirks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Short unique memory key within its scope (e.g. 'android-jdk', 'tailscale-port')." },
                    "content": { "type": "string", "description": "Memory content to store. Omit or set delete=true to remove the key." },
                    "scope": { "type": "string", "description": "Optional scope: 'global' (default) or a workspace/repo path." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tags for searchability." },
                    "delete": { "type": "boolean", "description": "Set true to delete the memory entry for (scope, key)." }
                },
                "required": ["key"]
            }
        },
        {
            "name": "memory_search",
            "description": "Searches or lists persistent shared cross-agent memories stored on redstart-server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional space-separated keywords to filter memories (omit to list recent entries)." },
                    "scope": { "type": "string", "description": "Optional workspace/repo path (returns matching scope + global), 'global', or 'all'." },
                    "limit": { "type": "integer", "description": "Maximum results to return (default 25, max 100)." }
                }
            }
        },
        {
            "name": "homelab_services",
            "description": "Returns a structured read-only snapshot of systemd services and Podman/Docker containers on the homelab host, with optional tail logs for a specific service or container.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "Optional service/container name substring filter (also selects target when logs_lines > 0)." },
                    "include_system": { "type": "boolean", "description": "If true, also include system-level systemd services in addition to user services." },
                    "logs_lines": { "type": "integer", "description": "Optional number of recent log lines (1..100) to fetch for the filtered service or container." }
                }
            }
        },
        {
            "name": "expose_preview",
            "description": "Temporarily exposes a local loopback dev server (127.0.0.1:<local_port>) privately on your Tailscale tailnet via `tailscale serve` with automatic TTL cleanup, and optionally sends an open_url prompt to your connected phone.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "description": "'start' (default), 'stop', or 'list'." },
                    "local_port": { "type": "integer", "description": "Localhost TCP port to proxy (1024..65535). Required when action='start'." },
                    "https_port": { "type": "integer", "description": "Optional Tailscale HTTPS port (8445..8999). Auto-selected on start; required on stop." },
                    "ttl_minutes": { "type": "integer", "description": "Auto-cleanup TTL in minutes (default 30, range 1..240)." },
                    "label": { "type": "string", "description": "Optional human-friendly preview label." },
                    "open_on_phone": { "type": "boolean", "description": "If true, immediately send an open_url_on_phone action with the preview URL." }
                }
            }
        }
    ]);
    if let Some(arr) = tools.as_array_mut() {
        arr.extend(crate::mcp_phone_bridge::extra_tool_definitions());
        crate::mcp_fleet::attach_host_param_to_tools(arr);
        arr.extend(crate::mcp_fleet::fleet_tool_definitions());
        arr.extend(crate::run_waits_mcp::durable_wait_tool_definitions());
        arr.extend(crate::mcp_panels::panel_tool_definitions());
        arr.extend(crate::mcp_lsp::lsp_tool_definitions());
        arr.extend(crate::mcp_vdisplay::vdisplay_tool_definitions(
            computer_use_enabled,
        ));
    }
    tools
}

async fn handle_host_stats(cwd: &Path, ctx: &McpContext<'_>) -> Result<String, String> {
    let mut stats = collect_host_stats(cwd, ctx.running_agents.clone()).await;
    if stats.cpu_usage_pct.is_none()
        && let Some(hm) = ctx.host_metrics
    {
        stats.cpu_usage_pct = hm.latest_cpu_pct();
    }
    serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())
}

#[allow(clippy::too_many_lines)]
async fn call_tool(name: &str, args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let skip_host_forward = name == "delegate_prompt"
        && args.get("durable").and_then(Value::as_bool) == Some(true)
        && args
            .get("wait_for_child")
            .and_then(Value::as_bool)
            .unwrap_or(true);
    if !skip_host_forward
        && let Some(res) = crate::mcp_fleet::maybe_forward_to_fleet_host(name, args, ctx).await
    {
        return res;
    }
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| ctx.default_cwd.to_path_buf(), PathBuf::from);

    match name {
        "host_stats" => handle_host_stats(&cwd, ctx).await,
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
            let receivers = ctx.phone_action_tx.send(frame).unwrap_or(0);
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
            let receivers = ctx.phone_action_tx.send(frame).unwrap_or(0);
            info!(url, receivers, "Dispatched MCP open_url_on_phone action");
            Ok(format!(
                "Sent URL open request to {receivers} connected phone client(s)."
            ))
        }
        "list_schedules" => {
            let db = ctx.db.ok_or_else(|| "database unavailable".to_owned())?;
            let tasks = db
                .list_scheduled_tasks()
                .await
                .map_err(|e| format!("failed listing schedules: {e}"))?;
            serde_json::to_string_pretty(&tasks).map_err(|e| e.to_string())
        }
        "save_schedule" => {
            let db = ctx.db.ok_or_else(|| "database unavailable".to_owned())?;
            let name_val = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `name` argument".to_owned())?;
            let prompt_val = args
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `prompt` argument".to_owned())?;
            let cron_expr = args
                .get("cron_expr")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `cron_expr` argument".to_owned())?;
            let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let next_run = compute_next_run(cron_expr, unix_now())?;
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(generate_schedule_id, ToOwned::to_owned);
            let agent_id = args
                .get("agent_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let reuse_session = args
                .get("reuse_session")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let saved = db
                .upsert_scheduled_task(&UpsertScheduledTask {
                    id,
                    name: truncate_mcp_text(name_val, 120),
                    prompt: prompt_val.to_owned(),
                    cron_expr: cron_expr.to_owned(),
                    agent_id,
                    cwd: cwd.to_string_lossy().into_owned(),
                    reuse_session,
                    enabled,
                    next_run_at: if enabled { Some(next_run) } else { None },
                })
                .await
                .map_err(|e| format!("failed saving schedule: {e}"))?;
            broadcast_client_refresh(ctx.phone_action_tx, "refresh_schedules");
            serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())
        }
        "delete_schedule" => {
            let db = ctx.db.ok_or_else(|| "database unavailable".to_owned())?;
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `id` argument".to_owned())?;
            let removed = db
                .delete_scheduled_task(id)
                .await
                .map_err(|e| format!("failed deleting schedule: {e}"))?;
            if !removed {
                return Err(format!("schedule `{id}` not found"));
            }
            broadcast_client_refresh(ctx.phone_action_tx, "refresh_schedules");
            Ok(format!("Deleted scheduled task `{id}`."))
        }
        "run_schedule" => {
            let scheduler = ctx
                .scheduler
                .ok_or_else(|| "scheduler unavailable".to_owned())?;
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `id` argument".to_owned())?;
            let task = scheduler.run_now(id).await?;
            Ok(format!(
                "Triggered scheduled task `{}` (`{}`) in the background.",
                task.name, task.id
            ))
        }
        "list_sessions" => {
            let db = ctx.db.ok_or_else(|| "database unavailable".to_owned())?;
            let filter = args
                .get("filter")
                .and_then(Value::as_str)
                .unwrap_or("all")
                .to_ascii_lowercase();
            let all = db
                .list_meta()
                .await
                .map_err(|e| format!("failed listing sessions: {e}"))?;
            let filtered: Vec<_> = all
                .into_iter()
                .filter(|m| match filter.as_str() {
                    "active" => !m.archived,
                    "pinned" => m.pinned && !m.archived,
                    "archived" => m.archived,
                    _ => true,
                })
                .collect();
            let active = db
                .get_client_state()
                .await
                .ok()
                .and_then(|s| s.active_session_id);
            serde_json::to_string_pretty(&json!({
                "active_session_id": active,
                "sessions": filtered,
            }))
            .map_err(|e| e.to_string())
        }
        "search_sessions" => {
            let db = ctx.db.ok_or_else(|| "database unavailable".to_owned())?;
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required `query` argument".to_owned())?;
            #[allow(clippy::cast_possible_wrap)]
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map_or(10_i64, |v| v.clamp(1, 50) as i64);
            let hits = db
                .search(query, limit)
                .await
                .map_err(|e| format!("search failed: {e}"))?;
            serde_json::to_string_pretty(&hits).map_err(|e| e.to_string())
        }
        "manage_session" => handle_manage_session(args, ctx).await,
        "list_agents" => handle_list_agents(ctx),
        "read_session_history" => handle_read_session_history(args, ctx).await,
        "delegate_prompt" => handle_delegate_prompt(args, &cwd, ctx).await,
        "memory_store" => handle_memory_store(args, ctx).await,
        "memory_search" => handle_memory_search(args, ctx).await,
        "homelab_services" => handle_homelab_services(args).await,
        "expose_preview" => handle_expose_preview(args, ctx).await,
        _ => dispatch_extension_tool(name, args, &cwd, ctx).await,
    }
}

async fn handle_manage_session(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx.db.ok_or_else(|| "database unavailable".to_owned())?;
    let explicit_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let session_id = match explicit_id {
        Some(id) => id,
        None => db
            .get_client_state()
            .await
            .ok()
            .and_then(|s| s.active_session_id)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "no active session found; please provide `session_id`".to_owned())?,
    };
    let pinned = args.get("pinned").and_then(Value::as_bool);
    let archived = args.get("archived").and_then(Value::as_bool);
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_mcp_text(s, 120));
    let updated = db
        .upsert_meta(&session_id, pinned, archived, title.as_deref(), None)
        .await
        .map_err(|e| format!("failed updating session: {e}"))?;
    if let Some(reg) = ctx.registry {
        let _ = reg.catalog_rev().bump();
    }
    broadcast_client_refresh(ctx.phone_action_tx, "refresh_sessions");
    serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())
}

async fn dispatch_extension_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    if let Some(res) = crate::mcp_phone_bridge::try_call_extra_tool(name, args, cwd, ctx).await {
        return res;
    }
    if let Some(res) = crate::mcp_fleet::try_call_fleet_tool(name, args, cwd, ctx).await {
        return res;
    }
    if let Some(res) = crate::run_waits_mcp::try_call_durable_wait_tool(name, args, cwd, ctx).await
    {
        return res;
    }
    if let Some(res) = crate::mcp_panels::try_call_panel_tool(name, args, ctx).await {
        return res;
    }
    if let Some(res) = crate::mcp_lsp::try_call_lsp_tool(name, args, cwd, ctx).await {
        return res;
    }
    Err(format!("unknown tool `{name}`"))
}

async fn handle_memory_store(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for memory_store".to_owned())?;
    let key = args
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `key` argument".to_owned())?;
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("global");
    let delete = args.get("delete").and_then(Value::as_bool).unwrap_or(false);
    if delete {
        let deleted = db
            .delete_memory(scope, key)
            .await
            .map_err(|e| format!("failed deleting memory: {e}"))?;
        return serde_json::to_string_pretty(
            &json!({ "deleted": deleted, "scope": scope, "key": key }),
        )
        .map_err(|e| e.to_string());
    }
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `content` argument (or set delete=true)".to_owned())?;
    let tags: Vec<String> = args
        .get("tags")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        });
    let saved = db
        .upsert_memory(scope, key, content, &tags)
        .await
        .map_err(|e| format!("failed saving memory: {e}"))?;
    serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())
}

async fn handle_memory_search(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for memory_search".to_owned())?;
    let query = args.get("query").and_then(Value::as_str);
    let scope = args.get("scope").and_then(Value::as_str);
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(25)
        .clamp(1, 100);
    let memories = db
        .search_memories(query, scope, limit)
        .await
        .map_err(|e| format!("failed searching memories: {e}"))?;
    serde_json::to_string_pretty(&json!({
        "count": memories.len(),
        "memories": memories
    }))
    .map_err(|e| e.to_string())
}

async fn handle_homelab_services(args: &Value) -> Result<String, String> {
    let filter = args.get("filter").and_then(Value::as_str);
    let include_system = args
        .get("include_system")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let logs_lines = args
        .get("logs_lines")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let snap = collect_homelab_services(filter, include_system, logs_lines).await?;
    serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())
}

async fn handle_expose_preview(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("start");
    match action {
        "list" => {
            let previews = list_active_previews();
            serde_json::to_string_pretty(&json!({ "previews": previews }))
                .map_err(|e| e.to_string())
        }
        "stop" => {
            let https_port = args
                .get("https_port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .ok_or_else(|| "missing required `https_port` argument for stop".to_owned())?;
            let tracked = stop_tailscale_preview(https_port).await?;
            serde_json::to_string_pretty(&json!({
                "stopped": true,
                "https_port": https_port,
                "was_tracked": tracked
            }))
            .map_err(|e| e.to_string())
        }
        "start" => {
            let local_port = args
                .get("local_port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .ok_or_else(|| "missing required `local_port` argument (1024..65535)".to_owned())?;
            let https_port = args
                .get("https_port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok());
            let ttl_minutes = args
                .get("ttl_minutes")
                .and_then(Value::as_u64)
                .unwrap_or(30);
            let label = args.get("label").and_then(Value::as_str);
            let open_on_phone = args
                .get("open_on_phone")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let preview =
                start_tailscale_preview(local_port, https_port, ttl_minutes, label).await?;
            if open_on_phone {
                let frame = json!({
                    "jsonrpc": "2.0",
                    "method": "redstart/phone_action",
                    "params": {
                        "action": "open_url",
                        "url": preview.url,
                        "label": preview.label
                    }
                })
                .to_string();
                let _ = ctx.phone_action_tx.send(frame);
            }
            serde_json::to_string_pretty(&preview).map_err(|e| e.to_string())
        }
        other => Err(format!(
            "invalid action `{other}` (expected 'start', 'stop', or 'list')"
        )),
    }
}

fn handle_list_agents(ctx: &McpContext<'_>) -> Result<String, String> {
    let Some(registry) = ctx.registry else {
        return serde_json::to_string_pretty(&json!({
            "running_agents": ctx.running_agents,
            "agents": [],
            "active_turns": []
        }))
        .map_err(|e| e.to_string());
    };
    let catalog = registry.list_agents();
    let active_turns = registry.active_turns();
    serde_json::to_string_pretty(&json!({
        "default": catalog.default,
        "agents": catalog.agents,
        "active_turns": active_turns
    }))
    .map_err(|e| e.to_string())
}

async fn handle_read_session_history(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for read_session_history".to_owned())?;
    let session_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `session_id` argument".to_owned())?;
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(40)
        .clamp(1, 200);
    let events = db
        .list_session_events(session_id, limit)
        .await
        .map_err(|e| format!("failed reading session history: {e}"))?;
    let plan_json = db.latest_plan_json(session_id).await.ok().flatten();
    let active_turn = ctx.registry.and_then(|reg| {
        reg.active_turns()
            .into_iter()
            .find(|t| t.session_id == session_id)
    });
    let compact_events: Vec<Value> = events
        .into_iter()
        .filter(|e| e.kind != "plan")
        .map(|e| {
            json!({
                "kind": e.kind,
                "title": e.title,
                "status": e.status,
                "body": truncate_mcp_text(&e.body, 4000),
                "updated_at": e.updated_at
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "session_id": session_id,
        "active_turn": active_turn,
        "plan_json": plan_json,
        "events": compact_events
    }))
    .map_err(|e| e.to_string())
}

pub(crate) fn broadcast_client_refresh(phone_action_tx: &broadcast::Sender<String>, action: &str) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": { "action": action }
    })
    .to_string();
    let _ = phone_action_tx.send(frame);
}

pub(crate) fn generate_schedule_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("sched-{nanos:x}")
}

fn unix_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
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

pub(crate) fn truncate_mcp_text(s: &str, max_chars: usize) -> String {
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

    fn test_ctx<'a>(
        default_cwd: &'a Path,
        phone_action_tx: &'a broadcast::Sender<String>,
        db: Option<&'a ServerDb>,
        running_agents: Vec<String>,
    ) -> McpContext<'a> {
        McpContext {
            default_cwd,
            running_agents,
            phone_action_tx,
            db,
            scheduler: None,
            registry: None,
            host_metrics: None,
            fleet_hop: 0,
            pending_ops: None,
            waits: None,
            correlation: None,
            mesh: None,
            lsp: None,
            vdisplay: None,
        }
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn lists_tools_and_dispatches_phone_actions() {
        let (tx, mut rx) = broadcast::channel::<String>(8);
        let cwd = std::env::current_dir().expect("cwd");
        let db = ServerDb::open_in_memory().await.expect("mem db");
        let ctx = test_ctx(&cwd, &tx, Some(&db), vec!["Antigravity".to_owned()]);

        let list_resp = handle_mcp_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            &ctx,
        )
        .await
        .expect("list response");
        let tools = list_resp["result"]["tools"].as_array().expect("tools");
        assert!(tools.iter().any(|t| t["name"] == "host_stats"));
        assert!(tools.iter().any(|t| t["name"] == "notify_phone"));
        assert!(tools.iter().any(|t| t["name"] == "save_schedule"));
        assert!(tools.iter().any(|t| t["name"] == "manage_session"));
        assert!(tools.iter().any(|t| t["name"] == "list_agents"));
        assert!(tools.iter().any(|t| t["name"] == "read_session_history"));
        assert!(tools.iter().any(|t| t["name"] == "delegate_prompt"));
        assert!(tools.iter().any(|t| t["name"] == "memory_store"));
        assert!(tools.iter().any(|t| t["name"] == "memory_search"));
        assert!(tools.iter().any(|t| t["name"] == "homelab_services"));
        assert!(tools.iter().any(|t| t["name"] == "expose_preview"));
        assert!(tools.iter().any(|t| t["name"] == "tailnet_peers"));
        assert!(tools.iter().any(|t| t["name"] == "gpu_processes"));
        assert!(tools.iter().any(|t| t["name"] == "send_file_to_phone"));
        assert!(tools.iter().any(|t| t["name"] == "speak_on_phone"));
        assert!(tools.iter().any(|t| t["name"] == "copy_to_phone_clipboard"));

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
            &ctx,
        )
        .await
        .expect("call response");
        assert_eq!(call_resp["result"]["isError"], false);
        let pushed = rx.recv().await.expect("broadcast frame");
        assert!(pushed.contains("redstart/phone_action"));
        assert!(pushed.contains("Build done"));

        // Verify schedule CRUD & session archive via MCP tools
        let sched_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "save_schedule",
                    "arguments": {
                        "name": "Daily standup",
                        "prompt": "Summarize git log",
                        "cron_expr": "0 9 * * 1-5"
                    }
                }
            }),
            &ctx,
        )
        .await
        .expect("save schedule");
        assert_eq!(sched_resp["result"]["isError"], false);
        let refresh1 = rx.recv().await.expect("refresh schedules");
        assert!(refresh1.contains("refresh_schedules"));

        db.update_client_state(Some("agy"), Some("sess-42"), Some("/repo"), None)
            .await
            .expect("client state");
        let arch_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "manage_session",
                    "arguments": { "archived": true, "title": "Archived Chat" }
                }
            }),
            &ctx,
        )
        .await
        .expect("manage session");
        assert_eq!(arch_resp["result"]["isError"], false);
        let refresh2 = rx.recv().await.expect("refresh sessions");
        assert!(refresh2.contains("refresh_sessions"));
        let all_meta = db.list_meta().await.expect("list meta");
        assert_eq!(all_meta.len(), 1);
        assert!(all_meta[0].archived);
        assert_eq!(all_meta[0].title.as_deref(), Some("Archived Chat"));
    }

    #[tokio::test]
    async fn reads_session_history_via_mcp_tool() {
        let (tx, _rx) = broadcast::channel::<String>(4);
        let cwd = std::env::current_dir().expect("cwd");
        let db = ServerDb::open_in_memory().await.expect("mem db");
        db.append_session_message("sess-collab", "user", "", "Review auth module", true)
            .await
            .expect("append user");
        db.append_session_message("sess-collab", "agent", "", "Looks solid overall.", false)
            .await
            .expect("append agent");
        let ctx = test_ctx(&cwd, &tx, Some(&db), vec!["Antigravity".to_owned()]);
        let hist_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 99,
                "method": "tools/call",
                "params": {
                    "name": "read_session_history",
                    "arguments": { "session_id": "sess-collab", "limit": 10 }
                }
            }),
            &ctx,
        )
        .await
        .expect("history response");
        assert_eq!(hist_resp["result"]["isError"], false);
        let hist_text = hist_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("history text");
        assert!(hist_text.contains("Review auth module"));
        assert!(hist_text.contains("Looks solid overall."));
    }

    #[tokio::test]
    async fn stores_and_searches_shared_memories_via_mcp_tools() {
        let (tx, _rx) = broadcast::channel::<String>(4);
        let cwd = std::env::current_dir().expect("cwd");
        let db = ServerDb::open_in_memory().await.expect("mem db");
        let ctx = test_ctx(&cwd, &tx, Some(&db), vec!["Antigravity".to_owned()]);
        let store_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "memory_store",
                    "arguments": {
                        "scope": "global",
                        "key": "homelab-nas",
                        "content": "Synology NAS mounts at /mnt/nas over Tailscale",
                        "tags": ["homelab", "storage"]
                    }
                }
            }),
            &ctx,
        )
        .await
        .expect("store resp");
        assert_eq!(store_resp["result"]["isError"], false);

        let search_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "memory_search",
                    "arguments": { "query": "synology tailscale" }
                }
            }),
            &ctx,
        )
        .await
        .expect("search resp");
        assert_eq!(search_resp["result"]["isError"], false);
        let text = search_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("search text");
        assert!(text.contains("homelab-nas"));
        assert!(text.contains("/mnt/nas"));

        let list_previews_resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "expose_preview",
                    "arguments": { "action": "list" }
                }
            }),
            &ctx,
        )
        .await
        .expect("previews resp");
        assert_eq!(list_previews_resp["result"]["isError"], false);
    }

    #[tokio::test]
    async fn initialize_returns_instructions_and_negotiates_protocol_version() {
        let (tx, _rx) = broadcast::channel(4);
        let ctx = test_ctx(Path::new("."), &tx, None, vec![]);
        let resp_modern = handle_mcp_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
            &ctx,
        )
        .await
        .expect("modern init");
        assert_eq!(resp_modern["result"]["protocolVersion"], "2025-03-26");
        let instructions = resp_modern["result"]["instructions"]
            .as_str()
            .expect("instructions");
        assert!(instructions.contains("save_schedule"));
        assert!(instructions.contains("no 7-day expiry"));

        let resp_legacy = handle_mcp_request(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}),
            &ctx,
        )
        .await
        .expect("legacy init");
        assert_eq!(resp_legacy["result"]["protocolVersion"], "2024-11-05");
    }
}
