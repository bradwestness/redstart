//! Opt-in Amazon Alexa Skills Kit v1.0 webhook handler (`POST /api/voice/alexa`).
//!
//! Disabled by default unless `REDSTART_ALEXA_SKILL_ID` (`--alexa-skill-id`) is configured.
//! Enforces constant-time `applicationId` verification on top of standard Redstart request auth.

use std::sync::{OnceLock, RwLock};

use axum::http::StatusCode;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::host_identity::current_host_identity;
use crate::server::RouterState;
use crate::speaker_tts::{MAX_SPOKEN_CHARS, sanitize_spoken_text};
use crate::voice_bridge::{VoiceCommandRequest, execute_voice_command};

fn alexa_skill_store() -> &'static RwLock<Option<String>> {
    static STORE: OnceLock<RwLock<Option<String>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(None))
}

/// Configures the optional Alexa Custom Skill ID required to enable `POST /api/voice/alexa`.
pub fn set_alexa_skill_id(skill_id: Option<String>) {
    let normalized = skill_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Ok(mut guard) = alexa_skill_store().write() {
        *guard = normalized;
    }
}

/// Returns the configured Alexa Custom Skill ID, if enabled.
#[must_use]
pub fn alexa_skill_id() -> Option<String> {
    alexa_skill_store().read().ok().and_then(|g| g.clone())
}

/// Handles an opt-in Amazon Alexa Skills Kit v1.0 webhook payload (`POST /api/voice/alexa`).
pub(crate) async fn handle_alexa_request(
    state: &RouterState,
    payload: &Value,
) -> Result<Value, (StatusCode, Value)> {
    let Some(expected_skill_id) = alexa_skill_id() else {
        return Err((
            StatusCode::NOT_FOUND,
            json!({ "error": "Alexa webhook is disabled; configure REDSTART_ALEXA_SKILL_ID" }),
        ));
    };
    let incoming_id = payload
        .pointer("/session/application/applicationId")
        .or_else(|| payload.pointer("/context/System/application/applicationId"))
        .and_then(Value::as_str)
        .map_or_default(str::trim);
    let id_matches = incoming_id.len() == expected_skill_id.len()
        && bool::from(incoming_id.as_bytes().ct_eq(expected_skill_id.as_bytes()));
    if !id_matches {
        return Err((
            StatusCode::FORBIDDEN,
            json!({ "error": "Alexa applicationId does not match REDSTART_ALEXA_SKILL_ID" }),
        ));
    }

    let req_type = payload
        .pointer("/request/type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match req_type {
        "LaunchRequest" => {
            let host = current_host_identity().host_name;
            Ok(alexa_speech_response(
                &format!(
                    "Redstart on {host} is ready. Ask for status, approve a permission, or give an agent a task."
                ),
                false,
            ))
        }
        "SessionEndedRequest" => Ok(alexa_speech_response("Goodbye.", true)),
        "IntentRequest" => {
            let intent = payload
                .pointer("/request/intent/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match intent {
                "AMAZON.HelpIntent" => Ok(alexa_speech_response(
                    "You can say check status, approve, deny, cancel, or ask your agent to run a task.",
                    false,
                )),
                "AMAZON.StopIntent" | "AMAZON.CancelIntent" => {
                    Ok(alexa_speech_response("Okay.", true))
                }
                _ => {
                    let utterance = alexa_intent_to_utterance(intent, payload);
                    let cmd = VoiceCommandRequest {
                        utterance,
                        agent_id: payload
                            .pointer("/request/intent/slots/agent/value")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned),
                        cwd: None,
                        announce: false,
                        speaker: None,
                    };
                    let reply = execute_voice_command(state, &cmd).await;
                    Ok(alexa_speech_response(&reply.spoken_response, true))
                }
            }
        }
        _ => Err((
            StatusCode::BAD_REQUEST,
            json!({ "error": "unsupported Alexa request type" }),
        )),
    }
}

fn alexa_intent_to_utterance(intent: &str, payload: &Value) -> String {
    match intent {
        "StatusIntent" => "status".to_owned(),
        "ApproveIntent" => "approve".to_owned(),
        "DenyIntent" => "deny".to_owned(),
        "CancelTurnIntent" => "cancel".to_owned(),
        _ => payload
            .pointer("/request/intent/slots/prompt/value")
            .or_else(|| payload.pointer("/request/intent/slots/query/value"))
            .or_else(|| payload.pointer("/request/intent/slots/utterance/value"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("status")
            .to_owned(),
    }
}

fn alexa_speech_response(text: &str, end_session: bool) -> Value {
    json!({
        "version": "1.0",
        "response": {
            "outputSpeech": {
                "type": "PlainText",
                "text": sanitize_spoken_text(text, MAX_SPOKEN_CHARS),
            },
            "shouldEndSession": end_session,
        }
    })
}
