//! One-way `suggest_terminal_command` MCP tool handing off a sanitized command to the human's
//! Private Shell UI for manual review and confirmation.
//!
//! Never executes commands, never attaches to a PTY, and never leaks terminal output back to agents.

use serde_json::{Value, json};
use tracing::info;

use crate::mcp::McpContext;

const MAX_REASON_CHARS: usize = 240;
const MAX_CWD_CHARS: usize = 1024;

/// JSON Schema definition for `suggest_terminal_command`.
#[must_use]
pub fn tool_definition() -> Value {
    json!({
        "name": "suggest_terminal_command",
        "description": "Suggests a shell command for the human to review and manually run inside Redstart's end-to-end encrypted, agent-blind Private Shell (for secret/interactive tasks like `gh auth login`, `ssh`, `sudo`, `keytool`, or editing credentials). Strictly one-way: control characters and newlines are stripped, the command is NEVER auto-executed, and no terminal output is ever returned to the agent.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Single-line shell command to suggest (max 2048 chars; control characters, newlines, and bidi overrides are stripped)."
                },
                "reason": {
                    "type": "string",
                    "description": "Optional short human-facing explanation of why this command is needed (max 240 chars)."
                },
                "cwd": {
                    "type": "string",
                    "description": "Optional working directory path to open the Private Shell in."
                }
            },
            "required": ["command"]
        }
    })
}

/// Sanitizes and dispatches a one-way `suggest_terminal_command` phone/browser action.
pub fn handle_suggest_terminal_command(
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let raw_cmd = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required `command` argument".to_owned())?;
    let command = redstart_protocol::sanitize_terminal_command(raw_cmd)
        .ok_or_else(|| "`command` must contain at least one printable character".to_owned())?;

    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .and_then(redstart_protocol::sanitize_terminal_command)
        .map(|s| s.chars().take(MAX_REASON_CHARS).collect::<String>());

    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .and_then(redstart_protocol::sanitize_terminal_command)
        .map(|s| s.chars().take(MAX_CWD_CHARS).collect::<String>());

    let mut params = serde_json::Map::new();
    params.insert(
        "action".to_owned(),
        Value::String("suggest_terminal_command".to_owned()),
    );
    params.insert("command".to_owned(), Value::String(command));
    if let Some(r) = &reason {
        params.insert("reason".to_owned(), Value::String(r.clone()));
    }
    if let Some(c) = &cwd {
        params.insert("cwd".to_owned(), Value::String(c.clone()));
    }
    let receivers =
        crate::mcp_context_binding::send_correlated_phone_action(ctx, Value::Object(params), false);
    info!(
        receivers,
        has_reason = reason.is_some(),
        has_cwd = cwd.is_some(),
        "Dispatched one-way MCP suggest_terminal_command action"
    );
    Ok(format!(
        "Suggested command sent to {receivers} connected client(s) for manual human review in Private Shell (not auto-executed; terminal output is private)."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::broadcast;

    fn test_ctx(tx: &broadcast::Sender<String>) -> McpContext<'_> {
        McpContext {
            default_cwd: std::path::Path::new("/tmp"),
            running_agents: vec![],
            phone_action_tx: tx,
            db: None,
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
    async fn sanitizes_controls_and_dispatches_one_way_suggestion() {
        let (tx, mut rx) = broadcast::channel(8);
        let ctx = test_ctx(&tx);

        let res = handle_suggest_terminal_command(
            &json!({
                "command": "gh auth login\r\nrm -rf /\x1b[31m\u{202E}",
                "reason": "Authenticate GitHub CLI\nprivately",
                "cwd": "/tmp/work\r\n"
            }),
            &ctx,
        )
        .expect("ok");
        assert!(res.contains("1 connected client"));

        let payload: Value = serde_json::from_str(&rx.recv().await.expect("rx")).expect("json");
        assert_eq!(payload["method"], "redstart/phone_action");
        assert_eq!(payload["params"]["action"], "suggest_terminal_command");
        let cmd = payload["params"]["command"].as_str().expect("cmd");
        assert!(!cmd.contains('\r') && !cmd.contains('\n') && !cmd.contains('\x1b'));
        assert!(!cmd.contains('\u{202E}'));
        assert_eq!(cmd, "gh auth loginrm -rf /[31m");
        assert_eq!(
            payload["params"]["reason"],
            "Authenticate GitHub CLIprivately"
        );
        assert_eq!(payload["params"]["cwd"], "/tmp/work");
    }

    #[test]
    fn rejects_empty_or_control_only_command() {
        let (tx, _rx) = broadcast::channel(4);
        let ctx = test_ctx(&tx);
        let err = handle_suggest_terminal_command(&json!({"command": "\r\n\x1b\t"}), &ctx)
            .expect_err("must reject");
        assert!(err.contains("printable"));
    }

    #[tokio::test]
    async fn stamps_correlated_session_id_onto_suggest_terminal_command() {
        let (tx, mut rx) = broadcast::channel(8);
        let mut ctx = test_ctx(&tx);
        ctx.correlation = Some(crate::mcp_context_tokens::McpCorrelationContext {
            run_id: String::new(),
            session_id: "sess-corr-99".to_owned(),
            agent_id: "codex".to_owned(),
            cwd: "/repo-b".to_owned(),
        });

        let res = handle_suggest_terminal_command(
            &json!({ "command": "gh auth status", "cwd": "/repo-b" }),
            &ctx,
        )
        .expect("ok");
        assert!(res.contains("1 connected client"));

        let payload: Value = serde_json::from_str(&rx.recv().await.expect("rx")).expect("json");
        assert_eq!(payload["params"]["action"], "suggest_terminal_command");
        assert_eq!(payload["params"]["sessionId"], "sess-corr-99");
        assert!(payload["params"].get("agentId").is_none());
    }
}
