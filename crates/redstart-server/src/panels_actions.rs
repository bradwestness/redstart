//! Interactive action & checklist toggle handlers for Dynamic Agent Panels.

use std::path::PathBuf;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use redstart_protocol::dynamic_panel::{
    PanelActionKind, find_action_in_spec, format_panel_action_prompt,
};
use serde::Deserialize;
use serde_json::json;
use tracing::info;

use crate::db::ServerDb;
use crate::db_panels::{
    AtomicChecklistToggleParams, ChecklistToggleError, StoredSessionPanel,
    broadcast_panels_changed, get_session_panel, toggle_session_panel_checklist_atomic,
};
use crate::prompt_queue_routes::broadcast_queue_state;
use crate::prompt_queue_store::{
    EnqueueError, EnqueuePromptInput, MAX_QUEUED_GLOBAL, MAX_QUEUED_PER_SESSION, build_queue_label,
    enqueue_prompt_bounded,
};
use crate::server::RouterState;

/// Request payload for `POST /api/sessions/{session_id}/panels/{panel_id}/action`.
#[derive(Debug, Deserialize)]
pub(crate) struct PanelActionRequest {
    pub kind: String,
    #[serde(default)]
    pub checklist_id: Option<String>,
    #[serde(default)]
    pub item_id: Option<String>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub action_id: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

/// Dispatches `toggle_checklist` or `invoke_action` for a persisted panel.
pub(crate) async fn dispatch_panel_action(
    state: &RouterState,
    db: &ServerDb,
    session_id: &str,
    panel_id: &str,
    req: &PanelActionRequest,
) -> Response {
    match req.kind.trim() {
        "toggle_checklist" => handle_toggle_checklist(state, db, session_id, panel_id, req).await,
        "invoke_action" => handle_invoke_action(state, db, session_id, panel_id, req).await,
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "unsupported action `kind` (expected `toggle_checklist` or `invoke_action`)"
            })),
        )
            .into_response(),
    }
}

fn enqueue_error_response(err: &EnqueueError) -> Response {
    let status = match err {
        EnqueueError::SessionLimitReached | EnqueueError::GlobalLimitReached => {
            StatusCode::TOO_MANY_REQUESTS
        }
        EnqueueError::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        EnqueueError::Db(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let msg = err
        .client_message()
        .unwrap_or("Failed enqueueing panel callback prompt.");
    (status, Json(json!({ "error": msg }))).into_response()
}

async fn enqueue_panel_callback(
    state: &RouterState,
    db: &ServerDb,
    session_id: &str,
    req_agent_id: Option<&str>,
    req_cwd: Option<&str>,
    prompt: &str,
) -> Result<(), EnqueueError> {
    let (agent_id, cwd) =
        resolve_callback_routing(state, db, session_id, req_agent_id, req_cwd).await;
    let blocks_json = json!([{ "type": "text", "text": prompt }]).to_string();
    let display_label = build_queue_label("", prompt, 0);
    enqueue_prompt_bounded(
        db.pool(),
        &EnqueuePromptInput {
            session_id,
            agent_id: &agent_id,
            cwd: &cwd,
            text: prompt,
            blocks_json: &blocks_json,
            display_label: &display_label,
            attachment_count: 0,
        },
        MAX_QUEUED_PER_SESSION,
        MAX_QUEUED_GLOBAL,
    )
    .await?;
    broadcast_queue_state(&state.phone_action_tx, db, session_id).await;
    state.prompt_queue.notify_change();
    Ok(())
}

fn first_non_empty<'a>(candidates: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    candidates
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

async fn resolve_callback_routing(
    state: &RouterState,
    db: &ServerDb,
    session_id: &str,
    explicit_agent: Option<&str>,
    explicit_cwd: Option<&str>,
) -> (String, String) {
    let meta = db.get_session_meta(session_id).await.ok().flatten();
    let client_state = db.get_client_state().await.ok();
    let active_matches = client_state
        .as_ref()
        .and_then(|st| st.active_session_id.as_deref())
        .map(str::trim)
        == Some(session_id.trim());
    let agent_id = first_non_empty([
        explicit_agent,
        meta.as_ref().and_then(|m| m.agent_id.as_deref()),
        active_matches
            .then(|| {
                client_state
                    .as_ref()
                    .and_then(|st| st.active_agent_id.as_deref())
            })
            .flatten(),
    ])
    .unwrap_or_else(|| state.app.registry.default_id().to_owned());
    let cwd = first_non_empty([
        explicit_cwd,
        meta.as_ref().and_then(|m| m.cwd.as_deref()),
        active_matches
            .then(|| {
                client_state
                    .as_ref()
                    .and_then(|st| st.active_cwd.as_deref())
            })
            .flatten(),
    ])
    .unwrap_or_else(|| {
        state
            .app
            .registry
            .default_cwd
            .as_deref()
            .map_or_else(|| PathBuf::from("."), PathBuf::from)
            .to_string_lossy()
            .into_owned()
    });
    (agent_id, cwd)
}

async fn handle_toggle_checklist(
    state: &RouterState,
    db: &ServerDb,
    session_id: &str,
    panel_id: &str,
    req: &PanelActionRequest,
) -> Response {
    let Some(checklist_id) = req
        .checklist_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing `checklist_id`" })),
        )
            .into_response();
    };
    let Some(item_id) = req
        .item_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing `item_id`" })),
        )
            .into_response();
    };
    let Some(checked) = req.checked else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing boolean `checked`" })),
        )
            .into_response();
    };

    let (callback_agent_id, callback_cwd) = resolve_callback_routing(
        state,
        db,
        session_id,
        req.agent_id.as_deref(),
        req.cwd.as_deref(),
    )
    .await;
    let params = AtomicChecklistToggleParams {
        session_id,
        panel_id,
        checklist_id,
        item_id,
        checked,
        callback_agent_id: &callback_agent_id,
        callback_cwd: &callback_cwd,
    };

    match toggle_session_panel_checklist_atomic(db.pool(), &params).await {
        Ok(outcome) => {
            broadcast_panels_changed(
                &state.phone_action_tx,
                session_id,
                Some(panel_id),
                "checklist_toggled",
            );
            if outcome.dispatched_prompt.is_some() {
                broadcast_queue_state(&state.phone_action_tx, db, session_id).await;
                state.prompt_queue.notify_change();
            }
            Json(json!({
                "ok": true,
                "mode": if outcome.dispatched_prompt.is_some() { "enqueued" } else { "updated" },
                "panel_id": panel_id,
                "revision": outcome.updated.revision,
                "checked": checked,
                "prompt": outcome.dispatched_prompt
            }))
            .into_response()
        }
        Err(ChecklistToggleError::NotFound) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "panel or checklist item not found" })),
        )
            .into_response(),
        Err(ChecklistToggleError::Enqueue(err)) => enqueue_error_response(&err),
        Err(ChecklistToggleError::Db(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

const MAX_SUGGEST_REASON_CHARS: usize = 240;
const MAX_SUGGEST_CWD_CHARS: usize = 1024;

fn build_suggest_terminal_frame(
    session_id: &str,
    panel_title: &str,
    action_label: &str,
    cmd: &str,
    cwd: Option<&str>,
) -> Option<(String, String)> {
    let command = redstart_protocol::sanitize_terminal_command(cmd)?;
    let reason = redstart_protocol::sanitize_terminal_command(&format!(
        "Panel: {panel_title} — {action_label}"
    ))
    .map(|s| s.chars().take(MAX_SUGGEST_REASON_CHARS).collect::<String>());
    let work_dir = cwd
        .and_then(redstart_protocol::sanitize_terminal_command)
        .map(|s| s.chars().take(MAX_SUGGEST_CWD_CHARS).collect::<String>());

    let mut params = serde_json::Map::new();
    params.insert(
        "action".to_owned(),
        serde_json::Value::String("suggest_terminal_command".to_owned()),
    );
    let trimmed_sid = session_id.trim();
    if !trimmed_sid.is_empty() {
        params.insert(
            "sessionId".to_owned(),
            serde_json::Value::String(trimmed_sid.to_owned()),
        );
    }
    params.insert(
        "command".to_owned(),
        serde_json::Value::String(command.clone()),
    );
    if let Some(reason) = reason {
        params.insert("reason".to_owned(), serde_json::Value::String(reason));
    }
    if let Some(work_dir) = work_dir {
        params.insert("cwd".to_owned(), serde_json::Value::String(work_dir));
    }
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": serde_json::Value::Object(params),
    })
    .to_string();
    Some((command, frame))
}

fn dispatch_suggest_terminal(
    state: &RouterState,
    stored: &StoredSessionPanel,
    action: &redstart_protocol::dynamic_panel::PanelAction,
    cmd: &str,
    cwd: Option<&str>,
) -> Response {
    let Some((clean_cmd, frame)) = build_suggest_terminal_frame(
        &stored.session_id,
        &stored.spec.title,
        &action.label,
        cmd,
        cwd,
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "suggested command must contain at least one printable character" })),
        )
            .into_response();
    };
    let _ = state.phone_action_tx.send(frame);
    info!(
        session_id = %stored.session_id,
        panel_id = %stored.spec.panel_id,
        action_id = %action.id,
        "Dispatched panel Private Shell suggestion"
    );
    Json(json!({
        "ok": true,
        "mode": "suggest_terminal",
        "panel_id": stored.spec.panel_id,
        "action_id": action.id,
        "command": clean_cmd
    }))
    .into_response()
}

async fn handle_invoke_action(
    state: &RouterState,
    db: &ServerDb,
    session_id: &str,
    panel_id: &str,
    req: &PanelActionRequest,
) -> Response {
    let Some(action_id) = req
        .action_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing `action_id`" })),
        )
            .into_response();
    };
    let stored = match get_session_panel(db.pool(), session_id, panel_id).await {
        Ok(Some(panel)) => panel,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "panel not found" })),
            )
                .into_response();
        }
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };

    let Some(action) = find_action_in_spec(&stored.spec, action_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "action not declared on panel" })),
        )
            .into_response();
    };

    if let Some(cmd) = action.suggest_command.as_deref() {
        let clean_req_cwd = req
            .cwd
            .as_deref()
            .and_then(redstart_protocol::sanitize_terminal_command);
        let (_, resolved_cwd) = resolve_callback_routing(
            state,
            db,
            session_id,
            req.agent_id.as_deref(),
            clean_req_cwd.as_deref(),
        )
        .await;
        return dispatch_suggest_terminal(state, &stored, action, cmd, Some(&resolved_cwd));
    }

    if action.kind == PanelActionKind::Pick {
        let chosen = req.value.as_deref().map_or_default(str::trim);
        if !action.options.iter().any(|opt| opt.value == chosen) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "selected option is not declared on this picker" })),
            )
                .into_response();
        }
    }

    let prompt = format_panel_action_prompt(
        &stored.spec.title,
        panel_id,
        action_id,
        &action.label,
        req.value.as_deref(),
    );
    if let Err(err) = enqueue_panel_callback(
        state,
        db,
        session_id,
        req.agent_id.as_deref(),
        req.cwd.as_deref(),
        &prompt,
    )
    .await
    {
        return enqueue_error_response(&err);
    }
    info!(
        session_id,
        panel_id, action_id, "Enqueued dynamic panel action callback"
    );
    Json(json!({
        "ok": true,
        "mode": "enqueued",
        "panel_id": panel_id,
        "action_id": action_id,
        "prompt": prompt
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn suggest_terminal_frame_includes_session_id_and_sanitizes_fields() {
        let (clean_cmd, frame) = build_suggest_terminal_frame(
            "sess-panel-7",
            "Deploy\nBoard",
            "Inspect\r\nLogs",
            "journalctl -u redstart\r\n\u{202E}",
            Some("/srv/app\r\n\x1b[31m"),
        )
        .expect("valid suggestion frame");
        assert_eq!(clean_cmd, "journalctl -u redstart");

        let parsed: Value = serde_json::from_str(&frame).expect("valid json");
        assert_eq!(parsed["method"], "redstart/phone_action");
        assert_eq!(parsed["params"]["action"], "suggest_terminal_command");
        assert_eq!(parsed["params"]["sessionId"], "sess-panel-7");
        assert_eq!(parsed["params"]["command"], "journalctl -u redstart");
        assert_eq!(parsed["params"]["cwd"], "/srv/app[31m");
        let reason = parsed["params"]["reason"].as_str().expect("reason");
        assert!(!reason.contains('\n') && !reason.contains('\r'));

        assert!(
            build_suggest_terminal_frame("sess-panel-7", "Title", "Label", "\r\n\x1b", None)
                .is_none()
        );
    }
}
