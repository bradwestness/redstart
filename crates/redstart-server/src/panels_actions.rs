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
    let agent_id = resolve_callback_agent(state, db, req_agent_id).await;
    let cwd = resolve_callback_cwd(state, db, req_cwd).await;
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

async fn resolve_callback_agent(
    state: &RouterState,
    db: &ServerDb,
    explicit: Option<&str>,
) -> String {
    if let Some(a) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return a.to_owned();
    }
    if let Ok(st) = db.get_client_state().await
        && let Some(active) = st.active_agent_id.filter(|s| !s.trim().is_empty())
    {
        return active;
    }
    state.app.registry.default_id().to_owned()
}

async fn resolve_callback_cwd(
    state: &RouterState,
    db: &ServerDb,
    explicit: Option<&str>,
) -> String {
    if let Some(c) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return c.to_owned();
    }
    if let Ok(st) = db.get_client_state().await
        && let Some(active) = st.active_cwd.filter(|s| !s.trim().is_empty())
    {
        return active;
    }
    state
        .app
        .registry
        .default_cwd
        .as_deref()
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
        .to_string_lossy()
        .into_owned()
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

    let callback_agent_id = resolve_callback_agent(state, db, req.agent_id.as_deref()).await;
    let callback_cwd = resolve_callback_cwd(state, db, req.cwd.as_deref()).await;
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

fn dispatch_suggest_terminal(
    state: &RouterState,
    stored: &StoredSessionPanel,
    action: &redstart_protocol::dynamic_panel::PanelAction,
    cmd: &str,
    cwd: Option<&str>,
) -> Response {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "suggest_terminal_command",
            "command": cmd,
            "reason": format!("Panel: {} — {}", stored.spec.title, action.label),
            "cwd": cwd
        }
    })
    .to_string();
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
        "command": cmd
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
        return dispatch_suggest_terminal(state, &stored, action, cmd, req.cwd.as_deref());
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
