use std::collections::HashMap;

use redstart_protocol::{
    ElicitationField, ElicitationPrompt, build_elicitation_response,
    build_permission_response_raw_id_with_answers, parse_elicitation_request,
    parse_permission_request,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agent_interactive::{InteractiveKind, build_interactive_resolved_frame};
use crate::server::RouterState;

const MAX_AGENT_ID_BYTES: usize = 128;
const MAX_SESSION_ID_BYTES: usize = 256;
const MAX_REQUEST_ID_JSON_BYTES: usize = 256;
const MAX_ELICITATION_CONTENT_KEYS: usize = 64;
const MAX_ELICITATION_STRING_BYTES: usize = 8 * 1024;
const MAX_ELICITATION_ARRAY_LEN: usize = 64;
const MAX_ELICITATION_CONTENT_BYTES: usize = 32 * 1024;

/// Request payload for resolving a pending permission directly from the Inbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvePermissionInput {
    pub agent_id: String,
    pub session_id: String,
    pub request_id_json: String,
    #[serde(default)]
    pub option_id: Option<String>,
    #[serde(default)]
    pub cancelled: bool,
}

/// Request payload for resolving a pending elicitation directly from the Inbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveElicitationInput {
    pub agent_id: String,
    pub session_id: String,
    pub request_id_json: String,
    pub action: String,
    #[serde(default)]
    pub content: Option<Value>,
}

/// Typed resolution error mapped to HTTP status codes by `attention_routes` / `web_attention`.
#[derive(Debug)]
pub enum AttentionResolveError {
    BadRequest(String),
    NotFound(String),
    AlreadyResolved,
    Transport(String),
}

fn validate_target_identifiers<'a>(
    raw_agent_id: &'a str,
    raw_session_id: &'a str,
    raw_req_id_json: &'a str,
) -> Result<(&'a str, &'a str, &'a str), AttentionResolveError> {
    let agent_id = raw_agent_id.trim();
    let session_id = raw_session_id.trim();
    let req_id_json = raw_req_id_json.trim();
    if agent_id.is_empty() || session_id.is_empty() || req_id_json.is_empty() {
        return Err(AttentionResolveError::BadRequest(
            "agent_id, session_id, and request_id_json are required".to_owned(),
        ));
    }
    if agent_id.len() > MAX_AGENT_ID_BYTES
        || session_id.len() > MAX_SESSION_ID_BYTES
        || req_id_json.len() > MAX_REQUEST_ID_JSON_BYTES
    {
        return Err(AttentionResolveError::BadRequest(
            "agent_id, session_id, or request_id_json exceeds maximum length".to_owned(),
        ));
    }
    Ok((agent_id, session_id, req_id_json))
}

/// Validates and resolves a pending permission request on any running agent directly from the Inbox.
pub(crate) async fn resolve_attention_permission(
    state: &RouterState,
    input: &ResolvePermissionInput,
) -> Result<(), AttentionResolveError> {
    let (agent_id, session_id, req_id_json) =
        validate_target_identifiers(&input.agent_id, &input.session_id, &input.request_id_json)?;
    let Some(agent) = state.app.registry.get_running(agent_id) else {
        return Err(AttentionResolveError::NotFound(format!(
            "agent `{agent_id}` is not running"
        )));
    };
    let Some(snap) =
        agent
            .interactive()
            .peek_pending(InteractiveKind::Permission, session_id, req_id_json)
    else {
        return Err(AttentionResolveError::AlreadyResolved);
    };

    let selected_opt = if input.cancelled {
        None
    } else {
        let Some(opt) = input
            .option_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(AttentionResolveError::BadRequest(
                "option_id is required when cancelled is false".to_owned(),
            ));
        };
        Some(opt)
    };
    if let Some(opt_id) = selected_opt {
        let Some(parsed) = parse_permission_request(&snap.frame) else {
            return Err(AttentionResolveError::BadRequest(
                "pending permission frame cannot be validated".to_owned(),
            ));
        };
        if !parsed.questions.is_empty() {
            return Err(AttentionResolveError::BadRequest(
                "permission prompt requires answering questions in the session".to_owned(),
            ));
        }
        if !parsed.options.iter().any(|o| o.option_id == opt_id) {
            return Err(AttentionResolveError::BadRequest(
                "option_id does not match any advertised permission option".to_owned(),
            ));
        }
    }

    let Some(resolved) =
        agent
            .interactive()
            .resolve_by_key(InteractiveKind::Permission, session_id, req_id_json)
    else {
        return Err(AttentionResolveError::AlreadyResolved);
    };

    let empty_answers: HashMap<String, String> = HashMap::new();
    let resp_line = build_permission_response_raw_id_with_answers(
        &snap.request_id_json,
        selected_opt,
        Some(&empty_answers),
    );
    if let Err(err) = agent.send_line(resp_line).await {
        return Err(AttentionResolveError::Transport(err.to_string()));
    }
    agent.broadcast_synthetic_frame(build_interactive_resolved_frame(&resolved));
    Ok(())
}

/// Validates and resolves a pending elicitation request on any running agent directly from the Inbox.
pub(crate) async fn resolve_attention_elicitation(
    state: &RouterState,
    input: &ResolveElicitationInput,
) -> Result<(), AttentionResolveError> {
    let (agent_id, session_id, req_id_json) =
        validate_target_identifiers(&input.agent_id, &input.session_id, &input.request_id_json)?;
    let action = input.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "accept" | "decline" | "cancel") {
        return Err(AttentionResolveError::BadRequest(
            "action must be `accept`, `decline`, or `cancel`".to_owned(),
        ));
    }
    let Some(agent) = state.app.registry.get_running(agent_id) else {
        return Err(AttentionResolveError::NotFound(format!(
            "agent `{agent_id}` is not running"
        )));
    };
    let Some(snap) =
        agent
            .interactive()
            .peek_pending(InteractiveKind::Elicitation, session_id, req_id_json)
    else {
        return Err(AttentionResolveError::AlreadyResolved);
    };

    let raw_content: Option<&Map<String, Value>> = match &input.content {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => {
            return Err(AttentionResolveError::BadRequest(
                "content must be a JSON object".to_owned(),
            ));
        }
    };

    let validated_content = if action == "accept" {
        let Some(parsed) = parse_elicitation_request(&snap.frame) else {
            return Err(AttentionResolveError::BadRequest(
                "pending elicitation frame cannot be validated".to_owned(),
            ));
        };
        validate_elicitation_accept_content(&parsed, raw_content)?
    } else {
        None
    };

    let Some(resolved) =
        agent
            .interactive()
            .resolve_by_key(InteractiveKind::Elicitation, session_id, req_id_json)
    else {
        return Err(AttentionResolveError::AlreadyResolved);
    };

    let resp_line = build_elicitation_response(&snap.request_id_json, &action, validated_content);
    if let Err(err) = agent.send_line(resp_line).await {
        return Err(AttentionResolveError::Transport(err.to_string()));
    }
    agent.broadcast_synthetic_frame(build_interactive_resolved_frame(&resolved));
    Ok(())
}

fn validate_elicitation_accept_content(
    parsed: &ElicitationPrompt,
    raw_content: Option<&Map<String, Value>>,
) -> Result<Option<Map<String, Value>>, AttentionResolveError> {
    if parsed.mode == "url" {
        if raw_content.is_some_and(|m| !m.is_empty()) {
            return Err(AttentionResolveError::BadRequest(
                "url elicitation does not accept form content".to_owned(),
            ));
        }
        return Ok(None);
    }

    let content = raw_content.cloned().unwrap_or_default();
    if content.len() > MAX_ELICITATION_CONTENT_KEYS {
        return Err(AttentionResolveError::BadRequest(
            "elicitation content exceeds maximum field count".to_owned(),
        ));
    }
    let encoded_len = serde_json::to_vec(&content).map_or(usize::MAX, |b| b.len());
    if encoded_len > MAX_ELICITATION_CONTENT_BYTES {
        return Err(AttentionResolveError::BadRequest(
            "elicitation content exceeds maximum size".to_owned(),
        ));
    }

    let fields_by_name: HashMap<&str, &ElicitationField> =
        parsed.fields.iter().map(|f| (f.name.as_str(), f)).collect();

    for (key, value) in &content {
        let Some(field) = fields_by_name.get(key.as_str()) else {
            return Err(AttentionResolveError::BadRequest(format!(
                "unknown elicitation field `{key}`"
            )));
        };
        validate_field_value(field, value)?;
    }

    for field in &parsed.fields {
        if !field.required {
            continue;
        }
        let Some(value) = content.get(&field.name) else {
            return Err(AttentionResolveError::BadRequest(format!(
                "missing required elicitation field `{}`",
                field.name
            )));
        };
        if is_missing_required_value(field, value) {
            return Err(AttentionResolveError::BadRequest(format!(
                "required elicitation field `{}` cannot be empty",
                field.name
            )));
        }
    }

    Ok(Some(content))
}

fn validate_field_value(
    field: &ElicitationField,
    value: &Value,
) -> Result<(), AttentionResolveError> {
    if value.is_null() {
        return if field.required {
            Err(AttentionResolveError::BadRequest(format!(
                "required elicitation field `{}` cannot be null",
                field.name
            )))
        } else {
            Ok(())
        };
    }

    let valid = match field.field_type.as_str() {
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.as_f64().is_some_and(f64::is_finite),
        "enum" => value.as_str().is_some_and(|s| {
            s.len() <= MAX_ELICITATION_STRING_BYTES
                && (field.options.is_empty() || field.options.iter().any(|o| o.value == s))
        }),
        "multi_enum" => value.as_array().is_some_and(|arr| {
            arr.len() <= MAX_ELICITATION_ARRAY_LEN
                && arr.iter().all(|elem| {
                    elem.as_str().is_some_and(|s| {
                        s.len() <= MAX_ELICITATION_STRING_BYTES
                            && (field.options.is_empty()
                                || field.options.iter().any(|o| o.value == s))
                    })
                })
        }),
        _ => value
            .as_str()
            .is_some_and(|s| s.len() <= MAX_ELICITATION_STRING_BYTES),
    };

    if !valid {
        return Err(AttentionResolveError::BadRequest(format!(
            "invalid value for elicitation field `{}`",
            field.name
        )));
    }
    Ok(())
}

fn is_missing_required_value(field: &ElicitationField, value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => field.field_type == "multi_enum" && arr.is_empty(),
        _ => false,
    }
}
