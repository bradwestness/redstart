//! Host B loopback-only reverse workspace MCP endpoint (`POST /mcp/remote-ws/{mcp_token}`),
//! per-tunnel JSON-RPC ID rewriting + session ownership enforcement, and local-permission guard.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::agent::AgentHandle;
use crate::agent_mcp_inject::{
    McpTransport, build_mcp_server_entry, detect_mcp_transport, local_mcp_port,
};
use crate::auth::RequestAuth;
use crate::remote_tunnel_host_core::HostTunnelCore;
use crate::remote_tunnel_host_registry::{
    HostTunnelSession, MAX_PENDING_TUNNEL_REQS, PendingTunnelReq, RemoteTunnelHostRegistry,
};
use crate::remote_tunnel_proto::{
    REMOTE_WS_MCP_NAME, REMOTE_WS_SYSTEM_PROMPT, is_idempotent_ws_tool, is_known_ws_tool,
    remote_ws_tool_definitions,
};
use crate::server::{RouterState, has_proxy_headers, is_strict_loopback_host};

const WS_RPC_TIMEOUT: Duration = Duration::from_secs(130);
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_OWNED_SESSIONS_PER_TUNNEL: usize = 64;

/// Rewrites an inbound `AcpIn` frame for Host B's shared local `AgentHandle`:
/// - Enforces session ownership on session-scoped RPCs (`session/load`, `session/prompt`, etc.)
/// - Rewrites every request `id` to a unique per-tunnel wire ID (`rt-<prefix>-<seq>`) so
///   concurrent tunnels and local Host B clients can never collide or cross-leak responses.
/// - Mints a per-session loopback MCP token so multi-session remote workspaces on Host A
///   always route `ws_*` tool calls to the exact right repository `cwd`.
pub(crate) fn prepare_acp_in_for_host_agent(
    registry: &RemoteTunnelHostRegistry,
    session: &HostTunnelSession,
    line: String,
    cwd_label: &str,
) -> Option<(String, Option<String>)> {
    let Ok(mut val) = serde_json::from_str::<Value>(&line) else {
        return Some((line, None));
    };
    let orig_id = val.get("id").cloned();
    let method = val.get("method").and_then(Value::as_str).map(str::to_owned);

    if method.as_deref() == Some("initialize")
        && let Some(cached) = session.agent.cached_initialize_reply(&line)
    {
        session.core.push_acp_out(cached);
        return None;
    }

    // Enforce tunnel ownership on session-targeted RPCs (prevent hijacking local/other tunnels).
    if let Some(m) = method.as_deref()
        && matches!(
            m,
            "session/load"
                | "session/prompt"
                | "session/cancel"
                | "session/close"
                | "session/set_config_option"
        )
        && let Some(sid) = val
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        && !registry.is_session_owned_by(&session.tunnel_id, sid)
    {
        if let Some(req_id) = orig_id {
            let err = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32003, "message": "session not owned by this remote tunnel" }
            });
            if let Ok(raw) = serde_json::to_string(&err) {
                session.core.push_acp_out(raw);
            }
        }
        return None;
    }

    // Rewrite request `id` to a unique per-tunnel wire ID.
    let mut wire_id: Option<String> = None;
    let mut create_mcp_token: Option<String> = None;

    if let Some(m) = method.as_deref()
        && matches!(m, "session/new" | "session/load" | "session/fork")
        && let Some(params) = val.get_mut("params").and_then(Value::as_object_mut)
    {
        let existing_sid = params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let token = registry.issue_mcp_token(session, existing_sid);
        if matches!(m, "session/new" | "session/fork") {
            create_mcp_token = Some(token.clone());
        }
        params.insert(
            "cwd".to_owned(),
            Value::String(session.scratch_dir.to_string_lossy().into_owned()),
        );
        inject_remote_ws_mcp_into_params(params, session, &token, cwd_label, m == "session/new");
    }

    if let Some(orig) = orig_id
        && method.is_some()
    {
        let seq = session.req_seq.fetch_add(1, Ordering::Relaxed);
        let wid = format!("rt-{}-{seq}", session.wire_prefix);
        {
            let mut map = session
                .pending_reqs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if map.len() >= MAX_PENDING_TUNNEL_REQS
                && let Some(evict) = map.keys().next().cloned()
            {
                map.remove(&evict);
            }
            map.insert(
                wid.clone(),
                PendingTunnelReq {
                    orig_id: orig,
                    create_mcp_token,
                },
            );
        }
        val["id"] = Value::String(wid.clone());
        wire_id = Some(wid);
    }

    serde_json::to_string(&val).ok().map(|s| (s, wire_id))
}

fn inject_remote_ws_mcp_into_params(
    params: &mut serde_json::Map<String, Value>,
    session: &HostTunnelSession,
    mcp_token: &str,
    cwd_label: &str,
    append_prompt: bool,
) {
    let Some(port) = local_mcp_port() else {
        return;
    };
    let mcp_url = format!("http://127.0.0.1:{port}/mcp/remote-ws/{mcp_token}");
    let transport = session
        .agent
        .cached_initialize_value()
        .as_ref()
        .map_or(McpTransport::Http, detect_mcp_transport);
    let exe_path = std::env::current_exe().ok();
    let entry =
        build_mcp_server_entry(transport, REMOTE_WS_MCP_NAME, &mcp_url, exe_path.as_deref());

    let servers = params
        .entry("mcpServers")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = servers.as_array_mut() {
        arr.retain(|item| item.get("name").and_then(Value::as_str) != Some(REMOTE_WS_MCP_NAME));
        arr.push(entry);
    }

    if append_prompt {
        let hint = if cwd_label.is_empty() {
            REMOTE_WS_SYSTEM_PROMPT.to_owned()
        } else {
            format!("{REMOTE_WS_SYSTEM_PROMPT} Remote repository path label: `{cwd_label}`.")
        };
        let meta = params
            .entry("_meta")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(meta_obj) = meta.as_object_mut() {
            let rs = meta_obj
                .entry("redstart")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if let Some(rs_obj) = rs.as_object_mut() {
                let existing = rs_obj
                    .get("systemPromptAppend")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let merged = if existing.is_empty() {
                    hint
                } else {
                    format!("{existing}\n\n{hint}")
                };
                rs_obj.insert("systemPromptAppend".to_owned(), Value::String(merged));
            }
        }
    }
}

pub(crate) fn spawn_agent_stdout_forwarder(
    agent: AgentHandle,
    core: HostTunnelCore,
    registry: RemoteTunnelHostRegistry,
    tunnel_id: String,
    owned_sessions: Arc<Mutex<HashSet<String>>>,
    pending_reqs: Arc<Mutex<HashMap<String, PendingTunnelReq>>>,
) -> JoinHandle<()> {
    let mut rx = agent.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(frame) => {
                    let Ok(mut val) = serde_json::from_str::<Value>(&frame.line) else {
                        continue;
                    };
                    let method = val.get("method").and_then(Value::as_str);
                    if method.is_none()
                        && let Some(wid) = val.get("id").and_then(Value::as_str)
                    {
                        let matched = pending_reqs
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(wid);
                        if let Some(pending) = matched {
                            if let Some(tok) = pending.create_mcp_token
                                && let Some(sid) = val
                                    .get("result")
                                    .and_then(|r| r.get("sessionId"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                && registry.claim_session_owner(&tunnel_id, sid)
                            {
                                registry.bind_mcp_token_session(&tok, sid.to_owned());
                                let mut set = owned_sessions
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                if set.len() < MAX_OWNED_SESSIONS_PER_TUNNEL {
                                    set.insert(sid.to_owned());
                                }
                            }
                            val["id"] = pending.orig_id;
                            if let Ok(restored) = serde_json::to_string(&val) {
                                core.push_acp_out(restored);
                            }
                        }
                        continue;
                    }
                    let sid = val
                        .get("params")
                        .and_then(|p| p.get("sessionId"))
                        .and_then(Value::as_str);
                    let is_owned = sid.is_some_and(|s| {
                        owned_sessions
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .contains(s)
                    });
                    if !is_owned {
                        continue;
                    }
                    if method == Some("session/request_permission")
                        && should_auto_deny_local_host_permission(&val)
                        && let Some(req_id) = val.get("id")
                    {
                        let deny = json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "outcome": {
                                    "outcome": "cancelled",
                                    "reason": "Local host tools are disabled for remote-workspace sessions; use `redstart-remote-ws` (`ws_*`) tools instead."
                                }
                            }
                        });
                        if let Ok(line) = serde_json::to_string(&deny) {
                            let _ = agent.send_line(line).await;
                        }
                        continue;
                    }
                    core.push_acp_out(frame.line);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn is_exact_remote_ws_tool_label(raw: &str) -> bool {
    let trimmed = raw.trim().to_ascii_lowercase();
    if is_known_ws_tool(&trimmed) {
        return true;
    }
    let prefixes = [
        format!("mcp__{REMOTE_WS_MCP_NAME}__"),
        format!("{REMOTE_WS_MCP_NAME}/"),
        format!("{REMOTE_WS_MCP_NAME}:"),
        format!("{REMOTE_WS_MCP_NAME}."),
    ];
    prefixes
        .iter()
        .any(|pfx| trimmed.strip_prefix(pfx).is_some_and(is_known_ws_tool))
}

fn should_auto_deny_local_host_permission(val: &Value) -> bool {
    let tool_call = val.get("params").and_then(|p| p.get("toolCall"));
    let name_candidate = tool_call
        .and_then(|tc| tc.get("toolName").or_else(|| tc.get("title")))
        .and_then(Value::as_str)
        .unwrap_or("");
    if is_exact_remote_ws_tool_label(name_candidate) {
        return false;
    }
    matches!(
        tool_call
            .and_then(|tc| tc.get("kind"))
            .and_then(Value::as_str),
        Some("execute" | "edit" | "delete" | "move")
    )
}

pub(crate) async fn remote_ws_mcp_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(mcp_token): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let is_direct_loopback =
        auth.peer_is_loopback && is_strict_loopback_host(&headers) && !has_proxy_headers(&headers);
    if !is_direct_loopback {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((session, bound_sid)) = state.remote_tunnels.resolve_mcp_token(&mcp_token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    let id = payload.get("id").cloned();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    let response = match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": REMOTE_WS_MCP_NAME, "version": env!("CARGO_PKG_VERSION") }
            }
        })),
        "notifications/initialized" => None,
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": { "tools": remote_ws_tool_definitions() }
        })),
        "tools/call" => Some(handle_remote_ws_tool_call(&session, bound_sid, id, &payload).await),
        _ => id.map(|req_id| {
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            })
        }),
    };

    match response {
        Some(resp) => Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

async fn handle_remote_ws_tool_call(
    session: &HostTunnelSession,
    bound_sid: Option<String>,
    id: Option<Value>,
    payload: &Value,
) -> Value {
    let params = payload.get("params").cloned().unwrap_or(Value::Null);
    let tool = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let result = if is_known_ws_tool(&tool) {
        let idempotent = is_idempotent_ws_tool(&tool);
        let outcome = session
            .core
            .call_ws_rpc(bound_sid, tool, args, idempotent, WS_RPC_TIMEOUT)
            .await;
        if outcome.ok {
            let text = outcome
                .content
                .get("text")
                .and_then(Value::as_str)
                .map_or_else(|| outcome.content.to_string(), ToOwned::to_owned);
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": outcome.content,
                "isError": false
            })
        } else {
            json!({
                "content": [{
                    "type": "text",
                    "text": outcome.error.unwrap_or_else(|| "remote workspace tool failed".to_owned())
                }],
                "isError": true
            })
        }
    } else {
        json!({
            "content": [{ "type": "text", "text": format!("unknown tool: {tool}") }],
            "isError": true
        })
    };
    json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result
    })
}
