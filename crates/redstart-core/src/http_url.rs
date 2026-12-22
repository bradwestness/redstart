//! URL validation, path-segment encoding, and candidate HTTP endpoint resolution for `redstart-core`.

use reqwest::Url;

/// Percent-encodes a single URI query value or path segment (RFC 3986 unreserved set).
pub(crate) fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Validates and percent-encodes a single URL path segment, rejecting empty, `.`, and `..`.
pub(crate) fn encode_path_segment(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    Some(percent_encode(trimmed))
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

pub(crate) fn has_forbidden_url_chars(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\' || is_bidi_control(c))
}

pub(crate) fn raw_authority_has_at(raw: &str) -> bool {
    let Some((_, after_scheme)) = raw.split_once("://") else {
        return true;
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let raw_authority = &after_scheme[..authority_end];
    raw_authority.is_empty() || raw_authority.contains('@')
}

fn has_unsafe_path_traversal(raw_path: &str) -> bool {
    if raw_path.is_empty() {
        return false;
    }
    if raw_path.contains("//") || raw_path.contains('\\') {
        return true;
    }
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%00") {
        return true;
    }
    let trimmed = raw_path.trim_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return true;
        }
        let decoded = seg.replace("%2e", ".").replace("%2E", ".");
        if decoded == "." || decoded == ".." {
            return true;
        }
    }
    false
}

fn raw_url_has_unsafe_authority_or_path(raw: &str) -> bool {
    let Some((_, after_scheme)) = raw.split_once("://") else {
        return true;
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let raw_authority = &after_scheme[..authority_end];
    if raw_authority.is_empty() || raw_authority.contains('@') {
        return true;
    }
    let rest = &after_scheme[authority_end..];
    if let Some(after_slash) = rest.strip_prefix('/') {
        let path_end = after_slash.find(['?', '#']).unwrap_or(after_slash.len());
        let raw_path = &rest[..=path_end];
        if has_unsafe_path_traversal(raw_path) {
            return true;
        }
    }
    false
}

fn split_trailing_agent_path(cur_path: &str) -> Option<&str> {
    if cur_path.ends_with("/acp") {
        return None;
    }
    let idx = cur_path.rfind("/acp/")?;
    let after = &cur_path[idx + 5..];
    if after.is_empty() || after.contains('/') {
        return None;
    }
    Some(&cur_path[..idx + 4])
}

/// Derives ordered candidate HTTP(S) URLs for `endpoint_path` from a Redstart `ws(s)://` URL.
#[uniffi::export]
#[must_use]
pub fn candidate_http_endpoints(ws_url: &str, endpoint_path: &str) -> Vec<String> {
    let trimmed = ws_url.trim();
    if trimmed.is_empty()
        || has_forbidden_url_chars(trimmed)
        || raw_url_has_unsafe_authority_or_path(trimmed)
    {
        return Vec::new();
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return Vec::new();
    };
    let http_scheme = match parsed.scheme() {
        "wss" => "https",
        "ws" => "http",
        _ => return Vec::new(),
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Vec::new();
    }
    let Some(host) = parsed.host_str() else {
        return Vec::new();
    };
    if host.is_empty() || has_unsafe_path_traversal(parsed.path()) {
        return Vec::new();
    }
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let clean_endpoint = if endpoint_path.starts_with('/') {
        endpoint_path.to_owned()
    } else {
        format!("/{endpoint_path}")
    };
    let cur_path = parsed.path().trim_end_matches('/');
    let acp_root = if let Some(prefix) = split_trailing_agent_path(cur_path) {
        prefix
    } else if let Some(stripped) = cur_path.strip_suffix("/ws") {
        stripped
    } else {
        cur_path
    };
    let stripped_root = acp_root.strip_suffix("/acp").unwrap_or(acp_root);
    let primary = format!("{http_scheme}://{authority}{acp_root}{clean_endpoint}");
    let fallback = format!("{http_scheme}://{authority}{stripped_root}{clean_endpoint}");
    if primary == fallback {
        vec![primary]
    } else {
        vec![primary, fallback]
    }
}

/// Derives a sibling WebSocket endpoint URL (e.g. `"/ws/vdisplay"`) from a host's base ACP/HTTP
/// URL, normalizing `https`/`http` to `wss`/`ws`, stripping queries/fragments, rejecting userinfo
/// and path traversal, and preserving any subpath prefix mounted before `/acp`, `/acp/{agent}`, or `/ws`.
pub(crate) fn derive_ws_endpoint_url(base_url: &str, ws_suffix: &str) -> Option<String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty()
        || has_forbidden_url_chars(trimmed)
        || raw_url_has_unsafe_authority_or_path(trimmed)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    let ws_scheme = match parsed.scheme() {
        "wss" | "https" => "wss",
        "ws" | "http" => "ws",
        _ => return None,
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str().filter(|h| !h.is_empty())?;
    if has_unsafe_path_traversal(parsed.path()) {
        return None;
    }
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let clean_suffix = if ws_suffix.starts_with('/') {
        ws_suffix.to_owned()
    } else {
        format!("/{ws_suffix}")
    };
    let cur_path = parsed.path().trim_end_matches('/');
    let derived_path = if cur_path.ends_with(&clean_suffix) {
        cur_path.to_owned()
    } else if cur_path.ends_with("/acp") {
        format!("{cur_path}{clean_suffix}")
    } else if let Some(acp_prefix) = split_trailing_agent_path(cur_path) {
        format!("{acp_prefix}{clean_suffix}")
    } else if let Some(stripped) = cur_path.strip_suffix("/ws") {
        format!("{stripped}{clean_suffix}")
    } else {
        format!("{cur_path}{clean_suffix}")
    };
    Some(format!("{ws_scheme}://{authority}{derived_path}"))
}

/// Validates that `raw` is a safe `ws://` or `wss://` URL without userinfo, whitespace,
/// bidirectional control characters, or path traversal segments.
pub(crate) fn is_valid_ws_url(raw: &str) -> bool {
    !candidate_http_endpoints(raw, "/").is_empty()
}
