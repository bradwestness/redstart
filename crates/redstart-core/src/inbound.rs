use redstart_protocol::{
    AuthMethod, McpServerSpec, format_rpc_error, is_user_message_chunk, parse_auth_required_update,
    parse_available_commands, parse_compaction_update, parse_config_options, parse_context_usage,
    parse_current_mode_update, parse_elicitation_complete, parse_elicitation_request,
    parse_permission_request, parse_plan_update, parse_queue_update, parse_session_info_update,
    parse_session_text_delta, parse_session_thought_delta, parse_subagent_update,
    parse_tool_call_update, parse_user_text_delta,
};
use serde_json::Value;
use tracing::warn;

use crate::inbound_responses::{
    InboundReply, extract_session_id, handle_response_frame, usage_to_event,
};
use crate::timeline_reducer::{ParsedInteractiveResolved, parse_interactive_resolved};
use crate::{
    AuthMethodInfo, ConfigOptionChoice, ConfigOptionInfo, ElicitationFieldInfo,
    ElicitationOptionInfo, MAX_FFI_ERROR_CHARS, MAX_FFI_RAW_NOTIFICATION_CHARS, McpServerConfig,
    PendingMap, PermissionIdMap, PermissionOption, PlanStep, QueuedPromptSnapshot, RedstartEvent,
    SlashCommandInfo, UserQuestionInfo, UserQuestionOptionInfo, truncate_chars,
};

pub(crate) struct InboundFrameResult {
    pub(crate) events: Vec<RedstartEvent>,
    pub(crate) reply: Option<InboundReply>,
}

pub(crate) fn handle_inbound_frame(
    raw: &str,
    pending: &PendingMap,
    permission_ids: &PermissionIdMap,
) -> InboundFrameResult {
    let mut events = Vec::new();
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        warn!("Received non-JSON frame from Redstart server");
        events.push(RedstartEvent::ProtocolError {
            message: format!(
                "invalid JSON frame: {}",
                truncate_chars(raw, MAX_FFI_ERROR_CHARS)
            ),
        });
        return InboundFrameResult {
            events,
            reply: None,
        };
    };

    if value.get("method").is_none() && value.get("id").is_some_and(|v| !v.is_null()) {
        let reply = handle_response_frame(value, pending, &mut events);
        return InboundFrameResult { events, reply };
    }

    // Top-level JSON-RPC error with null/missing `id` (e.g., parse errors).
    if value.get("method").is_none()
        && let Some(err) = value.get("error").filter(|e| !e.is_null())
    {
        events.push(RedstartEvent::ProtocolError {
            message: format_rpc_error(err),
        });
        return InboundFrameResult {
            events,
            reply: None,
        };
    }

    handle_notification_frame(raw, &value, permission_ids, &mut events);
    InboundFrameResult {
        events,
        reply: None,
    }
}

fn try_handle_extension_notification(value: &Value, events: &mut Vec<RedstartEvent>) -> bool {
    if let Some(elicit) = parse_elicitation_request(value) {
        events.push(elicitation_prompt_to_event(elicit));
    } else if let Some((session_id, elicitation_id)) = parse_elicitation_complete(value) {
        events.push(RedstartEvent::ElicitationCompleted {
            session_id,
            elicitation_id,
        });
    } else if let Some((session_id, items)) = parse_queue_update(value) {
        events.push(RedstartEvent::PromptQueueUpdated {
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
        events.push(RedstartEvent::SessionCompacted {
            session_id: compact.session_id,
            summary: compact.summary,
            freed_tokens: compact.freed_tokens,
        });
    } else if let Some(sa) = parse_subagent_update(value) {
        events.push(RedstartEvent::SubagentUpdated {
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
        events.push(RedstartEvent::AuthRequired {
            message,
            methods: map_auth_methods(methods),
        });
    } else {
        return false;
    }
    true
}

fn interactive_resolved_to_event(
    resolved: ParsedInteractiveResolved,
    permission_ids: &PermissionIdMap,
) -> RedstartEvent {
    let request_id = if resolved.kind == "permission" {
        permission_ids.lock().ok().and_then(|mut g| {
            g.resolve_and_remove_by_raw_id(resolved.numeric_request_id, &resolved.request_id_json)
        })
    } else {
        None
    };
    RedstartEvent::InteractiveResolved {
        session_id: resolved.session_id,
        kind: resolved.kind,
        request_id,
        request_id_json: resolved.request_id_json,
        elicitation_id: resolved.elicitation_id,
    }
}

fn handle_notification_frame(
    raw: &str,
    value: &Value,
    permission_ids: &PermissionIdMap,
    events: &mut Vec<RedstartEvent>,
) {
    if let Some(prompt) = parse_permission_request(value) {
        if let Some(ev) = permission_prompt_to_event(prompt, permission_ids) {
            events.push(ev);
        }
    } else if let Some(resolved) = value.as_object().and_then(parse_interactive_resolved) {
        events.push(interactive_resolved_to_event(resolved, permission_ids));
    } else if try_handle_extension_notification(value, events) {
        // Handled by Redstart ACP v1 extension parser above.
    } else if let Some((session_id, text)) = parse_session_text_delta(value) {
        if !text.is_empty() {
            events.push(RedstartEvent::TextDelta {
                session_id: session_id.clone(),
                text,
            });
        }
        if let Some(usage) = parse_context_usage(value) {
            events.push(usage_to_event(Some(session_id), usage));
        }
    } else if let Some((session_id, text)) = parse_user_text_delta(value) {
        if !text.is_empty() {
            events.push(RedstartEvent::UserTextDelta { session_id, text });
        }
    } else if is_user_message_chunk(value) {
        // Never fall through to RawNotification for non-text/empty user_message_chunk frames.
    } else if let Some((session_id, text)) = parse_session_thought_delta(value) {
        events.push(RedstartEvent::ThoughtDelta { session_id, text });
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
            events.push(RedstartEvent::ToolCall {
                session_id: tool.session_id,
                tool_call_id: tool.tool_call_id,
                title: tool.title,
                kind: tool.kind,
                status: tool.status,
                detail: tool.detail,
            });
        }
    } else if let Some((session_id, entries)) = parse_plan_update(value) {
        events.push(RedstartEvent::PlanUpdate {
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
        events.push(RedstartEvent::AvailableCommands {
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
        events.push(RedstartEvent::SessionInfoUpdated { session_id, title });
    } else if let Some((session_id, mode_id)) = parse_current_mode_update(value) {
        events.push(RedstartEvent::CurrentModeUpdated {
            session_id,
            mode_id,
        });
    } else if let Some(usage) = parse_context_usage(value) {
        events.push(usage_to_event(extract_session_id(value), usage));
    } else if is_metadata_only_tool_update(value) {
        // Ignore Qwen `_meta.toolLifecycle`-only `tool_call_update` pings without polluting RawNotification.
    } else {
        let opts = map_config_options(value);
        if opts.is_empty() {
            events.push(RedstartEvent::RawNotification {
                json: truncate_chars(raw, MAX_FFI_RAW_NOTIFICATION_CHARS),
            });
        } else {
            events.push(RedstartEvent::ConfigOptionsUpdated {
                session_id: extract_session_id(value),
                options: opts,
            });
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

fn permission_prompt_to_event(
    prompt: redstart_protocol::PermissionPrompt,
    permission_ids: &PermissionIdMap,
) -> Option<RedstartEvent> {
    let request_id_json = prompt.request_id_json.clone();
    let request_id = permission_ids
        .lock()
        .ok()?
        .resolve_inbound(prompt.request_id, prompt.request_id_json)?;
    Some(RedstartEvent::PermissionRequest {
        request_id,
        request_id_json,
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
    })
}

pub(crate) fn build_raw_permission_payload(
    request_id_json: &str,
    option_id: Option<&str>,
    answers: Option<&std::collections::HashMap<String, String>>,
) -> Result<(String, String), crate::RedstartError> {
    let parsed = serde_json::from_str::<Value>(request_id_json.trim()).map_err(|_| {
        crate::RedstartError::RequestFailed {
            reason: "invalid permission request id".to_owned(),
        }
    })?;
    let canonical = redstart_protocol::serialize_valid_jsonrpc_id(&parsed).ok_or_else(|| {
        crate::RedstartError::RequestFailed {
            reason: "invalid permission request id".to_owned(),
        }
    })?;
    let payload = match answers {
        Some(map) if !map.is_empty() => {
            redstart_protocol::build_permission_response_raw_id_with_answers(
                &canonical,
                option_id,
                Some(map),
            )
        }
        _ => redstart_protocol::build_permission_response_raw_id(&canonical, option_id),
    };
    Ok((canonical, payload))
}

pub(crate) fn build_handle_permission_payload(
    permission_ids: &PermissionIdMap,
    request_id: u64,
    option_id: Option<&str>,
    answers: Option<&std::collections::HashMap<String, String>>,
) -> Result<String, crate::RedstartError> {
    let resolved = permission_ids
        .lock()
        .ok()
        .and_then(|g| g.resolve_outbound(request_id))
        .ok_or_else(|| crate::RedstartError::RequestFailed {
            reason: "permission request handle expired or unknown".to_owned(),
        })?;
    let payload = match (resolved, answers.filter(|m| !m.is_empty())) {
        (crate::ResolvedPermissionId::RawJson(raw_id), Some(map)) => {
            redstart_protocol::build_permission_response_raw_id_with_answers(
                &raw_id,
                option_id,
                Some(map),
            )
        }
        (crate::ResolvedPermissionId::RawJson(raw_id), None) => {
            redstart_protocol::build_permission_response_raw_id(&raw_id, option_id)
        }
        (crate::ResolvedPermissionId::Numeric(id), Some(map)) => {
            redstart_protocol::build_permission_response_with_answers(id, option_id, Some(map))
        }
        (crate::ResolvedPermissionId::Numeric(id), None) => {
            redstart_protocol::build_permission_response(id, option_id)
        }
    };
    Ok(payload)
}

#[cfg(test)]
#[path = "inbound_tests.rs"]
mod tests;
