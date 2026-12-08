use std::time::Duration;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use serde_json::{Value, json};

use crate::fleet_store::now_epoch_secs;
use crate::host_identity::current_host_identity;
use crate::mcp_hub_store::McpHubServerRecord;
use crate::mcp_ops::{PendingHumanOpPublic, PendingOpGuard};
use crate::server::RouterState;

const TOOL_APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn filter_tools_list_response(
    server: &McpHubServerRecord,
    payload: &Value,
    content_type: &str,
    resp_bytes: &mut Vec<u8>,
) {
    if !server.tool_allowlist.is_empty()
        && payload.get("method").and_then(Value::as_str) == Some("tools/list")
        && content_type.contains("application/json")
        && let Ok(mut json_resp) = serde_json::from_slice::<Value>(resp_bytes)
        && let Some(tools) = json_resp
            .get_mut("result")
            .and_then(|r| r.get_mut("tools"))
            .and_then(Value::as_array_mut)
    {
        tools.retain(|t| {
            t.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| server.tool_allowlist.iter().any(|allowed| allowed == name))
        });
        if let Ok(filtered) = serde_json::to_vec(&json_resp) {
            *resp_bytes = filtered;
        }
    }
}

fn extract_tool_call_name(payload: &Value) -> Option<&str> {
    (payload.get("method").and_then(Value::as_str) == Some("tools/call")).then(|| {
        payload
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    })
}

pub(crate) fn check_tool_allowlist(
    server: &McpHubServerRecord,
    payload: &Value,
) -> Result<(), Response> {
    let Some(tool_name) = extract_tool_call_name(payload) else {
        return Ok(());
    };
    if !server.tool_allowlist.is_empty() && !server.tool_allowlist.iter().any(|a| a == tool_name) {
        return Err(mcp_jsonrpc_tool_error(
            payload.get("id"),
            &format!(
                "Tool `{tool_name}` on `{}` is blocked by Redstart MCP Hub allowlist.",
                server.name
            ),
        ));
    }
    Ok(())
}

pub(crate) async fn enforce_tool_policy(
    state: &RouterState,
    server: &McpHubServerRecord,
    payload: &Value,
) -> Result<bool, Response> {
    let Some(tool_name) = extract_tool_call_name(payload) else {
        return Ok(false);
    };
    check_tool_allowlist(server, payload)?;
    if !server
        .require_approval
        .iter()
        .any(|pat| pat == "*" || pat == tool_name)
    {
        return Ok(false);
    }
    if let Some(denied) = await_human_tool_approval(state, server, tool_name, payload).await {
        return Err(denied);
    }
    Ok(true)
}

async fn await_human_tool_approval(
    state: &RouterState,
    server: &McpHubServerRecord,
    tool_name: &str,
    payload: &Value,
) -> Option<Response> {
    let args_preview = payload
        .get("params")
        .and_then(|p| p.get("arguments"))
        .map_or_else(
            || "{}".to_owned(),
            |v| {
                let s = v.to_string();
                if s.len() > 220 {
                    format!("{}…", s.chars().take(220).collect::<String>())
                } else {
                    s
                }
            },
        );
    let now = now_epoch_secs();
    let expires_at =
        now.saturating_add(i64::try_from(TOOL_APPROVAL_TIMEOUT.as_secs()).unwrap_or(120));
    let draft = PendingHumanOpPublic {
        id: String::new(),
        kind: "homelab_op".to_owned(),
        input_kind: None,
        title: format!("Approve MCP tool: {} / {tool_name}", server.name),
        prompt: format!(
            "An agent requested `{tool_name}` on external MCP server `{}`.",
            server.name
        ),
        options: Vec::new(),
        op: Some("mcp_tool".to_owned()),
        target: Some(format!("{}:{tool_name}", server.id)),
        scope: Some("mcp-hub".to_owned()),
        reason: Some(format!("MCP Hub approval gate for {}", server.name)),
        command_preview: Some(format!("{tool_name}({args_preview})")),
        host_name: current_host_identity().host_name,
        created_at: now,
        expires_at,
    };
    let Ok((public, rx)) = state
        .pending_ops
        .register_with_timeout(draft, TOOL_APPROVAL_TIMEOUT)
    else {
        return Some(mcp_jsonrpc_tool_error(
            payload.get("id"),
            "Too many pending human approvals; retry shortly.",
        ));
    };
    let mut guard = PendingOpGuard::new(
        &state.pending_ops,
        &state.phone_action_tx,
        public.id.clone(),
    );
    let mut frame_params = serde_json::to_value(&public).unwrap_or_else(|_| json!({}));
    if let Some(obj) = frame_params.as_object_mut() {
        obj.insert("action".to_owned(), json!("homelab_op_approval"));
    }
    let _ = state.phone_action_tx.send(
        json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": frame_params
        })
        .to_string(),
    );

    let approved = if let Ok(Ok(resp)) = tokio::time::timeout(TOOL_APPROVAL_TIMEOUT, rx).await {
        guard.disarm();
        let _ = state.phone_action_tx.send(
            json!({
                "jsonrpc": "2.0",
                "method": "redstart/phone_action",
                "params": { "action": "human_op_resolved", "id": public.id }
            })
            .to_string(),
        );
        resp.approved
    } else {
        false
    };
    if !approved {
        return Some(mcp_jsonrpc_tool_error(
            payload.get("id"),
            &format!(
                "MCP tool `{tool_name}` on `{}` was denied or timed out.",
                server.name
            ),
        ));
    }
    None
}

pub(crate) fn mcp_jsonrpc_tool_error(id: Option<&Value>, message: &str) -> Response {
    let body = json!({
        "jsonrpc": "2.0",
        "id": id.cloned().unwrap_or(Value::Null),
        "result": {
            "content": [{ "type": "text", "text": message }],
            "isError": true
        }
    });
    Json(body).into_response()
}

pub(crate) fn mcp_tool_error_or_502(payload: &Value, message: &str) -> Response {
    if payload.get("id").is_some() {
        mcp_jsonrpc_tool_error(payload.get("id"), message)
    } else {
        (StatusCode::BAD_GATEWAY, Json(json!({"error": message}))).into_response()
    }
}
