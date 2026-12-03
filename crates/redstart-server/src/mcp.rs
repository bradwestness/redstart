use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::broadcast;
use tracing::info;

use crate::db::{ServerDb, UpsertScheduledTask};
use crate::scheduler::{SchedulerHandle, compute_next_run};
use crate::workspace::{collect_host_stats, git_file_diff, git_status_summary};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Shared runtime services available to MCP tool handlers.
pub struct McpContext<'a> {
    pub default_cwd: &'a Path,
    pub running_agents: Vec<String>,
    pub phone_action_tx: &'a broadcast::Sender<String>,
    pub db: Option<&'a ServerDb>,
    pub scheduler: Option<&'a SchedulerHandle>,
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
            match call_tool(name, &args, ctx).await {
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

#[allow(clippy::too_many_lines)]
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
        },
        {
            "name": "list_schedules",
            "description": "Lists all cron-scheduled prompts configured on redstart-server, including next/last run times and status.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "save_schedule",
            "description": "Creates or updates a cron-scheduled prompt that runs automatically on redstart-server and notifies the user's phone when ready.",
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
        }
    ])
}

#[allow(clippy::too_many_lines)]
async fn call_tool(name: &str, args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| ctx.default_cwd.to_path_buf(), PathBuf::from);

    match name {
        "host_stats" => {
            let stats = collect_host_stats(&cwd, ctx.running_agents.clone()).await;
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
        "manage_session" => {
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
                    .ok_or_else(|| {
                        "no active session found; please provide `session_id`".to_owned()
                    })?,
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
            broadcast_client_refresh(ctx.phone_action_tx, "refresh_sessions");
            serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())
        }
        _ => Err(format!("unknown tool `{name}`")),
    }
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
        let db = ServerDb::open_in_memory().await.expect("mem db");
        let ctx = McpContext {
            default_cwd: &cwd,
            running_agents: vec!["Antigravity".to_owned()],
            phone_action_tx: &tx,
            db: Some(&db),
            scheduler: None,
        };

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

        db.update_client_state(Some("agy"), Some("sess-42"), Some("/repo"))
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
}
