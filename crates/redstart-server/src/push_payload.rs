use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};

use crate::agent_interactive_pending::InteractiveKind;

pub(crate) const MAX_PUSH_TITLE_CHARS: usize = 120;
pub(crate) const MAX_PUSH_BODY_CHARS: usize = 240;
pub const MAX_UNIFIEDPUSH_BYTES: usize = 3500;
const MAX_PUSH_HOST_ID_BYTES: usize = 128;
const MAX_PUSH_HOST_NAME_BYTES: usize = 128;
const MAX_PUSH_AGENT_ID_BYTES: usize = 128;
const MAX_PUSH_SESSION_ID_BYTES: usize = 256;
const MAX_UNIFIEDPUSH_TITLE_BYTES: usize = 256;
const MAX_UNIFIEDPUSH_BODY_BYTES: usize = 768;
const MAX_UNIFIEDPUSH_LINK_BYTES: usize = 1024;

/// Category of wake-up push notification event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PushEventKind {
    Permission,
    Elicitation,
    TurnCompleted,
    Schedule,
    Notify,
    Watch,
}

impl PushEventKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Elicitation => "elicitation",
            Self::TurnCompleted => "turn_completed",
            Self::Schedule => "schedule",
            Self::Notify => "notify",
            Self::Watch => "watch",
        }
    }

    #[must_use]
    pub const fn default_priority(self) -> PushPriority {
        match self {
            Self::Permission | Self::Elicitation | Self::Watch => PushPriority::High,
            Self::TurnCompleted | Self::Schedule | Self::Notify => PushPriority::Default,
        }
    }

    #[must_use]
    pub const fn ntfy_tags(self) -> &'static str {
        match self {
            Self::Permission => "warning,bell",
            Self::Elicitation => "question,bell",
            Self::TurnCompleted => "white_check_mark",
            Self::Schedule => "calendar",
            Self::Notify => "bell",
            Self::Watch => "rotating_light",
        }
    }

    #[must_use]
    pub(crate) const fn allows_dedup(self) -> bool {
        !matches!(self, Self::Permission | Self::Elicitation)
    }
}

/// Priority hint mapped to `ntfy` Priority headers and client notification channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushPriority {
    Default,
    High,
}

impl PushPriority {
    #[must_use]
    pub(crate) const fn ntfy_header(self) -> &'static str {
        match self {
            Self::Default => "3",
            Self::High => "4",
        }
    }
}

/// Event payload queued for asynchronous delivery to matching push endpoints.
#[derive(Debug, Clone)]
pub struct PushEventPayload {
    pub event: PushEventKind,
    pub title: String,
    pub body: String,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub priority: Option<PushPriority>,
}

/// Result of an immediate push delivery attempt (used by `POST /api/push/endpoints/{id}/test`).
#[derive(Debug, Clone, Serialize)]
pub struct PushDeliveryOutcome {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    pub message: String,
}

pub(crate) fn parse_phone_action_notify(raw: &str) -> Option<PushEventPayload> {
    if !raw.contains("\"notify\"") {
        return None;
    }
    let val = serde_json::from_str::<Value>(raw).ok()?;
    let params = val.get("params")?;
    if params.get("action").and_then(Value::as_str) != Some("notify") {
        return None;
    }
    let title = params
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Redstart")
        .to_owned();
    let body = params
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let agent_id = params
        .get("agentId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let event = if params
        .get("scheduleId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        PushEventKind::Schedule
    } else if params
        .get("watchId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        PushEventKind::Watch
    } else {
        PushEventKind::Notify
    };
    Some(PushEventPayload {
        event,
        title,
        body,
        agent_id,
        session_id,
        priority: None,
    })
}

/// Extracts a concise, sanitized title and body for an interactive permission or elicitation frame.
#[must_use]
pub(crate) fn extract_interactive_push_summary(
    kind: InteractiveKind,
    frame: &Value,
) -> (String, String) {
    let params = frame.get("params");
    match kind {
        InteractiveKind::Permission => {
            let tool_title = params
                .and_then(|p| p.get("toolCall"))
                .and_then(|t| t.get("title").or_else(|| t.get("name")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Tool call requires approval");
            (
                "Permission Required".to_owned(),
                sanitize_push_text(tool_title, MAX_PUSH_BODY_CHARS),
            )
        }
        InteractiveKind::Elicitation => {
            let message = params
                .and_then(|p| p.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Agent requested input");
            (
                "Input Requested".to_owned(),
                sanitize_push_text(message, MAX_PUSH_BODY_CHARS),
            )
        }
    }
}

/// Builds a host-scoped `redstart://open` deep link with strictly percent-encoded parameters
/// and zero authentication tokens or secrets.
#[must_use]
pub fn build_deep_link(
    host_id: &str,
    host_name: &str,
    session_id: Option<&str>,
    agent_id: Option<&str>,
) -> String {
    let Ok(mut url) = reqwest::Url::parse("redstart://open") else {
        return "redstart://open".to_owned();
    };
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("host_id", host_id);
        pairs.append_pair("host_name", host_name);
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            pairs.append_pair("session_id", sid);
        }
        if let Some(aid) = agent_id.map(str::trim).filter(|s| !s.is_empty()) {
            pairs.append_pair("agent_id", aid);
        }
    }
    url.to_string()
}

/// Collapses whitespace, strips control characters, and truncates to `max_chars` cleanly.
#[must_use]
pub fn sanitize_push_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (count, ch) in collapsed.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn sanitize_ascii_header_value(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    for ch in raw.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii() && (' '..='~').contains(&ch) {
            out.push(ch);
        } else if ch == '·' {
            out.push('-');
        } else if ch == '…' && out.len() + 3 <= max_len {
            out.push_str("...");
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "Redstart".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn truncate_utf8_bytes_with_ellipsis(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_owned();
    }
    if max_bytes == 0 {
        return String::new();
    }
    let ellipsis = '…';
    let ellipsis_len = ellipsis.len_utf8();
    if max_bytes <= ellipsis_len {
        let mut out = String::new();
        for ch in raw.chars() {
            if out.len() + ch.len_utf8() > max_bytes {
                break;
            }
            out.push(ch);
        }
        return out;
    }
    let budget = max_bytes - ellipsis_len;
    let mut end = 0;
    for (idx, ch) in raw.char_indices() {
        let next = idx + ch.len_utf8();
        if next > budget {
            break;
        }
        end = next;
    }
    let mut out = String::with_capacity(end + ellipsis_len);
    out.push_str(&raw[..end]);
    out.push(ellipsis);
    out
}

struct CompactPushJson {
    event: &'static str,
    title: String,
    body: String,
    host_id: String,
    host_name: Option<String>,
    agent_id: Option<String>,
    session_id: Option<String>,
    deep_link: Option<String>,
    timestamp: Option<u64>,
}

impl CompactPushJson {
    fn render(&self) -> String {
        let mut obj = serde_json::Map::new();
        obj.insert("v".to_owned(), json!(1));
        obj.insert("event".to_owned(), json!(self.event));
        obj.insert("title".to_owned(), json!(self.title));
        obj.insert("body".to_owned(), json!(self.body));
        obj.insert("host_id".to_owned(), json!(self.host_id));
        if let Some(ref host_name) = self.host_name {
            obj.insert("host_name".to_owned(), json!(host_name));
        }
        if let Some(ref aid) = self.agent_id {
            obj.insert("agent_id".to_owned(), json!(aid));
        }
        if let Some(ref sid) = self.session_id {
            obj.insert("session_id".to_owned(), json!(sid));
        }
        if let Some(ref link) = self.deep_link {
            obj.insert("deep_link".to_owned(), json!(link));
        }
        if let Some(ts) = self.timestamp {
            obj.insert("timestamp".to_owned(), json!(ts));
        }
        Value::Object(obj).to_string()
    }
}

pub(crate) fn build_compact_json_body(
    payload: &PushEventPayload,
    host_id: &str,
    host_name: &str,
    deep_link: &str,
    include_timestamp: bool,
) -> String {
    let clean_title = sanitize_push_text(&payload.title, MAX_PUSH_TITLE_CHARS);
    let clean_body = sanitize_push_text(&payload.body, MAX_PUSH_BODY_CHARS);
    if include_timestamp {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        return CompactPushJson {
            event: payload.event.as_str(),
            title: clean_title,
            body: clean_body,
            host_id: host_id.to_owned(),
            host_name: Some(host_name.to_owned()),
            agent_id: payload.agent_id.clone(),
            session_id: payload.session_id.clone(),
            deep_link: Some(deep_link.to_owned()),
            timestamp: Some(now),
        }
        .render();
    }

    let clean_host_id = truncate_utf8_bytes_with_ellipsis(
        &sanitize_push_text(host_id, MAX_PUSH_HOST_ID_BYTES),
        MAX_PUSH_HOST_ID_BYTES,
    );
    let clean_host_name = truncate_utf8_bytes_with_ellipsis(
        &sanitize_push_text(host_name, MAX_PUSH_HOST_NAME_BYTES),
        MAX_PUSH_HOST_NAME_BYTES,
    );
    let bounded_agent = payload
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= MAX_PUSH_AGENT_ID_BYTES)
        .map(str::to_owned);
    let bounded_session = payload
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= MAX_PUSH_SESSION_ID_BYTES)
        .map(str::to_owned);
    let bounded_link = if deep_link.len() <= MAX_UNIFIEDPUSH_LINK_BYTES {
        Some(deep_link.to_owned())
    } else {
        let rebuilt = build_deep_link(
            &clean_host_id,
            &clean_host_name,
            bounded_session.as_deref(),
            bounded_agent.as_deref(),
        );
        (rebuilt.len() <= MAX_UNIFIEDPUSH_LINK_BYTES).then_some(rebuilt)
    };

    let mut msg = CompactPushJson {
        event: payload.event.as_str(),
        title: truncate_utf8_bytes_with_ellipsis(&clean_title, MAX_UNIFIEDPUSH_TITLE_BYTES),
        body: truncate_utf8_bytes_with_ellipsis(&clean_body, MAX_UNIFIEDPUSH_BODY_BYTES),
        host_id: clean_host_id,
        host_name: (!clean_host_name.is_empty()).then_some(clean_host_name),
        agent_id: bounded_agent,
        session_id: bounded_session,
        deep_link: bounded_link,
        timestamp: None,
    };

    fit_within_unifiedpush_cap(&mut msg)
}

fn fit_within_unifiedpush_cap(msg: &mut CompactPushJson) -> String {
    let mut rendered = msg.render();
    if rendered.len() <= MAX_UNIFIEDPUSH_BYTES {
        return rendered;
    }
    for cap in [256, 128, 64, 0] {
        msg.body = truncate_utf8_bytes_with_ellipsis(&msg.body, cap);
        rendered = msg.render();
        if rendered.len() <= MAX_UNIFIEDPUSH_BYTES {
            return rendered;
        }
    }
    for drop_step in 0..4 {
        match drop_step {
            0 => msg.deep_link = None,
            1 => msg.session_id = None,
            2 => msg.agent_id = None,
            _ => msg.host_name = None,
        }
        rendered = msg.render();
        if rendered.len() <= MAX_UNIFIEDPUSH_BYTES {
            return rendered;
        }
    }
    for cap in [128, 64, 32, 0] {
        msg.title = truncate_utf8_bytes_with_ellipsis(&msg.title, cap);
        rendered = msg.render();
        if rendered.len() <= MAX_UNIFIEDPUSH_BYTES {
            return rendered;
        }
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unifiedpush_json_strictly_respects_max_bytes_under_adversarial_fields() {
        let emoji_title = "🚀".repeat(120);
        let escaped_body = "\"\\🔥".repeat(200);
        let huge_session = "日本語/세션/🚀".repeat(300);
        let huge_host = "Homelab🔥Box/".repeat(250);
        let huge_agent = "agent-".repeat(100);
        let payload = PushEventPayload {
            event: PushEventKind::Permission,
            title: emoji_title,
            body: escaped_body,
            agent_id: Some(huge_agent),
            session_id: Some(huge_session.clone()),
            priority: Some(PushPriority::High),
        };
        let huge_link = build_deep_link(
            "host-uuid-1",
            &huge_host,
            Some(&huge_session),
            payload.agent_id.as_deref(),
        );
        assert!(
            huge_link.len() > MAX_UNIFIEDPUSH_BYTES,
            "test fixture should exceed UnifiedPush cap before bounding"
        );

        let body = build_compact_json_body(&payload, "host-uuid-1", &huge_host, &huge_link, false);
        assert!(
            body.len() <= MAX_UNIFIEDPUSH_BYTES,
            "UnifiedPush payload was {} bytes (> {MAX_UNIFIEDPUSH_BYTES})",
            body.len()
        );
        let parsed: Value = serde_json::from_str(&body).expect("valid JSON");
        assert_eq!(parsed["v"], 1);
        assert_eq!(parsed["event"], "permission");
        assert_eq!(parsed["host_id"], "host-uuid-1");
    }
}
