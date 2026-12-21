//! Shared typed REST API client and JSON parsers for Dynamic Agent Panels
//! (`/api/sessions/{session_id}/panels*`).

use redstart_protocol::dynamic_panel::{
    SessionPanelRecord, is_valid_panel_id, normalize_sparkline_points,
};
use serde_json::{Value, json};

use super::panels_models::{
    CorePanelActionOutcome, CoreSessionPanel, CoreSparklinePoint, map_session_panel,
};
use crate::http_client::{
    DEFAULT_READ_TIMEOUT_MS, MAX_CONTROL_RESPONSE_BYTES, MAX_JSON_RESPONSE_BYTES,
    delete_discard_body, encode_path_segment, get_json_with_cap, percent_encode,
    post_json_with_cap,
};

/// Parses a `GET /api/sessions/{session_id}/panels` JSON response body into typed
/// [`CoreSessionPanel`] records using `redstart-protocol` deserialization.
#[uniffi::export]
#[must_use]
pub fn core_parse_session_panels_json(raw_json: &str) -> Vec<CoreSessionPanel> {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let Some(arr) = val.get("panels").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| serde_json::from_value::<SessionPanelRecord>(entry.clone()).ok())
        .map(map_session_panel)
        .collect()
}

/// Normalizes raw sparkline values into `[0.0, 1.0]` coordinates via `redstart-protocol`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_normalize_sparkline_points(values: Vec<f64>) -> Vec<CoreSparklinePoint> {
    normalize_sparkline_points(&values)
        .into_iter()
        .map(CoreSparklinePoint::from)
        .collect()
}

/// Fetches resolved dynamic panels (including live host bindings) for `session_id`.
/// Returns `None` on invalid inputs or transport/HTTP error.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_session_panels(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    cwd: Option<String>,
) -> Option<Vec<CoreSessionPanel>> {
    let sid = encode_path_segment(session_id.trim())?;
    let endpoint = format!("/api/sessions/{sid}/panels");
    let query = cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_default(|c| format!("cwd={}", percent_encode(c)));
    let raw = get_json_with_cap(
        &ws_url,
        token.as_deref(),
        &endpoint,
        &query,
        DEFAULT_READ_TIMEOUT_MS,
        MAX_JSON_RESPONSE_BYTES,
    )?;
    Some(core_parse_session_panels_json(&raw))
}

fn parse_action_outcome(panel_id: &str, raw_json: &str) -> CorePanelActionOutcome {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return CorePanelActionOutcome {
            ok: false,
            mode: "error".to_owned(),
            panel_id: panel_id.to_owned(),
            revision: None,
            prompt: None,
            command: None,
            error: Some("invalid server response".to_owned()),
        };
    };
    CorePanelActionOutcome {
        ok: val.get("ok").and_then(Value::as_bool).unwrap_or(false),
        mode: val
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("updated")
            .to_owned(),
        panel_id: val
            .get("panel_id")
            .and_then(Value::as_str)
            .unwrap_or(panel_id)
            .to_owned(),
        revision: val.get("revision").and_then(Value::as_u64),
        prompt: val
            .get("prompt")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        command: val
            .get("command")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        error: val
            .get("error")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    }
}

/// Toggles an interactive checklist item on a dynamic panel and persists it on `redstart-server`.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
#[uniffi::export]
#[must_use]
pub fn core_toggle_panel_checklist(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    panel_id: String,
    checklist_id: String,
    item_id: String,
    checked: bool,
    agent_id: Option<String>,
    cwd: Option<String>,
) -> Option<CorePanelActionOutcome> {
    let pid = panel_id.trim();
    if !is_valid_panel_id(pid) {
        return None;
    }
    let sid_enc = encode_path_segment(session_id.trim())?;
    let pid_enc = encode_path_segment(pid)?;
    let endpoint = format!("/api/sessions/{sid_enc}/panels/{pid_enc}/action");
    let body = json!({
        "kind": "toggle_checklist",
        "checklist_id": checklist_id.trim(),
        "item_id": item_id.trim(),
        "checked": checked,
        "agent_id": agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "cwd": cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    })
    .to_string();
    let raw = post_json_with_cap(
        &ws_url,
        token.as_deref(),
        &endpoint,
        &body,
        DEFAULT_READ_TIMEOUT_MS,
        MAX_CONTROL_RESPONSE_BYTES,
    )?;
    Some(parse_action_outcome(pid, &raw))
}

/// Invokes a declared panel button, picker, or text input action on `redstart-server`.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
#[uniffi::export]
#[must_use]
pub fn core_invoke_panel_action(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    panel_id: String,
    action_id: String,
    value: Option<String>,
    agent_id: Option<String>,
    cwd: Option<String>,
) -> Option<CorePanelActionOutcome> {
    let pid = panel_id.trim();
    if !is_valid_panel_id(pid) {
        return None;
    }
    let sid_enc = encode_path_segment(session_id.trim())?;
    let pid_enc = encode_path_segment(pid)?;
    let endpoint = format!("/api/sessions/{sid_enc}/panels/{pid_enc}/action");
    let body = json!({
        "kind": "invoke_action",
        "action_id": action_id.trim(),
        "value": value.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "agent_id": agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "cwd": cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    })
    .to_string();
    let raw = post_json_with_cap(
        &ws_url,
        token.as_deref(),
        &endpoint,
        &body,
        DEFAULT_READ_TIMEOUT_MS,
        MAX_CONTROL_RESPONSE_BYTES,
    )?;
    Some(parse_action_outcome(pid, &raw))
}

/// Dismisses/deletes a persisted dynamic panel from `session_id`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_dismiss_session_panel(
    ws_url: String,
    token: Option<String>,
    session_id: String,
    panel_id: String,
) -> bool {
    let pid = panel_id.trim();
    if !is_valid_panel_id(pid) {
        return false;
    }
    let Some(sid_enc) = encode_path_segment(session_id.trim()) else {
        return false;
    };
    let Some(pid_enc) = encode_path_segment(pid) else {
        return false;
    };
    let endpoint = format!("/api/sessions/{sid_enc}/panels/{pid_enc}");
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
    use crate::api::panels_models::CorePanelBlock;

    #[test]
    fn parses_session_panels_and_normalizes_sparklines() {
        let json = serde_json::json!({
            "session_id": "s1",
            "count": 1,
            "panels": [{
                "session_id": "s1",
                "panel_id": "bench",
                "title": "Bench",
                "icon": "gauge",
                "placement": "side",
                "sort_order": 0,
                "revision": 3,
                "updated_at": 1000,
                "live_binding": { "source": "host_stats", "refresh_secs": 15 },
                "blocks": [{
                    "type": "metrics",
                    "title": "Perf",
                    "items": [{
                        "label": "p99",
                        "value": "12ms",
                        "tone": "ok",
                        "sparkline": [10.0, 20.0, 50.0]
                    }]
                }],
                "live_blocks": []
            }]
        })
        .to_string();

        let panels = core_parse_session_panels_json(&json);
        assert_eq!(panels.len(), 1);
        assert_eq!(panels[0].panel_id, "bench");
        assert_eq!(panels[0].live_source.as_deref(), Some("host_stats"));
        assert_eq!(panels[0].live_refresh_secs, Some(15));
        match &panels[0].blocks[0] {
            CorePanelBlock::Metrics { items, .. } => {
                assert_eq!(items[0].sparkline_points.len(), 3);
                assert!((items[0].sparkline_points[1].y - 0.25).abs() < 1e-9);
            }
            other => panic!("unexpected block: {other:?}"),
        }
    }
}
