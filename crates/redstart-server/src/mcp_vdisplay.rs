//! Opt-in guarded MCP tools for Sandboxed Virtual Browser Computer Use:
//! `desktop_list`, `desktop_open_url`, `desktop_screenshot`, `desktop_click`,
//! `desktop_type`, `desktop_scroll`, `desktop_key`, `desktop_request_human_takeover`,
//! and `desktop_close`.
//!
//! All tools operate strictly inside the isolated sandboxed virtual browser (never the user's
//! physical display) and are disabled by default unless `--enable-computer-use` is set.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use redstart_protocol::virtual_display::{
    DisplayInputEvent, DisplayPointerAction, DisplayReticle, MouseButton,
};
use serde_json::{Value, json};

use crate::mcp::McpContext;
use crate::vdisplay_handback::TakeoverCallbackContext;
use crate::vdisplay_manager::VirtualDisplayManager;

const RETICLE_TTL_MS: u32 = 1400;

/// Returns JSON Schema definitions for `desktop_*` MCP tools (empty unless computer use is enabled).
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn vdisplay_tool_definitions(computer_use_enabled: bool) -> Vec<Value> {
    if !computer_use_enabled {
        return Vec::new();
    }
    vec![
        json!({
            "name": "desktop_list",
            "description": "Lists active isolated sandboxed virtual browser sessions on this host along with their current URL, viewport size, and control mode.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "desktop_open_url",
            "description": "Opens an http://, https://, or about:blank URL inside an isolated sandboxed headless virtual browser (never touches the user's real desktop). Creates a new virtual browser if display_id is omitted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "http://, https://, or about:blank URL to open." },
                    "display_id": { "type": "string", "description": "Optional existing virtual display ID to navigate." },
                    "width": { "type": "integer", "description": "Optional viewport width in CSS pixels (320..2560, default 1280)." },
                    "height": { "type": "integer", "description": "Optional viewport height in CSS pixels (240..1600, default 800)." }
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "desktop_screenshot",
            "description": "Captures a fresh JPEG screenshot of the sandboxed virtual browser, returning both compact JSON metadata (display URL, title, dimensions, control mode) and a native MCP image content block.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID." },
                    "include_base64_in_text": { "type": "boolean", "description": "Legacy fallback: also include image_base64 inside the JSON text block (default false)." }
                },
                "required": ["display_id"]
            }
        }),
        json!({
            "name": "desktop_click",
            "description": "Clicks at viewport coordinates (x, y) inside the sandboxed virtual browser and shows an action reticle to live viewers. Blocked when human takeover or pause is active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID." },
                    "x": { "type": "number", "description": "Horizontal CSS pixel coordinate." },
                    "y": { "type": "number", "description": "Vertical CSS pixel coordinate." },
                    "button": { "type": "string", "enum": ["left", "middle", "right"], "description": "Mouse button (default 'left')." },
                    "double_click": { "type": "boolean", "description": "If true, dispatch a double click." },
                    "label": { "type": "string", "description": "Optional short label displayed next to the viewer action reticle." }
                },
                "required": ["display_id", "x", "y"]
            }
        }),
        json!({
            "name": "desktop_type",
            "description": "Types text into the currently focused element inside the sandboxed virtual browser. Blocked when human takeover or pause is active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID." },
                    "text": { "type": "string", "description": "Text to insert into the focused input." }
                },
                "required": ["display_id", "text"]
            }
        }),
        json!({
            "name": "desktop_scroll",
            "description": "Scrolls the sandboxed virtual browser viewport at (x, y) by (delta_x, delta_y). Blocked when human takeover or pause is active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID." },
                    "x": { "type": "number", "description": "Pointer X coordinate (default 640)." },
                    "y": { "type": "number", "description": "Pointer Y coordinate (default 400)." },
                    "delta_x": { "type": "number", "description": "Horizontal scroll delta (default 0)." },
                    "delta_y": { "type": "number", "description": "Vertical scroll delta (positive scrolls down)." }
                },
                "required": ["display_id", "delta_y"]
            }
        }),
        json!({
            "name": "desktop_key",
            "description": "Dispatches a keyboard key press (e.g. 'Enter', 'Tab', 'Escape', 'Backspace', 'ArrowDown') inside the sandboxed virtual browser. Blocked when human takeover or pause is active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID." },
                    "key": { "type": "string", "description": "Key name (e.g. 'Enter', 'Tab', 'Escape', 'Backspace', or single character)." },
                    "shift": { "type": "boolean" },
                    "ctrl": { "type": "boolean" },
                    "alt": { "type": "boolean" },
                    "meta": { "type": "boolean" }
                },
                "required": ["display_id", "key"]
            }
        }),
        json!({
            "name": "desktop_request_human_takeover",
            "description": "Switches the sandboxed virtual browser to human_control mode and notifies the user's connected Web UI / phone to complete a login, MFA, or CAPTCHA step directly. When the user clicks Hand Back, Redstart automatically delivers a follow-up message to this session so you can resume.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID." },
                    "reason": { "type": "string", "description": "Brief explanation of what needs user input (e.g. 'Sign in with 2FA')." },
                    "session_id": { "type": "string", "description": "Optional session ID to notify when the user hands control back; defaults to the calling/active session." }
                },
                "required": ["display_id", "reason"]
            }
        }),
        json!({
            "name": "desktop_close",
            "description": "Closes a sandboxed virtual browser session and deletes its temporary profile directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_id": { "type": "string", "description": "Target virtual display ID to close." }
                },
                "required": ["display_id"]
            }
        }),
    ]
}

fn text_block(res: Result<String, String>) -> Result<Vec<Value>, String> {
    res.map(|text| vec![json!({ "type": "text", "text": text })])
}

/// Dispatches `desktop_*` MCP tools if `name` matches, returning MCP content blocks.
pub async fn try_call_vdisplay_tool(
    name: &str,
    args: &Value,
    ctx: &McpContext<'_>,
) -> Option<Result<Vec<Value>, String>> {
    match name {
        "desktop_list" => Some(text_block(handle_desktop_list(ctx))),
        "desktop_open_url" => Some(text_block(handle_desktop_open_url(args, ctx).await)),
        "desktop_screenshot" => Some(handle_desktop_screenshot(args, ctx).await),
        "desktop_click" => Some(text_block(handle_desktop_click(args, ctx).await)),
        "desktop_type" => Some(text_block(handle_desktop_type(args, ctx).await)),
        "desktop_scroll" => Some(text_block(handle_desktop_scroll(args, ctx).await)),
        "desktop_key" => Some(text_block(handle_desktop_key(args, ctx).await)),
        "desktop_request_human_takeover" => {
            Some(text_block(handle_desktop_takeover(args, ctx).await))
        }
        "desktop_close" => Some(text_block(handle_desktop_close(args, ctx).await)),
        _ => None,
    }
}

fn require_vdisplay<'a>(ctx: &'a McpContext<'a>) -> Result<&'a VirtualDisplayManager, String> {
    let mgr = ctx
        .vdisplay
        .map(std::sync::Arc::as_ref)
        .ok_or_else(|| "virtual display manager unavailable".to_owned())?;
    if !mgr.computer_use_enabled() {
        return Err(
            "computer use is disabled on this host; start redstart-server with --enable-computer-use (or REDSTART_ENABLE_COMPUTER_USE=true)"
                .to_owned(),
        );
    }
    Ok(mgr)
}

fn require_display_id(args: &Value) -> Result<&str, String> {
    args.get("display_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `display_id` argument".to_owned())
}

fn handle_desktop_list(ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let sessions = mgr.list_sessions();
    serde_json::to_string_pretty(&json!({
        "computer_use_enabled": mgr.computer_use_enabled(),
        "sessions": sessions,
    }))
    .map_err(|e| e.to_string())
}

async fn handle_desktop_open_url(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `url` argument".to_owned())?;
    let display_id = args
        .get("display_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let width = args
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok());
    let height = args
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok());
    let summary = mgr.agent_open_url(display_id, url, width, height).await?;
    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
}

async fn handle_desktop_screenshot(
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<Vec<Value>, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let include_base64_in_text = args
        .get("include_base64_in_text")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (frame, summary) = mgr.agent_screenshot(id).await?;
    let encoded = BASE64.encode(&frame.payload);
    let mime = frame.format.mime_type();
    let meta = if include_base64_in_text {
        json!({
            "display": summary,
            "mime_type": mime,
            "width": frame.width,
            "height": frame.height,
            "image_base64": encoded,
        })
    } else {
        json!({
            "display": summary,
            "mime_type": mime,
            "width": frame.width,
            "height": frame.height,
            "bytes": frame.payload.len(),
        })
    };
    let meta_text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    Ok(vec![
        json!({ "type": "text", "text": meta_text }),
        json!({ "type": "image", "data": encoded, "mimeType": mime }),
    ])
}

async fn handle_desktop_click(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let x = args
        .get("x")
        .and_then(Value::as_f64)
        .ok_or_else(|| "missing required numeric `x` coordinate".to_owned())?;
    let y = args
        .get("y")
        .and_then(Value::as_f64)
        .ok_or_else(|| "missing required numeric `y` coordinate".to_owned())?;
    let button = match args.get("button").and_then(Value::as_str) {
        Some("middle") => MouseButton::Middle,
        Some("right") => MouseButton::Right,
        _ => MouseButton::Left,
    };
    let double = args
        .get("double_click")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let action = if double {
        DisplayPointerAction::DoubleClick
    } else {
        DisplayPointerAction::Click
    };
    let label = args
        .get("label")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let reticle = DisplayReticle {
        x,
        y,
        action: if double { "double_click" } else { "click" }.to_owned(),
        label,
        expires_ms: RETICLE_TTL_MS,
    };
    let summary = mgr
        .agent_action(
            id,
            DisplayInputEvent::Pointer {
                action,
                x,
                y,
                button,
            },
            Some(reticle),
        )
        .await?;
    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
}

async fn handle_desktop_type(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `text` argument".to_owned())?;
    let summary = mgr
        .agent_action(
            id,
            DisplayInputEvent::Text {
                text: text.to_owned(),
            },
            None,
        )
        .await?;
    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
}

async fn handle_desktop_scroll(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let x = args.get("x").and_then(Value::as_f64).unwrap_or(640.0);
    let y = args.get("y").and_then(Value::as_f64).unwrap_or(400.0);
    let delta_x = args.get("delta_x").and_then(Value::as_f64).unwrap_or(0.0);
    let delta_y = args
        .get("delta_y")
        .and_then(Value::as_f64)
        .ok_or_else(|| "missing required numeric `delta_y`".to_owned())?;
    let reticle = DisplayReticle {
        x,
        y,
        action: "scroll".to_owned(),
        label: Some(if delta_y >= 0.0 {
            "Scroll down".to_owned()
        } else {
            "Scroll up".to_owned()
        }),
        expires_ms: RETICLE_TTL_MS,
    };
    let summary = mgr
        .agent_action(
            id,
            DisplayInputEvent::Wheel {
                x,
                y,
                delta_x,
                delta_y,
            },
            Some(reticle),
        )
        .await?;
    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
}

async fn handle_desktop_key(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let key = args
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `key` argument".to_owned())?;
    let shift = args.get("shift").and_then(Value::as_bool).unwrap_or(false);
    let ctrl = args.get("ctrl").and_then(Value::as_bool).unwrap_or(false);
    let alt = args.get("alt").and_then(Value::as_bool).unwrap_or(false);
    let meta = args.get("meta").and_then(Value::as_bool).unwrap_or(false);
    let summary = mgr
        .agent_key_press(id, key.to_owned(), shift, ctrl, alt, meta)
        .await?;
    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
}

async fn resolve_takeover_callback_target(
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<Option<TakeoverCallbackContext>, String> {
    let explicit = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Fail closed when called via a cryptographically bound `/mcp/ctx/<token>` endpoint:
    // never let a correlated session spoof another session or fall through to client_state.
    if let Some(corr) = ctx.correlation.as_ref() {
        let sid = corr.session_id.trim();
        if sid.is_empty() || sid.starts_with("pending-") {
            return Ok(None);
        }
        if let Some(exp) = explicit
            && exp != sid
        {
            return Err(
                "explicit `session_id` does not match this correlated MCP session".to_owned(),
            );
        }
        return Ok(Some(TakeoverCallbackContext {
            session_id: sid.to_owned(),
            agent_id: (!corr.agent_id.trim().is_empty()).then(|| corr.agent_id.clone()),
            cwd: (!corr.cwd.trim().is_empty()).then(|| corr.cwd.clone()),
        }));
    }

    let Some(db) = ctx.db else {
        return Ok(None);
    };
    let st = db.get_client_state().await.ok();
    if let Some(exp) = explicit {
        if exp.len() > 256 || exp.chars().any(char::is_control) {
            return Err("invalid `session_id` argument".to_owned());
        }
        let matches_active = st
            .as_ref()
            .and_then(|s| s.active_session_id.as_deref())
            .map(str::trim)
            == Some(exp);
        let meta = db.get_session_meta(exp).await.ok().flatten();
        if !matches_active && meta.is_none() {
            return Err(format!("unknown `session_id` `{exp}`"));
        }
        return Ok(Some(TakeoverCallbackContext {
            session_id: exp.to_owned(),
            agent_id: meta.as_ref().and_then(|m| m.agent_id.clone()).or_else(|| {
                matches_active
                    .then(|| st.as_ref().and_then(|s| s.active_agent_id.clone()))
                    .flatten()
            }),
            cwd: meta.as_ref().and_then(|m| m.cwd.clone()).or_else(|| {
                matches_active
                    .then(|| st.as_ref().and_then(|s| s.active_cwd.clone()))
                    .flatten()
            }),
        }));
    }

    let Some(st) = st else {
        return Ok(None);
    };
    let Some(sid) = st
        .active_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    Ok(Some(TakeoverCallbackContext {
        session_id: sid.to_owned(),
        agent_id: st
            .active_agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        cwd: st
            .active_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
    }))
}

async fn handle_desktop_takeover(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("User input required");
    let target = resolve_takeover_callback_target(args, ctx).await?;
    let summary = mgr.agent_request_human_takeover(id, reason, target).await?;
    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
}

async fn handle_desktop_close(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let mgr = require_vdisplay(ctx)?;
    let id = require_display_id(args)?;
    let closed = mgr.agent_close_session(id).await?;
    serde_json::to_string_pretty(&json!({ "closed": closed, "display_id": id }))
        .map_err(|e| e.to_string())
}
