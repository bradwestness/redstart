use redstart_protocol::{
    AuthMethod, McpServerSpec, format_rpc_error, parse_auth_required_update,
    parse_available_commands, parse_compaction_update, parse_config_options, parse_context_usage,
    parse_current_mode_update, parse_elicitation_complete, parse_elicitation_request,
    parse_permission_request, parse_plan_update, parse_queue_update, parse_session_info_update,
    parse_session_text_delta, parse_session_thought_delta, parse_stop_reason,
    parse_subagent_update, parse_tool_call_update, parse_user_text_delta,
};
use serde_json::Value;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::{
    AuthMethodInfo, ConfigOptionChoice, ConfigOptionInfo, ElicitationFieldInfo,
    ElicitationOptionInfo, EventEnvelope, MAX_FFI_ERROR_CHARS, MAX_FFI_RAW_NOTIFICATION_CHARS,
    McpServerConfig, PendingMap, PermissionOption, PlanStep, QueuedPromptSnapshot, RedstartEvent,
    SlashCommandInfo, UserQuestionInfo, UserQuestionOptionInfo, truncate_chars,
};

pub(crate) fn handle_inbound_frame(
    raw: &str,
    my_epoch: u64,
    pending: &PendingMap,
    event_tx: &mpsc::UnboundedSender<EventEnvelope>,
) {
    let emit = |ev: RedstartEvent| {
        let _ = event_tx.send(EventEnvelope::Event(Some(my_epoch), Box::new(ev)));
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        warn!("Received non-JSON frame from Redstart server");
        emit(RedstartEvent::ProtocolError {
            message: format!(
                "invalid JSON frame: {}",
                truncate_chars(raw, MAX_FFI_ERROR_CHARS)
            ),
        });
        return;
    };

    if value.get("method").is_none() && value.get("id").is_some_and(|v| !v.is_null()) {
        handle_response_frame(value, pending, &emit);
        return;
    }

    // Top-level JSON-RPC error with null/missing `id` (e.g., parse errors).
    if value.get("method").is_none()
        && let Some(err) = value.get("error").filter(|e| !e.is_null())
    {
        emit(RedstartEvent::ProtocolError {
            message: format_rpc_error(err),
        });
        return;
    }

    handle_notification_frame(raw, &value, &emit);
}

pub(crate) fn usage_to_event(usage: redstart_protocol::ContextUsage) -> RedstartEvent {
    RedstartEvent::UsageUpdated {
        used_tokens: usage.used_tokens,
        max_tokens: usage.max_tokens,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        thought_tokens: usage.thought_tokens,
        cached_read_tokens: usage.cached_read_tokens,
        cached_write_tokens: usage.cached_write_tokens,
        cost_amount: usage.cost_amount,
        cost_currency: usage.cost_currency,
        rate_limit_label: usage.rate_limit_label,
        rate_limit_status: usage.rate_limit_status,
        rate_limit_utilization: usage.rate_limit_utilization,
        rate_limit_resets_at: usage.rate_limit_resets_at,
    }
}

fn handle_response_frame(value: Value, pending: &PendingMap, emit: &impl Fn(RedstartEvent)) {
    if let Some(id) = value.get("id").and_then(Value::as_u64)
        && let Some(tx) = pending.lock().ok().and_then(|mut guard| guard.remove(&id))
    {
        let _ = tx.send(Ok(value));
        return;
    }
    if let Some(usage) = parse_context_usage(&value) {
        emit(usage_to_event(usage));
    }
    if let Some(stop_reason) = parse_stop_reason(&value) {
        if matches!(stop_reason.as_str(), "queued" | "steered") {
            return;
        }
        let session_id = value
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        // Do not emit an unscoped TurnFinished for an unmatched cancelled turn (e.g. a prior
        // prompt whose client RPC waiter was dropped when a steer interrupted it).
        if session_id.is_empty()
            && (stop_reason.eq_ignore_ascii_case("cancelled")
                || stop_reason.eq_ignore_ascii_case("canceled"))
        {
            return;
        }
        emit(RedstartEvent::TurnFinished {
            session_id,
            stop_reason: Some(stop_reason),
        });
    } else {
        debug!(id = ?value.get("id"), "Received response for unmatched request id");
    }
}

fn try_handle_extension_notification(value: &Value, emit: &impl Fn(RedstartEvent)) -> bool {
    if let Some(elicit) = parse_elicitation_request(value) {
        emit(elicitation_prompt_to_event(elicit));
    } else if let Some((session_id, elicitation_id)) = parse_elicitation_complete(value) {
        emit(RedstartEvent::ElicitationCompleted {
            session_id,
            elicitation_id,
        });
    } else if let Some((session_id, items)) = parse_queue_update(value) {
        emit(RedstartEvent::PromptQueueUpdated {
            session_id,
            items: items
                .into_iter()
                .map(|i| QueuedPromptSnapshot {
                    id: i.id,
                    text: i.text,
                    display_label: i.display_label,
                    attachment_count: i.attachment_count,
                })
                .collect(),
        });
    } else if let Some(compact) = parse_compaction_update(value) {
        emit(RedstartEvent::SessionCompacted {
            session_id: compact.session_id,
            summary: compact.summary,
            freed_tokens: compact.freed_tokens,
        });
    } else if let Some(sa) = parse_subagent_update(value) {
        emit(RedstartEvent::SubagentUpdated {
            session_id: sa.session_id,
            subagent_id: sa.subagent_id,
            role: sa.role,
            agent_type: sa.agent_type,
            model: sa.model,
            status: sa.status,
            summary: sa.summary,
            tool_count: sa.tool_count,
        });
    } else if let Some((message, methods)) = parse_auth_required_update(value) {
        emit(RedstartEvent::AuthRequired {
            message,
            methods: map_auth_methods(methods),
        });
    } else {
        return false;
    }
    true
}

fn handle_notification_frame(raw: &str, value: &Value, emit: &impl Fn(RedstartEvent)) {
    if let Some(prompt) = parse_permission_request(value) {
        emit(permission_prompt_to_event(prompt));
    } else if try_handle_extension_notification(value, emit) {
        // Handled by Redstart ACP v1 extension parser above.
    } else if let Some((session_id, text)) = parse_session_text_delta(value) {
        if !text.is_empty() {
            emit(RedstartEvent::TextDelta { session_id, text });
        }
        if let Some(usage) = parse_context_usage(value) {
            emit(usage_to_event(usage));
        }
    } else if let Some((session_id, text)) = parse_user_text_delta(value) {
        emit(RedstartEvent::UserTextDelta { session_id, text });
    } else if let Some((session_id, text)) = parse_session_thought_delta(value) {
        emit(RedstartEvent::ThoughtDelta { session_id, text });
    } else if let Some(tool) = parse_tool_call_update(value) {
        let is_subagent_tool = value
            .get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("_meta"))
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("subagentToolCall"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !is_subagent_tool {
            emit(RedstartEvent::ToolCall {
                session_id: tool.session_id,
                tool_call_id: tool.tool_call_id,
                title: tool.title,
                kind: tool.kind,
                status: tool.status,
                detail: tool.detail,
            });
        }
    } else if let Some((session_id, entries)) = parse_plan_update(value) {
        emit(RedstartEvent::PlanUpdate {
            session_id,
            steps: entries
                .into_iter()
                .map(|e| PlanStep {
                    content: e.content,
                    status: e.status,
                })
                .collect(),
        });
    } else if let Some((session_id, commands)) = parse_available_commands(value) {
        emit(RedstartEvent::AvailableCommands {
            session_id,
            commands: commands
                .into_iter()
                .map(|c| SlashCommandInfo {
                    name: c.name,
                    description: c.description,
                })
                .collect(),
        });
    } else if let Some((session_id, title)) = parse_session_info_update(value) {
        emit(RedstartEvent::SessionInfoUpdated { session_id, title });
    } else if let Some((session_id, mode_id)) = parse_current_mode_update(value) {
        emit(RedstartEvent::CurrentModeUpdated {
            session_id,
            mode_id,
        });
    } else if let Some(usage) = parse_context_usage(value) {
        emit(usage_to_event(usage));
    } else if is_metadata_only_tool_update(value) {
        // Ignore Qwen `_meta.toolLifecycle`-only `tool_call_update` pings without polluting RawNotification.
    } else {
        let opts = map_config_options(value);
        if opts.is_empty() {
            emit(RedstartEvent::RawNotification {
                json: truncate_chars(raw, MAX_FFI_RAW_NOTIFICATION_CHARS),
            });
        } else {
            emit(RedstartEvent::ConfigOptionsUpdated { options: opts });
        }
    }
}

fn is_metadata_only_tool_update(value: &Value) -> bool {
    value.get("method").and_then(Value::as_str) == Some("session/update")
        && value
            .get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str)
            == Some("tool_call_update")
}

pub(crate) fn map_auth_methods(methods: Vec<AuthMethod>) -> Vec<AuthMethodInfo> {
    methods
        .into_iter()
        .map(|m| AuthMethodInfo {
            id: m.id,
            name: m.name,
            description: m.description,
            auth_type: m.auth_type,
        })
        .collect()
}

pub(crate) fn map_mcp_servers(servers: &[McpServerConfig]) -> Vec<McpServerSpec> {
    servers
        .iter()
        .map(|s| McpServerSpec {
            name: s.name.clone(),
            url: s.url.clone(),
        })
        .collect()
}

pub(crate) fn map_config_options(payload: &Value) -> Vec<ConfigOptionInfo> {
    parse_config_options(payload)
        .into_iter()
        .map(|o| ConfigOptionInfo {
            id: o.id,
            name: o.name,
            category: o.category,
            current_value: o.current_value,
            options: o
                .options
                .into_iter()
                .map(|c| ConfigOptionChoice {
                    value: c.value,
                    name: c.name,
                    description: c.description,
                })
                .collect(),
        })
        .collect()
}

fn elicitation_prompt_to_event(prompt: redstart_protocol::ElicitationPrompt) -> RedstartEvent {
    RedstartEvent::ElicitationRequest {
        request_id_json: prompt.request_id_json,
        session_id: prompt.session_id,
        mode: prompt.mode,
        message: prompt.message,
        elicitation_id: prompt.elicitation_id,
        url: prompt.url,
        fields: prompt
            .fields
            .into_iter()
            .map(|f| ElicitationFieldInfo {
                name: f.name,
                title: f.title,
                description: f.description,
                field_type: f.field_type,
                required: f.required,
                options: f
                    .options
                    .into_iter()
                    .map(|o| ElicitationOptionInfo {
                        value: o.value,
                        label: o.label,
                        description: o.description,
                    })
                    .collect(),
                default_value: f.default_value,
            })
            .collect(),
    }
}

fn permission_prompt_to_event(prompt: redstart_protocol::PermissionPrompt) -> RedstartEvent {
    RedstartEvent::PermissionRequest {
        request_id: prompt.request_id,
        session_id: prompt.session_id,
        title: prompt.title,
        options: prompt
            .options
            .into_iter()
            .map(|o| PermissionOption {
                option_id: o.option_id,
                name: o.name,
                kind: o.kind,
            })
            .collect(),
        questions: prompt
            .questions
            .into_iter()
            .map(|q| UserQuestionInfo {
                question: q.question,
                header: q.header,
                options: q
                    .options
                    .into_iter()
                    .map(|o| UserQuestionOptionInfo {
                        label: o.label,
                        description: o.description,
                    })
                    .collect(),
                multi_select: q.multi_select,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex as StdMutex};

    use tokio::sync::mpsc;

    use super::*;

    #[test]
    fn unmatched_string_id_responses_emit_turn_finished_and_no_protocol_error() {
        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let (tx, mut rx) = mpsc::unbounded_channel();

        // Host-queued prompt completion with string id emits TurnFinished cleanly.
        handle_inbound_frame(
            r#"{"jsonrpc":"2.0","id":"qprompt-1-0","result":{"stopReason":"end_turn","sessionId":"s-1"}}"#,
            1,
            &pending,
            &tx,
        );
        let EventEnvelope::Event(ep, ev) = rx.try_recv().expect("turn finished event") else {
            panic!("expected event envelope");
        };
        assert_eq!(ep, Some(1));
        assert!(matches!(
            *ev,
            RedstartEvent::TurnFinished { session_id, stop_reason }
                if session_id == "s-1" && stop_reason.as_deref() == Some("end_turn")
        ));

        // Host-queued or background string-id JSON-RPC error MUST NOT emit spurious ProtocolError.
        handle_inbound_frame(
            r#"{"jsonrpc":"2.0","id":"qprompt-1-1","error":{"code":-32000,"message":"busy"}}"#,
            1,
            &pending,
            &tx,
        );
        assert!(rx.try_recv().is_err());
    }
}
