//! Two-way voice assistant command bridge for Home Assistant Assist, Apple Siri Shortcuts,
//! Android Tasker/Google Routines, and optional opt-in Alexa Custom Skills.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::attention::{AttentionInboxResponse, collect_attention_inbox};
use crate::attention_resolve::{ResolvePermissionInput, resolve_attention_permission};
use crate::host_identity::current_host_identity;
use crate::registry::AgentRegistry;
use crate::run_coord::StartDurableRunRequest;
use crate::server::RouterState;
use crate::speaker_tts::{MAX_SPOKEN_CHARS, sanitize_spoken_text};

pub use crate::voice_alexa::{alexa_skill_id, set_alexa_skill_id};

const MAX_UTTERANCE_CHARS: usize = 2000;

/// Request payload for `POST /api/voice/command`.
#[derive(Debug, Clone, Deserialize)]
pub struct VoiceCommandRequest {
    pub utterance: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub announce: bool,
    #[serde(default)]
    pub speaker: Option<String>,
}

/// Response payload for `POST /api/voice/command`, optimized for voice assistants.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceCommandResponse {
    pub ok: bool,
    pub action: &'static str,
    pub spoken_response: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub host_name: String,
}

/// Parsed intent extracted from a spoken natural-language utterance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceIntent {
    Status,
    Approve,
    Deny,
    Cancel,
    Prompt {
        agent_hint: Option<String>,
        text: String,
    },
}

/// Classifies a natural-language voice utterance into an explicit Redstart action.
#[must_use]
pub fn parse_voice_intent(raw: &str) -> VoiceIntent {
    let trimmed: String = raw.trim().chars().take(MAX_UTTERANCE_CHARS).collect();
    let lower = trimmed
        .to_ascii_lowercase()
        .trim_matches(|c: char| matches!(c, '.' | '!' | '?' | ',' | ' '))
        .to_owned();

    if lower.is_empty()
        || matches!(
            lower.as_str(),
            "status"
                | "check status"
                | "give me a status"
                | "whats running"
                | "what's running"
                | "what is running"
                | "any updates"
                | "whats going on"
                | "what's going on"
                | "check agents"
                | "agent status"
                | "redstart status"
        )
    {
        return VoiceIntent::Status;
    }

    if matches!(
        lower.as_str(),
        "approve"
            | "allow"
            | "yes approve"
            | "approve it"
            | "allow it"
            | "approve permission"
            | "approve the permission"
            | "approve request"
    ) {
        return VoiceIntent::Approve;
    }

    if matches!(
        lower.as_str(),
        "deny"
            | "reject"
            | "deny it"
            | "reject it"
            | "deny permission"
            | "deny the permission"
            | "no deny"
    ) {
        return VoiceIntent::Deny;
    }

    if matches!(
        lower.as_str(),
        "stop"
            | "cancel"
            | "abort"
            | "stop everything"
            | "cancel turn"
            | "cancel all"
            | "stop agent"
            | "stop the agent"
    ) {
        return VoiceIntent::Cancel;
    }

    if let Some((hint, body)) = extract_addressed_agent_prompt(&trimmed) {
        return VoiceIntent::Prompt {
            agent_hint: Some(hint),
            text: body,
        };
    }

    VoiceIntent::Prompt {
        agent_hint: None,
        text: trimmed,
    }
}

fn extract_addressed_agent_prompt(utterance: &str) -> Option<(String, String)> {
    let lower = utterance.to_ascii_lowercase();
    let rest_offset = if lower.starts_with("ask ") {
        4
    } else if lower.starts_with("tell ") || lower.starts_with("have ") {
        5
    } else {
        return None;
    };
    let rest = utterance.get(rest_offset..)?.trim();
    let rest_lower = rest.to_ascii_lowercase();
    let to_idx = rest_lower.find(" to ")?;
    let agent_hint = rest.get(..to_idx)?.trim();
    let body = rest.get(to_idx + 4..)?.trim();
    if agent_hint.is_empty() || body.is_empty() || agent_hint.split_whitespace().count() > 3 {
        return None;
    }
    Some((agent_hint.to_owned(), body.to_owned()))
}

/// Builds a concise, natural-sounding spoken status summary suitable for smart speakers and
/// Home Assistant Assist.
#[must_use]
pub fn build_voice_status_summary(
    registry: &AgentRegistry,
    inbox: &AttentionInboxResponse,
    host_name: &str,
) -> String {
    let active_turns = registry.active_turns();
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

    if inbox.counts.permissions > 0 {
        let detail = inbox
            .items
            .iter()
            .find(|i| i.kind == "permission")
            .and_then(|i| i.permission.as_ref())
            .map(|p| sanitize_spoken_text(&p.title, 80))
            .filter(|s| !s.is_empty());
        if inbox.counts.permissions == 1 {
            match detail {
                Some(title) => parts.push(format!("1 permission is waiting: {title}.")),
                None => parts.push("1 permission request is waiting for approval.".to_owned()),
            }
        } else {
            parts.push(format!(
                "{} permission requests are waiting for approval.",
                inbox.counts.permissions
            ));
        }
    }

    if inbox.counts.elicitations > 0 {
        let n = inbox.counts.elicitations;
        let noun = if n == 1 { "question" } else { "questions" };
        parts.push(format!("{n} agent {noun} waiting for input."));
    }

    if inbox.counts.interrupted_runs > 0 {
        let n = inbox.counts.interrupted_runs;
        let noun = if n == 1 { "run" } else { "runs" };
        parts.push(format!("{n} interrupted {noun} available to resume."));
    }

    if inbox.counts.permissions == 0
        && inbox.counts.elicitations == 0
        && inbox.counts.unread_turns > 0
    {
        let n = inbox.counts.unread_turns;
        let noun = if n == 1 { "result" } else { "results" };
        parts.push(format!("{n} completed {noun} ready to review."));
    }

    sanitize_spoken_text(&parts.join(" "), MAX_SPOKEN_CHARS)
}

/// Executes a voice command against local Redstart state and returns a speakable reply.
pub(crate) async fn execute_voice_command(
    state: &RouterState,
    req: &VoiceCommandRequest,
) -> VoiceCommandResponse {
    let host_name = current_host_identity().host_name;
    match parse_voice_intent(&req.utterance) {
        VoiceIntent::Status => {
            let inbox = collect_attention_inbox(state).await;
            let spoken = build_voice_status_summary(&state.app.registry, &inbox, &host_name);
            VoiceCommandResponse {
                ok: true,
                action: "status",
                spoken_response: spoken,
                run_id: None,
                agent_id: None,
                host_name,
            }
        }
        VoiceIntent::Approve => handle_voice_permission(state, true, &host_name).await,
        VoiceIntent::Deny => handle_voice_permission(state, false, &host_name).await,
        VoiceIntent::Cancel => handle_voice_cancel(state, &host_name).await,
        VoiceIntent::Prompt { agent_hint, text } => {
            handle_voice_prompt(state, req, agent_hint.as_deref(), &text, &host_name).await
        }
    }
}

fn voice_reply(
    ok: bool,
    action: &'static str,
    spoken_response: String,
    agent_id: Option<String>,
    host_name: &str,
) -> VoiceCommandResponse {
    VoiceCommandResponse {
        ok,
        action,
        spoken_response,
        run_id: None,
        agent_id,
        host_name: host_name.to_owned(),
    }
}

async fn handle_voice_permission(
    state: &RouterState,
    approve: bool,
    host_name: &str,
) -> VoiceCommandResponse {
    let action = if approve { "approve" } else { "deny" };
    let inbox = collect_attention_inbox(state).await;
    let perms: Vec<_> = inbox
        .items
        .iter()
        .filter(|item| item.kind == "permission")
        .collect();
    if perms.is_empty() {
        return voice_reply(
            false,
            action,
            format!("There are no pending permission requests on {host_name}."),
            None,
            host_name,
        );
    }
    if perms.len() > 1 {
        return voice_reply(
            false,
            action,
            format!(
                "There are {} permission requests pending on {host_name}. Please review them in the Redstart app.",
                perms.len()
            ),
            None,
            host_name,
        );
    }

    let item = perms[0];
    let agent_opt = Some(item.agent_id.clone());
    let Some(perm) = item.permission.as_ref() else {
        return voice_reply(
            false,
            action,
            "Permission details were unavailable.".to_owned(),
            agent_opt,
            host_name,
        );
    };
    if approve && perm.has_questions {
        return voice_reply(
            false,
            action,
            "That permission prompt asks follow-up questions. Please answer it in the Redstart app."
                .to_owned(),
            agent_opt,
            host_name,
        );
    }

    let selected_option = if approve {
        perm.options
            .iter()
            .find(|o| o.kind == "allow_once")
            .or_else(|| perm.options.iter().find(|o| o.kind.starts_with("allow")))
            .map(|o| o.option_id.clone())
    } else {
        None
    };
    if approve && selected_option.is_none() {
        return voice_reply(
            false,
            action,
            "No allow option was advertised for the pending permission.".to_owned(),
            agent_opt,
            host_name,
        );
    }

    let input = ResolvePermissionInput {
        agent_id: item.agent_id.clone(),
        session_id: item.session_id.clone(),
        request_id_json: perm.request_id_json.clone(),
        option_id: selected_option,
        cancelled: !approve,
    };
    match resolve_attention_permission(state, &input).await {
        Ok(()) => {
            let verb = if approve { "Approved" } else { "Denied" };
            let title = sanitize_spoken_text(&perm.title, 80);
            voice_reply(
                true,
                action,
                format!("{verb} {title} for {}.", item.agent_label),
                agent_opt,
                host_name,
            )
        }
        Err(err) => voice_reply(
            false,
            action,
            format!("Could not resolve the permission request: {err:?}."),
            agent_opt,
            host_name,
        ),
    }
}

async fn handle_voice_cancel(state: &RouterState, host_name: &str) -> VoiceCommandResponse {
    let active = state.app.registry.active_turns();
    if active.is_empty() {
        return VoiceCommandResponse {
            ok: false,
            action: "cancel",
            spoken_response: format!("No active turns are running on {host_name}."),
            run_id: None,
            agent_id: None,
            host_name: host_name.to_owned(),
        };
    }
    let mut cancelled = 0usize;
    for turn in &active {
        if let Some(handle) = state.app.registry.get_running(&turn.agent_id) {
            let frame = json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": turn.session_id }
            })
            .to_string();
            if handle.send_line(frame).await.is_ok() {
                cancelled += 1;
            }
        }
    }
    let noun = if cancelled == 1 { "turn" } else { "turns" };
    VoiceCommandResponse {
        ok: cancelled > 0,
        action: "cancel",
        spoken_response: format!("Sent cancel to {cancelled} active {noun} on {host_name}."),
        run_id: None,
        agent_id: active.first().map(|t| t.agent_id.clone()),
        host_name: host_name.to_owned(),
    }
}

fn resolve_agent_target(
    registry: &AgentRegistry,
    explicit_id: Option<&str>,
    hint: Option<&str>,
) -> (String, String) {
    let catalog = registry.list_agents();
    for candidate in [explicit_id, hint].into_iter().flatten() {
        let needle = candidate.trim().to_ascii_lowercase();
        if needle.is_empty() {
            continue;
        }
        if let Some(spec) = catalog.agents.iter().find(|a| {
            a.id.eq_ignore_ascii_case(&needle)
                || a.label.eq_ignore_ascii_case(&needle)
                || a.label.to_ascii_lowercase().contains(&needle)
        }) {
            return (spec.id.clone(), spec.label.clone());
        }
    }
    let default_id = catalog.default;
    let label = registry.label_for_agent(&default_id);
    (default_id, label)
}

async fn handle_voice_prompt(
    state: &RouterState,
    req: &VoiceCommandRequest,
    agent_hint: Option<&str>,
    prompt_text: &str,
    host_name: &str,
) -> VoiceCommandResponse {
    let (agent_id, agent_label) =
        resolve_agent_target(&state.app.registry, req.agent_id.as_deref(), agent_hint);
    let cwd_path = req
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| state.app.registry.default_cwd.clone())
        .unwrap_or_else(|| PathBuf::from("."));
    let title = format!("Voice: {}", sanitize_spoken_text(prompt_text, 64));
    let start_req = StartDurableRunRequest {
        prompt: prompt_text.to_owned(),
        agent_id: Some(agent_id.clone()),
        cwd: Some(cwd_path.to_string_lossy().into_owned()),
        title: Some(title),
        recovery_policy: None,
        isolate_worktree: false,
        branch: None,
        base_ref: None,
    };
    match state.runs.start_background_run(&start_req, &cwd_path).await {
        Ok(run) => VoiceCommandResponse {
            ok: true,
            action: "prompt",
            spoken_response: format!(
                "Sent to {agent_label} on {host_name}. I will let you know when it finishes."
            ),
            run_id: Some(run.run_id),
            agent_id: Some(agent_id),
            host_name: host_name.to_owned(),
        },
        Err(err) => VoiceCommandResponse {
            ok: false,
            action: "prompt",
            spoken_response: format!("Could not start a turn with {agent_label}: {err:?}."),
            run_id: None,
            agent_id: Some(agent_id),
            host_name: host_name.to_owned(),
        },
    }
}
