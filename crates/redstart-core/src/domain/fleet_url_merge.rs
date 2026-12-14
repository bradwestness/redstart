//! Shared Fleet URL normalization and hands-free spoken alert formatting helpers.

/// Converts a `ws://` or `wss://` URL into its corresponding `http://` or `https://` URL.
#[uniffi::export]
#[must_use]
pub fn core_to_web_url(ws_url: &str) -> String {
    let trimmed = ws_url.trim();
    if let Some(rest) = trimmed
        .get(..6)
        .filter(|p| p.eq_ignore_ascii_case("wss://"))
        .and_then(|_| trimmed.get(6..))
    {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed
        .get(..5)
        .filter(|p| p.eq_ignore_ascii_case("ws://"))
        .and_then(|_| trimmed.get(5..))
    {
        format!("http://{rest}")
    } else {
        trimmed.to_owned()
    }
}

/// Converts an `http(s)://` or `ws(s)://` URL into a normalized WebSocket base URL,
/// stripping any trailing `/ui` UI mount suffix.
#[uniffi::export]
#[must_use]
pub fn core_to_ws_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let ws_scheme_url = if let Some(rest) = trimmed
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .and_then(|_| trimmed.get(8..))
    {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .and_then(|_| trimmed.get(7..))
    {
        format!("ws://{rest}")
    } else {
        trimmed.to_owned()
    };

    let Some(scheme_idx) = ws_scheme_url.find("://") else {
        return ws_scheme_url;
    };
    let Some(rel_slash) = ws_scheme_url[scheme_idx + 3..].find('/') else {
        return ws_scheme_url;
    };
    let path_start = scheme_idx + 3 + rel_slash;
    let prefix = &ws_scheme_url[..path_start];
    let raw_path = ws_scheme_url[path_start..].trim_end_matches('/');
    let clean_path = if raw_path.eq_ignore_ascii_case("/ui") {
        ""
    } else if raw_path.len() > 3
        && raw_path
            .get(raw_path.len() - 3..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("/ui"))
    {
        &raw_path[..raw_path.len() - 3]
    } else {
        raw_path
    };
    format!("{prefix}{clean_path}")
}

/// Formats a concise spoken hands-free notification for a fleet attention item.
#[uniffi::export]
#[must_use]
pub fn core_format_hands_free_alert(host_name: &str, agent_label: &str, kind_wire: &str) -> String {
    let hint = match kind_wire.trim().to_ascii_lowercase().as_str() {
        "permission" => "needs approval",
        "elicitation" => "needs your input",
        "interrupted_run" => "had an interrupted run",
        "parked_wait" => "is waiting on a durable task",
        _ => "finished a turn",
    };
    format!("On {host_name}, {agent_label} {hint}.")
}
