//! Host B permission guard for remote-workspace sessions: decides whether a
//! `session/request_permission` frame is an exempt `redstart-remote-ws` (`ws_*`) call or a
//! local-host tool call that must be auto-denied.
//!
//! Agents sanitize MCP server names differently (`redstart-remote-ws`, `redstart_remote_ws`),
//! and some (e.g. `omp`) expose MCP tools as CLI shims run through `bash`. Labels are therefore
//! normalized (`-` ≡ `_`, case-insensitive) and shim invocations are accepted only when the
//! whole command is a single shim call with no shell metacharacters outside of quotes.

use serde_json::Value;

use crate::remote_tunnel_proto::{
    REMOTE_WS_MCP_NAME, is_known_ws_tool, remote_ws_tool_definitions,
};

/// Resolves `raw` to the exact `redstart-remote-ws` tool it names (e.g. `ws_exec`), if any.
#[must_use]
pub fn remote_ws_tool_name(raw: &str) -> Option<String> {
    let norm = raw.trim().to_ascii_lowercase().replace('-', "_");
    if is_known_ws_tool(&norm) {
        return Some(norm);
    }
    let server = REMOTE_WS_MCP_NAME.replace('-', "_");
    [
        format!("mcp__{server}__"),
        format!("mcp__{server}_"),
        format!("{server}/"),
        format!("{server}:"),
        format!("{server}."),
    ]
    .iter()
    .find_map(|pfx| norm.strip_prefix(pfx).filter(|t| is_known_ws_tool(t)))
    .map(str::to_owned)
}

/// Returns `true` when `raw` names exactly one `redstart-remote-ws` tool.
#[must_use]
pub fn is_exact_remote_ws_tool_label(raw: &str) -> bool {
    remote_ws_tool_name(raw).is_some()
}

/// Returns `true` when `command` is a single shell-safe invocation of a `ws_*` shim: the first
/// word is an exact remote-ws tool label and nothing outside quotes can chain, redirect, or
/// substitute another command.
#[must_use]
pub fn is_single_ws_shim_command(command: &str) -> bool {
    let command = command.trim_matches([' ', '\t']);
    let first = command.split([' ', '\t']).next().unwrap_or("");
    is_exact_remote_ws_tool_label(first) && is_shell_inert(command)
}

/// Characters that are never safe outside quotes (control operators, redirects, expansions,
/// globs, escapes, comments, history).
const UNQUOTED_FORBIDDEN: &str = ";&|<>`$(){}\\\n\r\0#~*?[]!";
/// Characters that still trigger expansion or escapes inside double quotes.
const DOUBLE_QUOTED_FORBIDDEN: &str = "$`\\\n\r\0";

/// Conservative quote-aware scan: rejects control operators, redirects, expansions, escapes,
/// control characters anywhere, and non-ASCII text outside quotes.
fn is_shell_inert(command: &str) -> bool {
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        if ch.is_control() && ch != '\t' {
            return false;
        }
        quote = match (quote, ch) {
            (Some(q), c) if c == q => None,
            (Some('\''), _) => quote,
            (Some(_), c) if DOUBLE_QUOTED_FORBIDDEN.contains(c) => return false,
            (Some(_), _) => quote,
            (None, '\'' | '"') => Some(ch),
            (None, c) if UNQUOTED_FORBIDDEN.contains(c) || !c.is_ascii() => return false,
            (None, _) => None,
        };
    }
    quote.is_none()
}

/// Declared `inputSchema.properties` keys for a `ws_*` tool.
fn ws_tool_argument_keys(tool: &str) -> Vec<String> {
    remote_ws_tool_definitions()
        .as_array()
        .into_iter()
        .flatten()
        .find(|def| def.get("name").and_then(Value::as_str) == Some(tool))
        .and_then(|def| def.pointer("/inputSchema/properties"))
        .and_then(Value::as_object)
        .map_or_else(Vec::new, |props| props.keys().cloned().collect())
}

/// Whether the reported `kind` is plausible for `tool` (absent is accepted: agents differ).
fn ws_kind_is_consistent(tool: &str, kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return true };
    match kind {
        "other" | "read" | "search" | "fetch" | "think" => true,
        "edit" => matches!(tool, "ws_edit" | "ws_write" | "ws_exec"),
        "execute" => matches!(tool, "ws_exec" | "ws_git_status" | "ws_git_diff"),
        _ => false,
    }
}

/// A call labelled as a `ws_*` tool is exempt only if its `kind` and `rawInput` shape both match
/// the real tool: a local `Bash`/`Edit` call whose model-controlled title merely says `ws_exec`
/// (extra `description`, `file_path`, `old_string`… arguments, or an edit/execute kind the named
/// tool cannot have) is still a local-host call.
fn ws_labelled_call_is_genuine(tool: &str, tool_call: &Value) -> bool {
    let kind = tool_call.get("kind").and_then(Value::as_str);
    if !ws_kind_is_consistent(tool, kind) {
        return false;
    }
    match tool_call.get("rawInput") {
        None | Some(Value::Null) => true,
        Some(Value::Object(args)) => {
            let allowed = ws_tool_argument_keys(tool);
            args.keys().all(|k| allowed.contains(k))
        }
        Some(_) => false,
    }
}

/// `true` for permission kinds that cannot touch the local host (plan-mode switches, thoughts)
/// and carry no command/path arguments.
fn is_host_neutral_request(tool_call: &Value) -> bool {
    let neutral_kind = matches!(
        tool_call.get("kind").and_then(Value::as_str),
        Some("switch_mode" | "think")
    );
    let raw = tool_call.get("rawInput");
    let has_host_args = ["command", "path", "file_path", "cmd", "script"]
        .iter()
        .any(|k| raw.is_some_and(|r| r.get(k).is_some()));
    neutral_kind && !has_host_args
}

/// `true` when the permission request should be auto-cancelled on Host B.
///
/// Fails closed: on an owned remote-workspace session every request is denied unless it is a
/// genuine `ws_*` MCP call, a single inert `ws_*` shim command, or a host-neutral request.
#[must_use]
pub fn should_auto_deny_local_host_permission(val: &Value) -> bool {
    let Some(tool_call) = val.get("params").and_then(|p| p.get("toolCall")) else {
        return true;
    };
    let name_candidate = tool_call
        .get("toolName")
        .or_else(|| tool_call.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(tool) = remote_ws_tool_name(name_candidate) {
        return !ws_labelled_call_is_genuine(&tool, tool_call);
    }
    let shim_command = tool_call
        .get("rawInput")
        .and_then(|raw| raw.get("command"))
        .and_then(Value::as_str);
    if shim_command.is_some_and(is_single_ws_shim_command) {
        return false;
    }
    !is_host_neutral_request(tool_call)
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
                !should_auto_deny_local_host_permission(&perm("other", label, None)),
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
    }

    #[test]
    fn fails_closed_for_unmodelled_kinds_and_missing_toolcall() {
        for kind in ["read", "other", "fetch", "search", "bogus"] {
            assert!(
                should_auto_deny_local_host_permission(&perm(kind, "Read file", None)),
                "{kind}"
            );
        }
        let no_kind = json!({ "params": { "toolCall": { "title": "bash",
            "rawInput": { "command": "rm -rf ~/x" } } } });
        assert!(should_auto_deny_local_host_permission(&no_kind));
        assert!(should_auto_deny_local_host_permission(
            &json!({ "params": {} })
        ));
        assert!(!should_auto_deny_local_host_permission(&perm(
            "switch_mode",
            "Exit plan mode",
            None
        )));
        assert!(should_auto_deny_local_host_permission(&perm(
            "switch_mode",
            "x",
            Some("rm -rf /")
        )));
    }

    #[test]
    fn spoofed_ws_label_on_local_call_is_denied() {
        let spoof = |tc: Value| {
            should_auto_deny_local_host_permission(&json!({ "params": { "toolCall": tc } }))
        };
        // Local Bash: extra `description` argument not in the ws_exec schema.
        assert!(spoof(json!({ "kind": "execute", "title": "ws_exec",
            "rawInput": { "command": "rm -rf ~", "description": "x" } })));
        // Local Edit spoofing ws_exec / ws_read labels.
        assert!(spoof(json!({ "kind": "edit", "toolName": "ws_read",
            "rawInput": { "file_path": "/etc/x", "old_string": "a", "new_string": "b" } })));
        assert!(spoof(json!({ "kind": "execute", "title": "ws_read",
            "rawInput": { "command": "ls" } })));
        assert!(spoof(json!({ "kind": "delete", "title": "ws_exec" })));
        assert!(spoof(json!({ "kind": "edit", "title": "ws_grep" })));
        assert!(spoof(json!({ "title": "ws_exec", "rawInput": "rm -rf /" })));
    }

    #[test]
    fn genuine_ws_calls_remain_exempt() {
        let ok = |tc: Value| {
            !should_auto_deny_local_host_permission(&json!({ "params": { "toolCall": tc } }))
        };
        assert!(ok(
            json!({ "kind": "execute", "title": "mcp__redstart_remote_ws__ws_exec",
            "rawInput": { "command": "cargo build && cargo test", "timeout_secs": 60 } })
        ));
        assert!(ok(json!({ "kind": "edit", "toolName": "ws_edit",
            "rawInput": { "path": "a.rs", "old_text": "a", "new_text": "b" } })));
        assert!(ok(
            json!({ "kind": "other", "title": "ws_read", "rawInput": { "path": "." } })
        ));
        assert!(ok(json!({ "title": "ws_git_status", "rawInput": {} })));
    }

    #[test]
    fn shim_rejects_unicode_and_control_whitespace() {
        for cmd in [
            "ws_exec\u{a0}--command x",
            "ws_exec --command 'a\u{b}b'",
            "ws_exec --command \u{ff1b}x",
            "ws_exec\u{b}--command x",
            "ws_exec --command x\u{1b}",
        ] {
            assert!(!is_single_ws_shim_command(cmd), "{cmd:?}");
        }
        assert!(is_single_ws_shim_command(
            "ws_exec\t--command 'caf\u{e9} && ls'"
        ));
    }
}
