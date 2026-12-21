//! Built-in MCP tools (`upsert_panel`, `remove_panel`, `list_panels`) allowing any ACP coding
//! agent to author, update, inspect, and clear declarative workspace panels synced across Web UI
//! and Android.

use redstart_protocol::dynamic_panel::{
    MAX_PANELS_PER_SESSION, PanelBlock, PanelIcon, PanelLiveBinding, PanelPlacement, PanelSpec,
};
use serde_json::{Value, json};
use tracing::info;

use crate::db_panels::{
    broadcast_panels_changed, clear_session_panels, delete_session_panel, list_session_panels,
    upsert_session_panel,
};
use crate::mcp::McpContext;

/// JSON Schema definitions for Dynamic Agent Panel MCP tools.
#[must_use]
pub fn panel_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "upsert_panel",
            "description": format!(
                "Creates or updates a persistent, declarative Dynamic Workspace Panel synced live to the user's Redstart Web UI and Android app (max {MAX_PANELS_PER_SESSION} panels per session). Use this to pin live scorecards, benchmark tables, PR review checklists, Mermaid diagrams, code snippets, interactive buttons/pickers/inputs, or zero-token live host bindings (`git_status`, `host_stats`, `gpu_processes`, `homelab_services`, `run_dag`, `lsp_diagnostics`). Never injects raw HTML/JS."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Optional session ID; defaults to the calling/active session." },
                    "panel_id": { "type": "string", "description": "Stable ASCII slug `[a-zA-Z0-9._-]` (e.g. 'bench-scorecard', 'pr-checklist'). Reusing an ID updates the existing panel in place." },
                    "title": { "type": "string", "description": "Concise human-readable panel title (max 120 chars)." },
                    "subtitle": { "type": "string", "description": "Optional short subtitle (max 240 chars)." },
                    "icon": {
                        "type": "string",
                        "enum": ["layout_grid", "activity", "check_square", "table", "code", "terminal", "git_branch", "cpu", "alert_triangle", "sparkles", "list", "file_text", "gauge"],
                        "description": "Allowlisted semantic icon rendered with Lucide (Web) / Material Icons (Android)."
                    },
                    "placement": {
                        "type": "string",
                        "enum": ["side", "banner", "bottom"],
                        "description": "Preferred desktop placement hint (default 'side')."
                    },
                    "sort_order": { "type": "integer", "description": "Optional ordering priority (-1000..1000; lower appears first)." },
                    "live_binding": {
                        "type": "object",
                        "description": "Optional server-evaluated live host binding that stays fresh between agent turns at zero token cost.",
                        "properties": {
                            "source": { "type": "string", "enum": ["git_status", "host_stats", "gpu_processes", "homelab_services", "run_dag", "lsp_diagnostics"] },
                            "refresh_secs": { "type": "integer", "description": "Auto-refresh interval in seconds (clamped 5..300)." },
                            "cwd": { "type": "string", "description": "Optional workspace path for git_status/host_stats/lsp_diagnostics." }
                        },
                        "required": ["source"]
                    },
                    "blocks": {
                        "type": "array",
                        "description": "Typed declarative blocks (`metrics`, `key_values`, `table`, `checklist`, `text`, `code`, `mermaid`, `actions`). Each block object requires a `type` discriminator.",
                        "items": { "type": "object" }
                    }
                },
                "required": ["panel_id", "title"]
            }
        }),
        json!({
            "name": "remove_panel",
            "description": "Removes one dynamic panel by `panel_id` (or pass `panel_id: \"*\"` to clear all panels for the session) and syncs connected Web and Android clients live.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Optional session ID; defaults to the calling/active session." },
                    "panel_id": { "type": "string", "description": "Panel ID to remove, or `*` to clear all panels in this session." }
                },
                "required": ["panel_id"]
            }
        }),
        json!({
            "name": "list_panels",
            "description": "Lists all persisted dynamic panels for the current session, including current user-toggled checklist states and revision numbers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Optional session ID; defaults to the calling/active session." }
                }
            }
        }),
    ]
}

/// Dispatches `upsert_panel`, `remove_panel`, and `list_panels` if `name` matches.
pub async fn try_call_panel_tool(
    name: &str,
    args: &Value,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    match name {
        "upsert_panel" => Some(handle_upsert_panel(args, ctx).await),
        "remove_panel" => Some(handle_remove_panel(args, ctx).await),
        "list_panels" => Some(handle_list_panels(args, ctx).await),
        _ => None,
    }
}

async fn resolve_target_session_id(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    if let Some(explicit) = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(explicit.to_owned());
    }
    if let Some(corr) = ctx.correlation.as_ref()
        && !corr.session_id.trim().is_empty()
    {
        return Ok(corr.session_id.clone());
    }
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for dynamic panels".to_owned())?;
    let st = db
        .get_client_state()
        .await
        .map_err(|e| format!("failed reading active session: {e}"))?;
    st.active_session_id
        .ok_or_else(|| "no active session found; pass an explicit `session_id` argument".to_owned())
}

async fn handle_upsert_panel(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for upsert_panel".to_owned())?;
    let session_id = resolve_target_session_id(args, ctx).await?;

    let panel_id = args
        .get("panel_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `panel_id` string".to_owned())?
        .to_owned();
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `title` string".to_owned())?
        .to_owned();
    let subtitle = args
        .get("subtitle")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let icon: PanelIcon = match args.get("icon") {
        Some(v) if !v.is_null() => {
            serde_json::from_value(v.clone()).map_err(|e| format!("invalid `icon`: {e}"))?
        }
        _ => PanelIcon::default(),
    };
    let placement: PanelPlacement = match args.get("placement") {
        Some(v) if !v.is_null() => {
            serde_json::from_value(v.clone()).map_err(|e| format!("invalid `placement`: {e}"))?
        }
        _ => PanelPlacement::default(),
    };
    let sort_order = args
        .get("sort_order")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or(0);
    let live_binding: Option<PanelLiveBinding> = match args.get("live_binding") {
        Some(v) if !v.is_null() => Some(
            serde_json::from_value(v.clone())
                .map_err(|e| format!("invalid `live_binding`: {e}"))?,
        ),
        _ => None,
    };
    let blocks: Vec<PanelBlock> = match args.get("blocks") {
        Some(v) if !v.is_null() => {
            serde_json::from_value(v.clone()).map_err(|e| format!("invalid `blocks`: {e}"))?
        }
        _ => Vec::new(),
    };

    let spec = PanelSpec {
        panel_id,
        title,
        subtitle,
        icon,
        placement,
        sort_order,
        live_binding,
        blocks,
    };

    let saved = upsert_session_panel(db.pool(), &session_id, spec)
        .await
        .map_err(|e| format!("failed saving panel: {e}"))?;

    broadcast_panels_changed(
        ctx.phone_action_tx,
        &saved.session_id,
        Some(&saved.spec.panel_id),
        "upserted",
    );
    info!(
        session_id = %saved.session_id,
        panel_id = %saved.spec.panel_id,
        revision = saved.revision,
        "Upserted dynamic agent panel via MCP"
    );

    serde_json::to_string_pretty(&json!({
        "ok": true,
        "session_id": saved.session_id,
        "panel_id": saved.spec.panel_id,
        "title": saved.spec.title,
        "revision": saved.revision,
        "block_count": saved.spec.blocks.len(),
        "has_live_binding": saved.spec.live_binding.is_some()
    }))
    .map_err(|e| e.to_string())
}

async fn handle_remove_panel(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for remove_panel".to_owned())?;
    let session_id = resolve_target_session_id(args, ctx).await?;
    let panel_id = args
        .get("panel_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `panel_id` string".to_owned())?;

    if panel_id == "*" {
        let removed = clear_session_panels(db.pool(), &session_id)
            .await
            .map_err(|e| format!("failed clearing panels: {e}"))?;
        broadcast_panels_changed(ctx.phone_action_tx, &session_id, None, "cleared");
        return serde_json::to_string_pretty(&json!({
            "ok": true,
            "session_id": session_id,
            "cleared_count": removed
        }))
        .map_err(|e| e.to_string());
    }

    let removed = delete_session_panel(db.pool(), &session_id, panel_id)
        .await
        .map_err(|e| format!("failed removing panel: {e}"))?;
    if removed {
        broadcast_panels_changed(ctx.phone_action_tx, &session_id, Some(panel_id), "removed");
    }
    serde_json::to_string_pretty(&json!({
        "ok": true,
        "session_id": session_id,
        "panel_id": panel_id,
        "removed": removed
    }))
    .map_err(|e| e.to_string())
}

async fn handle_list_panels(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for list_panels".to_owned())?;
    let session_id = resolve_target_session_id(args, ctx).await?;
    let stored = list_session_panels(db.pool(), &session_id)
        .await
        .map_err(|e| format!("failed listing panels: {e}"))?;
    let panels: Vec<_> = stored
        .into_iter()
        .map(|p| p.into_wire_record(Vec::new(), None))
        .collect();
    serde_json::to_string_pretty(&json!({
        "session_id": session_id,
        "count": panels.len(),
        "panels": panels
    }))
    .map_err(|e| e.to_string())
}
