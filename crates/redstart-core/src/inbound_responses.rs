use redstart_protocol::{
    CLIENT_API_VERSION, CLIENT_MIN_SERVER_API_VERSION, evaluate_server_compatibility,
    parse_agent_capabilities, parse_agent_info, parse_auth_capabilities, parse_context_usage,
    parse_inline_available_commands, parse_server_handshake_value, parse_stop_reason,
};
use serde_json::Value;
use tokio::sync::oneshot;
use tracing::debug;

use crate::inbound::{map_auth_methods, map_config_options};
use crate::transport::PendingRpcKind;
use crate::{
    AgentCapabilitiesInfo, PendingMap, RedstartError, RedstartEvent, SlashCommandInfo,
    map_handshake_report,
};

pub(crate) type InboundReply = (oneshot::Sender<Result<Value, RedstartError>>, Value);

pub(crate) fn usage_to_event(
    session_id: Option<String>,
    usage: redstart_protocol::ContextUsage,
) -> RedstartEvent {
    RedstartEvent::UsageUpdated {
        session_id,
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

pub(crate) fn extract_session_id(value: &Value) -> Option<String> {
    value
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .or_else(|| value.get("result").and_then(|r| r.get("sessionId")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn push_config_options(resp: &Value, session_id: Option<String>, events: &mut Vec<RedstartEvent>) {
    let options = map_config_options(resp);
    if !options.is_empty() {
        events.push(RedstartEvent::ConfigOptionsUpdated {
            session_id,
            options,
        });
    }
}

fn push_inline_commands(session_id: &str, resp: &Value, events: &mut Vec<RedstartEvent>) {
    let cmds = parse_inline_available_commands(resp);
    if !cmds.is_empty() {
        events.push(RedstartEvent::AvailableCommands {
            session_id: session_id.to_owned(),
            commands: cmds
                .into_iter()
                .map(|c| SlashCommandInfo {
                    name: c.name,
                    description: c.description,
                })
                .collect(),
        });
    }
}

fn collect_matched_response_events(
    resp: &Value,
    kind: &PendingRpcKind,
    events: &mut Vec<RedstartEvent>,
) {
    match kind {
        PendingRpcKind::None => {}
        PendingRpcKind::Initialize => {
            if let Some(info) = parse_agent_info(resp) {
                events.push(RedstartEvent::AgentInitialized {
                    name: info.name,
                    version: info.version,
                });
            }
            let handshake = map_handshake_report(evaluate_server_compatibility(
                &parse_server_handshake_value(resp),
                CLIENT_API_VERSION,
                CLIENT_MIN_SERVER_API_VERSION,
            ));
            events.push(RedstartEvent::ServerHandshakeUpdated { handshake });
            let caps = parse_agent_capabilities(resp);
            events.push(RedstartEvent::AgentCapabilitiesUpdated {
                capabilities: AgentCapabilitiesInfo {
                    load_session: caps.load_session,
                    list_sessions: caps.list_sessions,
                    resume_session: caps.resume_session,
                    fork_session: caps.fork_session,
                    close_session: caps.close_session,
                    image_prompt: caps.image_prompt,
                    audio_prompt: caps.audio_prompt,
                    embedded_context: caps.embedded_context,
                },
            });
            let auth_caps = parse_auth_capabilities(resp);
            events.push(RedstartEvent::AuthCapabilitiesUpdated {
                supports_logout: auth_caps.supports_logout,
                methods: map_auth_methods(auth_caps.methods),
            });
        }
        PendingRpcKind::SessionCreate => {
            if let Some(sid) = extract_session_id(resp) {
                push_config_options(resp, Some(sid.clone()), events);
                push_inline_commands(&sid, resp, events);
            }
        }
        PendingRpcKind::SessionAttach { session_id } => {
            push_config_options(resp, Some(session_id.clone()), events);
            push_inline_commands(session_id, resp, events);
        }
        PendingRpcKind::SetConfigOption { session_id } => {
            push_config_options(resp, Some(session_id.clone()), events);
        }
        PendingRpcKind::Prompt { session_id } => {
            if let Some(usage) = parse_context_usage(resp) {
                events.push(usage_to_event(Some(session_id.clone()), usage));
            }
            let stop_reason = parse_stop_reason(resp);
            if !matches!(stop_reason.as_deref(), Some("queued" | "steered")) {
                events.push(RedstartEvent::TurnFinished {
                    session_id: session_id.clone(),
                    stop_reason,
                });
            }
        }
    }
}

pub(crate) fn handle_response_frame(
    value: Value,
    pending: &PendingMap,
    events: &mut Vec<RedstartEvent>,
) -> Option<InboundReply> {
    if let Some(id) = value.get("id").and_then(Value::as_u64)
        && let Some(waiter) = pending.lock().ok().and_then(|mut guard| guard.remove(id))
    {
        if value.get("error").is_none_or(Value::is_null) {
            collect_matched_response_events(&value, &waiter.kind, events);
        }
        return Some((waiter.tx, value));
    }
    let Some(session_id) = value
        .get("result")
        .and_then(|r| r.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
    else {
        debug!(
            id = ?value.get("id"),
            "Ignoring unmatched response without sessionId"
        );
        return None;
    };
    if let Some(usage) = parse_context_usage(&value) {
        events.push(usage_to_event(Some(session_id.clone()), usage));
    }
    if let Some(stop_reason) = parse_stop_reason(&value) {
        if matches!(stop_reason.as_str(), "queued" | "steered") {
            return None;
        }
        events.push(RedstartEvent::TurnFinished {
            session_id,
            stop_reason: Some(stop_reason),
        });
    } else {
        debug!(id = ?value.get("id"), "Received response for unmatched request id");
    }
    None
}
