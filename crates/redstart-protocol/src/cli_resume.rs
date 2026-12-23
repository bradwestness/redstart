//! Canonical CLI terminal resume-command formatter shared across Web UI, server, and Android.
//!
//! When a user views or replies to a session owned by an external CLI/TUI process (or wants to
//! bounce back from Redstart into their local terminal), this module produces a shell-safe
//! command line for resuming that session in the agent's native CLI.

const MAX_SESSION_ID_LEN: usize = 256;

fn is_forbidden_session_id_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// Formats a shell-safe local terminal command for resuming `session_id` in `agent_id`'s native
/// CLI (e.g. `agy -r <id>`, `omp -r <id>`, `claude --resume <id>`).
///
/// Returns `None` for unknown agents, remote tunnel proxies (`remote_*`), empty inputs,
/// option-like session IDs starting with `-`, or session IDs containing control/BiDi characters
/// or exceeding safety bounds.
#[must_use]
pub fn format_cli_resume_command(agent_id: &str, session_id: &str) -> Option<String> {
    let raw_agent = agent_id.trim();
    let sid = session_id.trim();
    if raw_agent.is_empty()
        || sid.is_empty()
        || sid.starts_with('-')
        || sid.chars().count() > MAX_SESSION_ID_LEN
    {
        return None;
    }
    if sid.chars().any(is_forbidden_session_id_char) {
        return None;
    }

    let normalized_agent = raw_agent.to_ascii_lowercase();
    if normalized_agent.starts_with("remote_") {
        return None;
    }

    let quoted_sid = shell_quote_arg(sid);
    match normalized_agent.as_str() {
        "agy" => Some(format!("agy -r {quoted_sid}")),
        "omp" => Some(format!("omp -r {quoted_sid}")),
        "claude" | "claude-agent-acp" | "claude-code-acp" => {
            Some(format!("claude --resume {quoted_sid}"))
        }
        "codex" | "codex-acp" => Some(format!("codex resume {quoted_sid}")),
        "gemini" => Some(format!("gemini --resume {quoted_sid}")),
        "qwen" => Some(format!("qwen --resume {quoted_sid}")),
        "opencode" => Some(format!("opencode -s {quoted_sid}")),
        "goose" => Some(format!("goose session --resume --name {quoted_sid}")),
        _ => None,
    }
}

fn is_safe_unquoted_shell_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | ':' | '@' | '/')
}

fn shell_quote_arg(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(is_safe_unquoted_shell_char) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_known_local_agents() {
        assert_eq!(
            format_cli_resume_command("agy", "da9d34bc-c98d-454a-a48f-4ead4304b0c9").as_deref(),
            Some("agy -r da9d34bc-c98d-454a-a48f-4ead4304b0c9")
        );
        assert_eq!(
            format_cli_resume_command("OMP", "sess_123").as_deref(),
            Some("omp -r sess_123")
        );
        assert_eq!(
            format_cli_resume_command("claude", "abc-123").as_deref(),
            Some("claude --resume abc-123")
        );
        assert_eq!(
            format_cli_resume_command("claude-agent-acp", "abc-123").as_deref(),
            Some("claude --resume abc-123")
        );
        assert_eq!(
            format_cli_resume_command("codex", "thread_9").as_deref(),
            Some("codex resume thread_9")
        );
        assert_eq!(
            format_cli_resume_command("codex-acp", "thread_9").as_deref(),
            Some("codex resume thread_9")
        );
        assert_eq!(
            format_cli_resume_command("gemini", "gem-1").as_deref(),
            Some("gemini --resume gem-1")
        );
        assert_eq!(
            format_cli_resume_command("qwen", "q-42").as_deref(),
            Some("qwen --resume q-42")
        );
        assert_eq!(
            format_cli_resume_command("opencode", "oc:7").as_deref(),
            Some("opencode -s oc:7")
        );
        assert_eq!(
            format_cli_resume_command("goose", "g-1").as_deref(),
            Some("goose session --resume --name g-1")
        );
    }

    #[test]
    fn rejects_remote_unknown_empty_and_control_chars() {
        assert_eq!(format_cli_resume_command("remote_gpu_agy_1a2b", "s1"), None);
        assert_eq!(
            format_cli_resume_command("REMOTE_host_omp_abcd", "s1"),
            None
        );
        assert_eq!(format_cli_resume_command("custom-agent", "s1"), None);
        assert_eq!(format_cli_resume_command("", "s1"), None);
        assert_eq!(format_cli_resume_command("agy", "   "), None);
        assert_eq!(format_cli_resume_command("agy", "s1\nrm -rf /"), None);
        assert_eq!(format_cli_resume_command("agy", "s1\rwhoami"), None);
        assert_eq!(format_cli_resume_command("agy", "s1\x1b[31m"), None);
        assert_eq!(format_cli_resume_command("agy", "s1\u{2028}evil"), None);
        assert_eq!(format_cli_resume_command("agy", "s1\u{202E}evil"), None);
        assert_eq!(
            format_cli_resume_command("claude", "--dangerously-skip-permissions"),
            None
        );
        assert_eq!(
            format_cli_resume_command("codex", "--dangerously-bypass-approvals-and-sandbox"),
            None
        );
        assert_eq!(format_cli_resume_command("gemini", "--yolo"), None);
        assert_eq!(format_cli_resume_command("agy", "-r"), None);
        assert_eq!(format_cli_resume_command("agy", &"a".repeat(257)), None);
    }

    #[test]
    fn shell_quotes_metacharacters_and_single_quotes() {
        assert_eq!(
            format_cli_resume_command("agy", "foo bar; rm -rf /").as_deref(),
            Some("agy -r 'foo bar; rm -rf /'")
        );
        assert_eq!(
            format_cli_resume_command("omp", "it's$(evil)").as_deref(),
            Some("omp -r 'it'\\''s$(evil)'")
        );
    }
}
