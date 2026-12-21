//! Built-in MCP tools for Host-Side Pooled LSP Code Intelligence:
//! `lsp_diagnostics`, `lsp_hover`, `lsp_definition`, `lsp_references`, `lsp_symbols`.

use std::path::Path;

use redstart_protocol::lsp::{LspSeverity, format_diagnostics_compact};
use serde_json::{Value, json};

use crate::mcp::McpContext;

/// JSON Schema definitions for Redstart's built-in LSP code intelligence MCP tools.
#[must_use]
pub fn lsp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "lsp_diagnostics",
            "description": "Queries the host's pooled language server (e.g. rust-analyzer, deno lsp, typescript-language-server, pyright, gopls) for compiler errors and warnings in the workspace or a specific file. Faster and far more token-efficient than shelling out to full builds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional workspace root directory." },
                    "path": { "type": "string", "description": "Optional file path relative to workspace root to sync and inspect." },
                    "severity": {
                        "type": "string",
                        "enum": ["error", "warning", "info", "hint"],
                        "description": "Optional maximum severity filter (e.g. 'error' for errors only, 'warning' for errors + warnings)."
                    },
                    "language": { "type": "string", "description": "Optional language hint (e.g. 'rust', 'typescript', 'python', 'go')." }
                }
            }
        }),
        json!({
            "name": "lsp_hover",
            "description": "Returns type signature and documentation hover info from the host's pooled language server at a 1-based line and column.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional workspace root directory." },
                    "path": { "type": "string", "description": "File path inside the workspace." },
                    "line": { "type": "integer", "minimum": 1, "description": "1-based line number." },
                    "col": { "type": "integer", "minimum": 1, "description": "1-based column number." }
                },
                "required": ["path", "line", "col"]
            }
        }),
        json!({
            "name": "lsp_definition",
            "description": "Resolves go-to-definition location(s) from the host's pooled language server at a 1-based line and column.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional workspace root directory." },
                    "path": { "type": "string", "description": "File path inside the workspace." },
                    "line": { "type": "integer", "minimum": 1, "description": "1-based line number." },
                    "col": { "type": "integer", "minimum": 1, "description": "1-based column number." }
                },
                "required": ["path", "line", "col"]
            }
        }),
        json!({
            "name": "lsp_references",
            "description": "Finds semantic references to the symbol at a 1-based line and column via the host's pooled language server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional workspace root directory." },
                    "path": { "type": "string", "description": "File path inside the workspace." },
                    "line": { "type": "integer", "minimum": 1, "description": "1-based line number." },
                    "col": { "type": "integer", "minimum": 1, "description": "1-based column number." },
                    "include_declaration": { "type": "boolean", "description": "Whether to include the symbol declaration (default true)." }
                },
                "required": ["path", "line", "col"]
            }
        }),
        json!({
            "name": "lsp_symbols",
            "description": "Lists document outline symbols (when `path` is provided) or searches workspace symbols (`query`) using the host's pooled language server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Optional workspace root directory." },
                    "path": { "type": "string", "description": "Optional file path for document symbol outline." },
                    "query": { "type": "string", "description": "Optional symbol query string for workspace symbol search." },
                    "language": { "type": "string", "description": "Optional language hint when querying workspace symbols." }
                }
            }
        }),
    ]
}

/// Dispatches `lsp_*` MCP tools if `name` matches.
pub async fn try_call_lsp_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    match name {
        "lsp_diagnostics" => Some(handle_lsp_diagnostics(args, cwd, ctx).await),
        "lsp_hover" => Some(handle_lsp_hover(args, cwd, ctx).await),
        "lsp_definition" => Some(handle_lsp_definition(args, cwd, ctx).await),
        "lsp_references" => Some(handle_lsp_references(args, cwd, ctx).await),
        "lsp_symbols" => Some(handle_lsp_symbols(args, cwd, ctx).await),
        _ => None,
    }
}

fn require_lsp<'a>(
    ctx: &'a McpContext<'a>,
) -> Result<&'a std::sync::Arc<crate::lsp_manager::LspManager>, String> {
    ctx.lsp
        .ok_or_else(|| "host LSP manager is unavailable".to_owned())
}

fn require_path(args: &Value) -> Result<&str, String> {
    args.get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `path` argument".to_owned())
}

fn require_pos(args: &Value) -> Result<(u32, u32), String> {
    let line = args
        .get("line")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v >= 1)
        .ok_or_else(|| "missing or invalid 1-based `line` integer".to_owned())?;
    let col = args
        .get("col")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v >= 1)
        .ok_or_else(|| "missing or invalid 1-based `col` integer".to_owned())?;
    Ok((line, col))
}

async fn handle_lsp_diagnostics(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let lsp = require_lsp(ctx)?;
    let path = args.get("path").and_then(Value::as_str);
    let language = args.get("language").and_then(Value::as_str);
    let severity = args
        .get("severity")
        .and_then(Value::as_str)
        .and_then(LspSeverity::parse_filter);

    let snap = lsp.diagnostics(cwd, path, language, severity).await?;
    let summary = format_diagnostics_compact(&snap);
    serde_json::to_string_pretty(&json!({
        "available": snap.available,
        "language": snap.language,
        "server_name": snap.server_name,
        "total_errors": snap.total_errors,
        "total_warnings": snap.total_warnings,
        "truncated": snap.truncated,
        "summary": summary,
        "files": snap.files,
        "items": snap.items
    }))
    .map_err(|e| e.to_string())
}

async fn handle_lsp_hover(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let lsp = require_lsp(ctx)?;
    let path = require_path(args)?;
    let (line, col) = require_pos(args)?;
    let hover = lsp.hover(cwd, path, line, col).await?;
    serde_json::to_string_pretty(&json!({
        "found": hover.is_some(),
        "hover": hover
    }))
    .map_err(|e| e.to_string())
}

async fn handle_lsp_definition(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let lsp = require_lsp(ctx)?;
    let path = require_path(args)?;
    let (line, col) = require_pos(args)?;
    let locations = lsp.definition(cwd, path, line, col).await?;
    serde_json::to_string_pretty(&json!({
        "count": locations.len(),
        "locations": locations
    }))
    .map_err(|e| e.to_string())
}

async fn handle_lsp_references(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let lsp = require_lsp(ctx)?;
    let path = require_path(args)?;
    let (line, col) = require_pos(args)?;
    let include_declaration = args
        .get("include_declaration")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let locations = lsp
        .references(cwd, path, line, col, include_declaration)
        .await?;
    serde_json::to_string_pretty(&json!({
        "count": locations.len(),
        "locations": locations
    }))
    .map_err(|e| e.to_string())
}

async fn handle_lsp_symbols(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let lsp = require_lsp(ctx)?;
    let path = args.get("path").and_then(Value::as_str);
    let query = args.get("query").and_then(Value::as_str);
    let language = args.get("language").and_then(Value::as_str);
    let symbols = lsp.symbols(cwd, path, query, language).await?;
    serde_json::to_string_pretty(&json!({
        "count": symbols.len(),
        "symbols": symbols
    }))
    .map_err(|e| e.to_string())
}
