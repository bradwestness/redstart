//! Shared typed REST API client and JSON parsers for persistent Multi-Tab Private Shell
//! (`/api/pty/tabs*`) and cross-device E2EE handoff tokens.

use redstart_protocol::is_secure_pty_url;
use redstart_protocol::pty_status::{PtyTabSummary, sanitize_pty_label};
use reqwest::Method;
use serde_json::{Value, json};

use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, HttpRequestSpec, MAX_CONTROL_RESPONSE_BYTES, MAX_JSON_RESPONSE_BYTES,
    delete_discard_body, encode_path_segment, get_json_with_cap, request_bytes,
};

/// UniFFI-exported summary of a persistent/active host Private Shell PTY tab.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePtyTabSummary {
    pub session_id: String,
    pub label: String,
    pub shell: String,
    pub cwd: String,
    pub attached: bool,
    pub persistent: bool,
    pub foreground_process: Option<String>,
    pub program_status: Option<String>,
    pub status_detail: Option<String>,
    pub created_at_ms: u64,
    pub last_activity_ms: u64,
}

impl From<PtyTabSummary> for CorePtyTabSummary {
    fn from(tab: PtyTabSummary) -> Self {
        Self {
            session_id: tab.session_id,
            label: tab.label,
            shell: tab.shell,
            cwd: tab.cwd,
            attached: tab.attached,
            persistent: tab.persistent,
            foreground_process: tab.foreground_process,
            program_status: tab.program_status.map(|s| s.as_str().to_owned()),
            status_detail: tab.status_detail,
            created_at_ms: tab.created_at_ms,
            last_activity_ms: tab.last_activity_ms,
        }
    }
}

/// UniFFI-exported single-use cross-device handoff credential for attaching an existing PTY tab.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePtyHandoffToken {
    pub session_id: String,
    pub resume_token: String,
    pub label: String,
    pub shell: String,
    pub cwd: String,
    pub persistent: bool,
}

/// Sanitizes a user-chosen PTY tab label via `redstart-protocol`.
#[uniffi::export]
#[must_use]
pub fn core_sanitize_pty_label(raw: &str) -> Option<String> {
    sanitize_pty_label(raw)
}

/// Parses a `GET /api/pty/tabs` JSON response into typed [`CorePtyTabSummary`] items.
#[uniffi::export]
#[must_use]
pub fn core_parse_pty_tabs_json(raw_json: &str) -> Vec<CorePtyTabSummary> {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let Some(arr) = val.get("tabs").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| serde_json::from_value::<PtyTabSummary>(item.clone()).ok())
        .map(CorePtyTabSummary::from)
        .collect()
}

/// Lists all active/detached Private Shell tabs owned by the authenticated user.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_pty_tabs(
    ws_url: String,
    token: Option<String>,
) -> Option<Vec<CorePtyTabSummary>> {
    if !is_secure_pty_url(&ws_url) {
        return None;
    }
    let raw = get_json_with_cap(
        &ws_url,
        token.as_deref(),
        "/api/pty/tabs",
        "",
        DEFAULT_READ_TIMEOUT_MS,
        MAX_JSON_RESPONSE_BYTES,
    )?;
    Some(core_parse_pty_tabs_json(&raw))
}

/// Requests a short-lived, single-use cross-device handoff token for `session_id`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_request_pty_handoff(
    ws_url: String,
    token: Option<String>,
    session_id: String,
) -> Option<CorePtyHandoffToken> {
    if !is_secure_pty_url(&ws_url) {
        return None;
    }
    let sid = encode_path_segment(session_id.trim())?;
    let endpoint = format!("/api/pty/tabs/{sid}/handoff");
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::POST,
        endpoint: &endpoint,
        query_string: "",
        body: None,
        read_timeout_ms: DEFAULT_READ_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    Some(CorePtyHandoffToken {
        session_id: val.get("session_id")?.as_str()?.to_owned(),
        resume_token: val.get("resume_token")?.as_str()?.to_owned(),
        label: val
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("shell")
            .to_owned(),
        shell: val
            .get("shell")
            .and_then(Value::as_str)
            .unwrap_or("shell")
            .to_owned(),
        cwd: val
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        persistent: val
            .get("persistent")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Updates a Private Shell tab's user label and/or persistence flag.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_update_pty_tab(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    label: Option<String>,
    persistent: Option<bool>,
) -> Option<CorePtyTabSummary> {
    if !is_secure_pty_url(&ws_url) {
        return None;
    }
    let sid = encode_path_segment(session_id.trim())?;
    let endpoint = format!("/api/pty/tabs/{sid}");
    let body = json!({
        "label": label.as_deref().and_then(sanitize_pty_label),
        "persistent": persistent,
    })
    .to_string();
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::PATCH,
        endpoint: &endpoint,
        query_string: "",
        body: Some(&body),
        read_timeout_ms: DEFAULT_READ_TIMEOUT_MS,
        max_bytes: Some(MAX_CONTROL_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let parsed: PtyTabSummary = serde_json::from_slice(&bytes).ok()?;
    Some(CorePtyTabSummary::from(parsed))
}

/// Explicitly terminates a host Private Shell tab and zeroizes its RAM buffers.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_close_pty_tab(ws_url: String, token: Option<String>, session_id: String) -> bool {
    if !is_secure_pty_url(&ws_url) {
        return false;
    }
    let Some(sid) = encode_path_segment(session_id.trim()) else {
        return false;
    };
    let endpoint = format!("/api/pty/tabs/{sid}");
    delete_discard_body(
        &ws_url,
        token.as_deref(),
        &endpoint,
        DEFAULT_READ_TIMEOUT_MS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pty_tabs_json_and_blocks_insecure_urls() {
        let json = serde_json::json!({
            "tabs": [{
                "session_id": "tab-1",
                "label": "Build",
                "shell": "zsh",
                "cwd": "/repo",
                "attached": false,
                "persistent": true,
                "foreground_process": "cargo",
                "program_status": "needs_input",
                "status_detail": "Approve sudo",
                "created_at_ms": 1000,
                "last_activity_ms": 2000
            }]
        })
        .to_string();

        let tabs = core_parse_pty_tabs_json(&json);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].label, "Build");
        assert_eq!(tabs[0].program_status.as_deref(), Some("needs_input"));
        assert_eq!(tabs[0].status_detail.as_deref(), Some("Approve sudo"));
        assert!(tabs[0].persistent);

        assert!(core_fetch_pty_tabs("ws://192.168.1.10:9123".to_owned(), None).is_none());
        assert!(!core_close_pty_tab(
            "http://192.168.1.10:9123".to_owned(),
            None,
            "tab-1".to_owned()
        ));
    }
}
