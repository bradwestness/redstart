//! Host B permission guard for remote-workspace sessions: decides whether a
//! `session/request_permission` frame is an exempt `redstart-remote-ws` (`ws_*`) call or a
//! local-host tool call that must be auto-denied.
//!
//! Agents sanitize MCP server names differently (`redstart-remote-ws`, `redstart_remote_ws`),
//! and some (e.g. `omp`) expose MCP tools as CLI shims run through `bash`. Labels are therefore
//! normalized (`-` ≡ `_`, case-insensitive) and shim invocations are accepted only when the
//! whole command is a single shim call with no shell metacharacters outside of quotes.

use serde_json::Value;

use crate::remote_tunnel_proto::{REMOTE_WS_MCP_NAME, is_known_ws_tool};

/// Returns `true` when `raw` names exactly one `redstart-remote-ws` tool.
#[must_use]
pub fn is_exact_remote_ws_tool_label(raw: &str) -> bool {
    let norm = raw.trim().to_ascii_lowercase().replace('-', "_");
    if is_known_ws_tool(&norm) {
        return true;
    }
    let server = REMOTE_WS_MCP_NAME.replace('-', "_");
    let prefixes = [
        format!("mcp__{server}__"),
        format!("mcp__{server}_"),
        format!("{server}/"),
        format!("{server}:"),
        format!("{server}."),
    ];
    prefixes
        .iter()
        .any(|pfx| norm.strip_prefix(pfx).is_some_and(is_known_ws_tool))
}

/// Returns `true` when `command` is a single shell-safe invocation of a `ws_*` shim: the first
/// word is an exact remote-ws tool label and nothing outside quotes can chain, redirect, or
/// substitute another command.
#[must_use]
pub fn is_single_ws_shim_command(command: &str) -> bool {
    let command = command.trim();
    let Some(first) = command.split_whitespace().next() else {
        return false;
    };
    is_exact_remote_ws_tool_label(first) && is_shell_inert(command)
}

/// Characters that are never safe outside quotes (control operators, redirects, expansions,
/// globs, escapes, comments, history).
const UNQUOTED_FORBIDDEN: &str = ";&|<>`$(){}\\\n\r\0#~*?[]!";
/// Characters that still trigger expansion or escapes inside double quotes.
const DOUBLE_QUOTED_FORBIDDEN: &str = "$`\\\n\r\0";

/// Conservative quote-aware scan: rejects control operators, redirects, expansions and escapes.
fn is_shell_inert(command: &str) -> bool {
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        quote = match (quote, ch) {
            (Some(q), c) if c == q => None,
            (Some('\''), _) => quote,
            (Some(_), c) if DOUBLE_QUOTED_FORBIDDEN.contains(c) => return false,
            (Some(_), _) => quote,
            (None, '\'' | '"') => Some(ch),
            (None, c) if UNQUOTED_FORBIDDEN.contains(c) => return false,
            (None, _) => None,
        };
    }
    quote.is_none()
}

/// `true` when the permission request should be auto-cancelled on Host B.
#[must_use]
pub fn should_auto_deny_local_host_permission(val: &Value) -> bool {
    let tool_call = val.get("params").and_then(|p| p.get("toolCall"));
    let name_candidate = tool_call
        .and_then(|tc| tc.get("toolName").or_else(|| tc.get("title")))
        .and_then(Value::as_str)
        .unwrap_or("");
    if is_exact_remote_ws_tool_label(name_candidate) {
        return false;
    }
    let shim_command = tool_call
        .and_then(|tc| tc.get("rawInput"))
        .and_then(|raw| raw.get("command"))
        .and_then(Value::as_str);
    if shim_command.is_some_and(is_single_ws_shim_command) {
        return false;
    }
    matches!(
        tool_call
            .and_then(|tc| tc.get("kind"))
            .and_then(Value::as_str),
        Some("execute" | "edit" | "delete" | "move")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn perm(kind: &str, title: &str, command: Option<&str>) -> Value {
        let mut tc = json!({ "kind": kind, "title": title });
        if let Some(cmd) = command {
            tc["rawInput"] = json!({ "command": cmd });
        }
        json!({ "method": "session/request_permission", "params": { "toolCall": tc } })
    }

    #[test]
    fn accepts_every_agent_label_spelling() {
        for label in [
            "ws_exec",
            "mcp__redstart-remote-ws__ws_exec",
            "mcp__redstart_remote_ws__ws_exec",
            "mcp__redstart_remote_ws_ws_exec",
            "MCP__Redstart_Remote_WS_ws_read",
            "redstart-remote-ws/ws_grep",
            "redstart_remote_ws:ws_glob",
            "redstart-remote-ws.ws_git_diff",
        ] {
            assert!(is_exact_remote_ws_tool_label(label), "{label}");
            assert!(
                !should_auto_deny_local_host_permission(&perm("execute", label, None)),
                "{label}"
            );
        }
    }

    #[test]
    fn rejects_lookalike_and_unknown_labels() {
        for label in [
            "",
            "bash",
            "ws_unknown",
            "mcp__other_server__ws_exec",
            "mcp__redstart_remote_ws__ws_exec_evil",
            "evil_redstart_remote_ws_ws_exec",
        ] {
            assert!(!is_exact_remote_ws_tool_label(label), "{label}");
        }
    }

    #[test]
    fn allows_single_shim_command_via_bash() {
        let cmd = "mcp__redstart_remote_ws_ws_exec --command 'cargo build && cargo test'";
        assert!(!should_auto_deny_local_host_permission(&perm(
            "execute",
            "bash",
            Some(cmd)
        )));
    }

    #[test]
    fn denies_chained_or_expanded_shim_commands() {
        for cmd in [
            "mcp__redstart_remote_ws_ws_exec --command ls && rm -rf ~",
            "mcp__redstart_remote_ws_ws_exec --command ls; rm x",
            "mcp__redstart_remote_ws_ws_exec --command ls | sh",
            "mcp__redstart_remote_ws_ws_exec --command $(rm x)",
            "mcp__redstart_remote_ws_ws_exec --command \"$(rm x)\"",
            "mcp__redstart_remote_ws_ws_exec --command `rm x`",
            "mcp__redstart_remote_ws_ws_exec > /etc/passwd",
            "mcp__redstart_remote_ws_ws_exec --command 'unterminated",
            "rm -rf / mcp__redstart_remote_ws_ws_exec",
            "bash -c mcp__redstart_remote_ws_ws_exec",
        ] {
            assert!(
                should_auto_deny_local_host_permission(&perm("execute", "bash", Some(cmd))),
                "{cmd}"
            );
        }
    }

    #[test]
    fn still_denies_plain_local_tools() {
        for kind in ["execute", "edit", "delete", "move"] {
            assert!(should_auto_deny_local_host_permission(&perm(
                kind,
                "bash",
                Some("ls")
            )));
        }
        assert!(!should_auto_deny_local_host_permission(&perm(
            "read",
            "Read file",
            None
        )));
    }
}
