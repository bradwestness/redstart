//! MCP tools for LAN smart speakers (`speak_on_speaker`) and voice assistants (`voice_status`).

use serde_json::{Value, json};
use tracing::info;

use crate::agent_interactive::InteractiveKind;
use crate::host_identity::current_host_identity;
use crate::mcp::McpContext;
use crate::speaker_routes::announce_to_cast_speakers;
use crate::speaker_tts::{MAX_SPOKEN_CHARS, sanitize_spoken_text};

/// MCP tool definitions for smart speaker announcements and Home Assistant Assist voice status.
#[must_use]
pub fn speaker_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "speak_on_speaker",
            "description": "Synthesizes a short spoken announcement locally (Voice Lab / Kokoro neural TTS or OS TTS fallback) and plays it aloud on configured LAN Google Home / Nest / Chromecast smart speakers with zero cloud relays.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Short plain-text announcement to speak aloud on LAN smart speakers." },
                    "speaker": { "type": "string", "description": "Optional speaker label, ID, or IP substring to target a single room speaker (omit to announce on all enabled Cast speakers)." }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "voice_status",
            "description": "Returns a concise, plain-English spoken status summary of active agent turns and pending permissions/elicitations on this Redstart host (ideal for Home Assistant Assist MCP Client and voice satellites).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
    ]
}

/// Dispatches `speak_on_speaker` and `voice_status` MCP tools.
pub async fn try_call_speaker_tool(
    name: &str,
    args: &Value,
    ctx: &McpContext<'_>,
) -> Option<Result<String, String>> {
    match name {
        "speak_on_speaker" => Some(handle_speak_on_speaker(args, ctx).await),
        "voice_status" => Some(Ok(handle_voice_status(ctx))),
        _ => None,
    }
}

async fn handle_speak_on_speaker(args: &Value, ctx: &McpContext<'_>) -> Result<String, String> {
    let raw_text = args
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `text` argument".to_owned())?;
    let text = sanitize_spoken_text(raw_text, MAX_SPOKEN_CHARS);
    if text.is_empty() {
        return Err("`text` has no speakable content".to_owned());
    }
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for smart speaker endpoints".to_owned())?;
    let speaker = args.get("speaker").and_then(Value::as_str);
    let outcome = announce_to_cast_speakers(db, &text, speaker).await?;
    info!(
        delivered = outcome.delivered,
        failed = outcome.failed,
        engine = %outcome.engine,
        "Dispatched MCP speak_on_speaker announcement"
    );
    serde_json::to_string_pretty(&outcome).map_err(|e| e.to_string())
}

fn handle_voice_status(ctx: &McpContext<'_>) -> String {
    let host_name = current_host_identity().host_name;
    let Some(registry) = ctx.registry else {
        return format!(
            "Redstart on {host_name} is online with {} running agent(s).",
            ctx.running_agents.len()
        );
    };

    let active_turns = registry.active_turns();
    let mut pending_permissions = 0usize;
    let mut pending_elicitations = 0usize;
    for (_, _, handle) in registry.running_handles_with_labels() {
        for snap in handle.interactive().all_pending() {
            match snap.kind {
                InteractiveKind::Permission => pending_permissions += 1,
                InteractiveKind::Elicitation => pending_elicitations += 1,
            }
        }
    }

    let mut parts = Vec::new();
    if active_turns.is_empty() {
        parts.push(format!("No active turns on {host_name}."));
    } else if active_turns.len() == 1 {
        let label = registry.label_for_agent(&active_turns[0].agent_id);
        parts.push(format!("1 turn is running on {host_name} with {label}."));
    } else {
        parts.push(format!(
            "{} turns are running on {host_name}.",
            active_turns.len()
        ));
    }

    if pending_permissions > 0 {
        let noun = if pending_permissions == 1 {
            "permission is"
        } else {
            "permissions are"
        };
        parts.push(format!(
            "{pending_permissions} {noun} waiting for approval."
        ));
    }
    if pending_elicitations > 0 {
        let noun = if pending_elicitations == 1 {
            "question is"
        } else {
            "questions are"
        };
        parts.push(format!(
            "{pending_elicitations} agent {noun} waiting for input."
        ));
    }
    if pending_permissions == 0 && pending_elicitations == 0 && active_turns.is_empty() {
        parts.push("Everything is idle.".to_owned());
    }

    sanitize_spoken_text(&parts.join(" "), MAX_SPOKEN_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn voice_status_returns_concise_plain_english() {
        let (tx, _rx) = broadcast::channel(4);
        let ctx = McpContext {
            default_cwd: std::path::Path::new("."),
            running_agents: vec!["agy".to_owned()],
            phone_action_tx: &tx,
            db: None,
            scheduler: None,
            registry: None,
            host_metrics: None,
            fleet_hop: 0,
            pending_ops: None,
            waits: None,
            correlation: None,
            mesh: None,
            lsp: None,
            vdisplay: None,
        };
        let res = try_call_speaker_tool("voice_status", &json!({}), &ctx)
            .await
            .expect("handled")
            .expect("ok");
        assert!(res.contains("1 running agent"));
    }
}
