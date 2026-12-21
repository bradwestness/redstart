//! Shared cross-platform timeline, plan, turn-telemetry, and raw-notification reducers
//! exported via `UniFFI` for Android and future iOS/Swift native clients.

use serde_json::Value;

use crate::types::PlanStep;

/// Computed turn statistics from live token/character/tool counters.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTurnStats {
    pub duration_ms: i64,
    pub thought_tokens: i32,
    pub output_tokens: i32,
    pub tool_calls: i32,
    pub exact_delta_tokens: Option<i32>,
}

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
    },
    PanelsChanged {
        session_id: String,
        panel_id: Option<String>,
        reason: String,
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

/// Returns `true` if a tool call status is terminal (`completed`, `failed`, `error`, `cancelled`).
#[uniffi::export]
#[must_use]
pub fn core_is_terminal_tool_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "completed" | "failed" | "error" | "cancelled" | "canceled"
    )
}

/// Returns `true` if a plan step status is terminal (`completed`, `done`, `skipped`, `failed`, `cancelled`).
#[uniffi::export]
#[must_use]
pub fn core_is_terminal_plan_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "completed" | "done" | "skipped" | "failed" | "cancelled" | "canceled"
    )
}

/// Returns `true` if a tool title represents an agent checklist/plan update tool.
#[uniffi::export]
#[must_use]
pub fn core_is_checklist_tool_title(title: &str) -> bool {
    let low = title.to_ascii_lowercase();
    low.contains("update_steps")
        || low.contains("update_plan")
        || low.contains("todo_write")
        || low.contains("todowrite")
        || low.contains("write_todos")
}

/// Parses a persisted plan JSON object (`steps`, `todos`, `plan`, or `entries`) into normalized `PlanStep`s.
#[uniffi::export]
#[must_use]
pub fn core_parse_plan_json(plan_json: &str) -> Vec<PlanStep> {
    if plan_json.trim().is_empty() {
        return Vec::new();
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(plan_json) else {
        return Vec::new();
    };
    let Some(arr) = obj
        .get("steps")
        .or_else(|| obj.get("todos"))
        .or_else(|| obj.get("plan"))
        .or_else(|| obj.get("entries"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    arr.iter()
        .filter_map(|raw| {
            let entry = raw.as_object()?;
            let title = ["title", "content", "step", "description"]
                .iter()
                .find_map(|k| opt_str_non_blank(entry, k))?
                .trim()
                .to_owned();
            if title.is_empty() {
                return None;
            }
            let raw_status = opt_str_non_blank(entry, "status")
                .unwrap_or_else(|| "pending".to_owned())
                .to_ascii_lowercase();
            let normalized = match raw_status.as_str() {
                "done" | "completed" => "completed".to_owned(),
                "in_progress" | "in-progress" | "active" => "in_progress".to_owned(),
                _ => raw_status,
            };
            Some(PlanStep {
                content: title,
                status: normalized,
            })
        })
        .collect()
}

/// Finalizes plan step statuses when a turn ends or is cancelled.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_finalize_plan_steps(
    steps: Vec<PlanStep>,
    stop_reason: Option<String>,
) -> Vec<PlanStep> {
    if steps.is_empty() {
        return Vec::new();
    }
    let low_reason = stop_reason
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(low_reason.as_str(), "cancelled" | "canceled" | "error") {
        return steps
            .into_iter()
            .map(|step| {
                if core_is_terminal_plan_status(&step.status) {
                    step
                } else {
                    PlanStep {
                        content: step.content,
                        status: "cancelled".to_owned(),
                    }
                }
            })
            .collect();
    }
    let has_pending = steps.iter().any(|step| {
        let st = step.status.to_ascii_lowercase();
        st.is_empty() || st == "pending"
    });
    if has_pending {
        return steps;
    }
    steps
        .into_iter()
        .map(|step| {
            let st = step.status.to_ascii_lowercase();
            if matches!(st.as_str(), "in_progress" | "in-progress" | "active") {
                PlanStep {
                    content: step.content,
                    status: "completed".to_owned(),
                }
            } else {
                step
            }
        })
        .collect()
}

/// Reconciles live-replayed plan steps with persisted SQLite plan JSON.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_reconcile_plan_steps(
    replayed_plan: Vec<PlanStep>,
    persisted_plan_json: Option<String>,
    has_active_turn: bool,
) -> Vec<PlanStep> {
    let persisted_plan = persisted_plan_json
        .as_deref()
        .map_or_else(Vec::new, core_parse_plan_json);
    let chosen = match (!replayed_plan.is_empty(), !persisted_plan.is_empty()) {
        (true, true) => {
            let same_plan = replayed_plan.len() == persisted_plan.len()
                && replayed_plan
                    .iter()
                    .zip(persisted_plan.iter())
                    .all(|(r, p)| r.content == p.content);
            if same_plan {
                let rep_resolved = replayed_plan
                    .iter()
                    .filter(|s| core_is_terminal_plan_status(&s.status))
                    .count();
                let per_resolved = persisted_plan
                    .iter()
                    .filter(|s| core_is_terminal_plan_status(&s.status))
                    .count();
                if per_resolved >= rep_resolved {
                    persisted_plan
                } else {
                    replayed_plan
                }
            } else {
                persisted_plan
            }
        }
        (false, true) => persisted_plan,
        _ => replayed_plan,
    };
    if has_active_turn {
        chosen
    } else {
        core_finalize_plan_steps(chosen, Some("end_turn".to_owned()))
    }
}

/// Computes canonical turn duration and token estimates for a finished prompt turn.
#[uniffi::export]
#[must_use]
pub fn core_build_turn_stats(
    elapsed_ms: i64,
    start_tok: Option<u64>,
    end_tok: Option<u64>,
    thought_chars: i32,
    output_chars: i32,
    tool_calls: i32,
) -> CoreTurnStats {
    let exact_delta_tokens = match (start_tok, end_tok) {
        (Some(start), Some(end)) if end > start => i32::try_from(end - start).ok(),
        _ => None,
    };
    CoreTurnStats {
        duration_ms: elapsed_ms.max(1),
        thought_tokens: if thought_chars > 0 {
            (thought_chars / 4).max(1)
        } else {
            0
        },
        output_tokens: if output_chars > 0 {
            (output_chars / 4).max(1)
        } else {
            0
        },
        tool_calls: tool_calls.max(0),
        exact_delta_tokens,
    }
}

/// Returns `true` when an ACP prompt error indicates a transient busy/cancellation race
/// that clients should retry after a short backoff.
#[uniffi::export]
#[must_use]
pub fn core_is_transient_busy_error(raw_message: Option<String>) -> bool {
    let Some(msg) = raw_message else {
        return false;
    };
    let low = msg.to_ascii_lowercase();
    low.contains("being cancelled")
        || low.contains("being canceled")
        || low.contains("wait for it to finish")
        || low.contains("already running")
        || low.contains("prompt in progress")
        || low.contains("session is busy")
}

/// Extracts the last non-empty thought line (stripped of bullet/heading markers, capped to 120 chars).
#[uniffi::export]
#[must_use]
pub fn core_extract_live_thought_ticker(thought: &str) -> Option<String> {
    let line = thought
        .lines()
        .map(|raw| {
            let trimmed = raw.trim();
            let stripped = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .or_else(|| trimmed.strip_prefix('#'))
                .unwrap_or(trimmed);
            stripped.trim()
        })
        .rfind(|s| !s.is_empty())?;
    Some(line.chars().take(120).collect())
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
        "notify" => CoreRawNotification::Notify {
            title: opt_str_non_blank(params, "title").unwrap_or_else(|| "Redstart".to_owned()),
            body: opt_str(params, "body"),
            session_id: opt_str_non_blank(params, "sessionId"),
            raw_agent_id: opt_str(params, "agentId").trim().to_owned(),
        },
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
        "suggest_terminal_command" => {
            let Some(command) = opt_str_non_blank(params, "command")
                .and_then(|raw| redstart_protocol::sanitize_terminal_command(&raw))
            else {
                return CoreRawNotification::Ignored;
            };
            let reason = opt_str_non_blank(params, "reason")
                .and_then(|raw| redstart_protocol::sanitize_terminal_command(&raw));
            let cwd = opt_str_non_blank(params, "cwd")
                .and_then(|raw| redstart_protocol::sanitize_terminal_command(&raw));
            CoreRawNotification::SuggestTerminalCommand {
                command,
                reason,
                cwd,
            }
        }
        "panels_changed" => CoreRawNotification::PanelsChanged {
            session_id: opt_str(params, "session_id").trim().to_owned(),
            panel_id: opt_str_non_blank(params, "panel_id").map(|s| s.trim().to_owned()),
            reason: opt_str_non_blank(params, "reason").unwrap_or_else(|| "updated".to_owned()),
        },
        _ => CoreRawNotification::PhoneBridge {
            raw_params_json: params_val.to_string(),
        },
    }
}
