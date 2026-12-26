//! Typed classification of Redstart-specific raw JSON-RPC notifications
//! (`session/update` `_redstart_interactive_resolved` and `redstart/phone_action`).

use serde_json::Value;

/// Typed classification of Redstart-specific raw JSON-RPC notifications
/// (`session/update` `_redstart_interactive_resolved` and `redstart/phone_action`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CoreRawNotification {
    InteractiveResolved {
        session_id: String,
        kind: String,
        request_id_json: String,
        elicitation_id: Option<String>,
    },
    AttentionChanged,
    Notify {
        title: String,
        body: String,
        session_id: Option<String>,
        raw_agent_id: String,
    },
    TurnFinished {
        session_id: String,
        stop_reason: Option<String>,
    },
    TurnTelemetry {
        raw_params_json: String,
    },
    ActiveTurnsChanged {
        session_id: String,
    },
    RefreshSessions,
    SessionCatalogChanged {
        rev: u64,
        reason: String,
        agent_id: Option<String>,
        host_id: Option<String>,
        session_id: Option<String>,
        session_json: Option<String>,
    },
    RefreshSchedules,
    RefreshQueue {
        session_id: String,
    },
    QueuedDispatched {
        session_id: String,
        body: String,
        attachments_json: Option<String>,
    },
    SteerFailed {
        session_id: String,
        error: String,
    },
    RefreshState,
    SuggestTerminalCommand {
        command: String,
        reason: Option<String>,
        cwd: Option<String>,
        session_id: Option<String>,
    },
    PanelsChanged {
        session_id: String,
        panel_id: Option<String>,
        reason: String,
    },
    PtyTabsChanged {
        session_id: String,
        reason: String,
        status: Option<String>,
        detail: Option<String>,
        label: Option<String>,
        needs_attention: bool,
    },
    VirtualDisplayTakeover {
        display_id: String,
        title: String,
        body: String,
    },
    VirtualDisplayChanged {
        display_id: Option<String>,
    },
    PhoneBridge {
        raw_params_json: String,
    },
    Ignored,
}

fn opt_str(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    match obj.get(key) {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn opt_str_non_blank(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    match obj.get(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

pub(crate) struct ParsedInteractiveResolved {
    pub(crate) session_id: String,
    pub(crate) kind: String,
    pub(crate) numeric_request_id: Option<u64>,
    pub(crate) request_id_json: String,
    pub(crate) elicitation_id: Option<String>,
}

pub(crate) fn parse_interactive_resolved(
    obj: &serde_json::Map<String, Value>,
) -> Option<ParsedInteractiveResolved> {
    if opt_str(obj, "method") != "session/update" {
        return None;
    }
    let params = obj.get("params")?.as_object()?;
    let update = params.get("update")?.as_object()?;
    if opt_str(update, "sessionUpdate") != "_redstart_interactive_resolved" {
        return None;
    }
    let raw_req_id = update.get("requestId").filter(|v| !v.is_null());
    let (numeric_request_id, request_id_json) = match raw_req_id {
        Some(v) => (
            v.as_u64(),
            redstart_protocol::serialize_valid_jsonrpc_id(v)?,
        ),
        None => (None, String::new()),
    };
    let elicitation_id = opt_str_non_blank(update, "elicitationId").map(|s| s.trim().to_owned());
    if request_id_json.is_empty() && elicitation_id.is_none() {
        return None;
    }
    Some(ParsedInteractiveResolved {
        session_id: opt_str(params, "sessionId"),
        kind: opt_str(update, "kind"),
        numeric_request_id,
        request_id_json,
        elicitation_id,
    })
}

/// Classifies a raw ACP/Redstart JSON-RPC notification into a typed `CoreRawNotification`.
#[uniffi::export]
#[must_use]
pub fn core_classify_raw_notification(raw_json: &str) -> CoreRawNotification {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw_json) else {
        return CoreRawNotification::Ignored;
    };
    if let Some(resolved) = classify_interactive_resolved(&obj) {
        return resolved;
    }
    if opt_str(&obj, "method") != "redstart/phone_action" {
        return CoreRawNotification::Ignored;
    }
    let Some(params_val) = obj.get("params") else {
        return CoreRawNotification::Ignored;
    };
    let Some(params) = params_val.as_object() else {
        return CoreRawNotification::Ignored;
    };
    classify_phone_action(params, params_val)
}

fn classify_interactive_resolved(
    obj: &serde_json::Map<String, Value>,
) -> Option<CoreRawNotification> {
    let parsed = parse_interactive_resolved(obj)?;
    Some(CoreRawNotification::InteractiveResolved {
        session_id: parsed.session_id,
        kind: parsed.kind,
        request_id_json: parsed.request_id_json,
        elicitation_id: parsed.elicitation_id,
    })
}

fn classify_phone_action(
    params: &serde_json::Map<String, Value>,
    params_val: &Value,
) -> CoreRawNotification {
    let action = opt_str(params, "action");
    match action.as_str() {
        "attention_changed" => CoreRawNotification::AttentionChanged,
        "notify" => {
            if let Some(display_id) =
                opt_str_non_blank(params, "display_id").map(|s| s.trim().to_owned())
            {
                return CoreRawNotification::VirtualDisplayTakeover {
                    display_id,
                    title: opt_str_non_blank(params, "title")
                        .unwrap_or_else(|| "Virtual Browser Needs You".to_owned()),
                    body: opt_str(params, "body"),
                };
            }
            CoreRawNotification::Notify {
                title: opt_str_non_blank(params, "title").unwrap_or_else(|| "Redstart".to_owned()),
                body: opt_str(params, "body"),
                session_id: opt_str_non_blank(params, "sessionId"),
                raw_agent_id: opt_str(params, "agentId").trim().to_owned(),
            }
        }
        "vdisplay_changed" => {
            let display_id = params
                .get("display")
                .and_then(Value::as_object)
                .and_then(|d| opt_str_non_blank(d, "id"))
                .or_else(|| opt_str_non_blank(params, "display_id"))
                .map(|s| s.trim().to_owned());
            CoreRawNotification::VirtualDisplayChanged { display_id }
        }
        "turn_finished" => CoreRawNotification::TurnFinished {
            session_id: opt_str(params, "sessionId"),
            stop_reason: opt_str_non_blank(params, "stopReason"),
        },
        "turn_telemetry" => CoreRawNotification::TurnTelemetry {
            raw_params_json: params_val.to_string(),
        },
        "active_turns_changed" => CoreRawNotification::ActiveTurnsChanged {
            session_id: opt_str(params, "sessionId"),
        },
        "refresh_sessions" => CoreRawNotification::RefreshSessions,
        "session_catalog_changed" => CoreRawNotification::SessionCatalogChanged {
            rev: params.get("rev").and_then(Value::as_u64).unwrap_or(0),
            reason: opt_str_non_blank(params, "reason").unwrap_or_else(|| "unknown".to_owned()),
            agent_id: opt_str_non_blank(params, "agentId").map(|s| s.trim().to_owned()),
            host_id: opt_str_non_blank(params, "hostId").map(|s| s.trim().to_owned()),
            session_id: opt_str_non_blank(params, "sessionId").map(|s| s.trim().to_owned()),
            session_json: params
                .get("session")
                .filter(|v| v.is_object())
                .map(Value::to_string),
        },
        "refresh_schedules" => CoreRawNotification::RefreshSchedules,
        "refresh_queue" => CoreRawNotification::RefreshQueue {
            session_id: opt_str(params, "sessionId"),
        },
        "queued_dispatched" => CoreRawNotification::QueuedDispatched {
            session_id: opt_str(params, "sessionId"),
            body: opt_str_non_blank(params, "text")
                .unwrap_or_else(|| opt_str(params, "displayLabel")),
            attachments_json: params
                .get("attachments")
                .filter(|v| v.is_array())
                .map(Value::to_string),
        },
        "steer_failed" => CoreRawNotification::SteerFailed {
            session_id: opt_str(params, "sessionId"),
            error: opt_str_non_blank(params, "error")
                .unwrap_or_else(|| "Prompt could not be delivered.".to_owned()),
        },
        "refresh_state" => CoreRawNotification::RefreshState,
        "suggest_terminal_command" => classify_suggest_terminal_command(params),
        "panels_changed" => CoreRawNotification::PanelsChanged {
            session_id: opt_str(params, "session_id").trim().to_owned(),
            panel_id: opt_str_non_blank(params, "panel_id").map(|s| s.trim().to_owned()),
            reason: opt_str_non_blank(params, "reason").unwrap_or_else(|| "updated".to_owned()),
        },
        "pty_tabs_changed" => classify_pty_tabs_changed(params),
        _ => CoreRawNotification::PhoneBridge {
            raw_params_json: params_val.to_string(),
        },
    }
}

fn classify_suggest_terminal_command(
    params: &serde_json::Map<String, Value>,
) -> CoreRawNotification {
    let Some(command) = opt_str_non_blank(params, "command")
        .and_then(|raw| redstart_protocol::sanitize_terminal_command(&raw))
    else {
        return CoreRawNotification::Ignored;
    };
    let reason = opt_str_non_blank(params, "reason")
        .and_then(|raw| redstart_protocol::sanitize_terminal_command(&raw));
    let cwd = opt_str_non_blank(params, "cwd")
        .and_then(|raw| redstart_protocol::sanitize_terminal_command(&raw));
    let session_id = opt_str_non_blank(params, "sessionId").map(|s| s.trim().to_owned());
    CoreRawNotification::SuggestTerminalCommand {
        command,
        reason,
        cwd,
        session_id,
    }
}

fn classify_pty_tabs_changed(params: &serde_json::Map<String, Value>) -> CoreRawNotification {
    use redstart_protocol::pty_status::{
        PtyProgramStatus, sanitize_pty_label, sanitize_pty_status_detail,
    };

    let session_id = opt_str_non_blank(params, "session_id")
        .and_then(|raw| sanitize_pty_status_detail(&raw))
        .unwrap_or_default();
    let reason = opt_str_non_blank(params, "reason")
        .and_then(|raw| sanitize_pty_label(&raw))
        .unwrap_or_else(|| "updated".to_owned());
    let status = opt_str_non_blank(params, "status")
        .and_then(|raw| PtyProgramStatus::parse_str(&raw))
        .map(|st| st.as_str().to_owned());
    let detail =
        opt_str_non_blank(params, "detail").and_then(|raw| sanitize_pty_status_detail(&raw));
    let label = opt_str_non_blank(params, "label").and_then(|raw| sanitize_pty_label(&raw));
    let needs_attention = params
        .get("needs_attention")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    CoreRawNotification::PtyTabsChanged {
        session_id,
        reason,
        status,
        detail,
        label,
        needs_attention,
    }
}
