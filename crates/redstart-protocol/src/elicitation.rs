use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// A selectable option inside a form-mode ACP `elicitation/create` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

/// A parsed JSON-Schema form field inside an ACP `elicitation/create` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationField {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    /// One of `"string"`, `"number"`, `"integer"`, `"boolean"`, `"enum"`, `"multi_enum"`.
    pub field_type: String,
    pub required: bool,
    pub options: Vec<ElicitationOption>,
    pub default_value: Option<String>,
}

/// A parsed inbound ACP `elicitation/create` (or legacy `session/create_elicitation`) request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationPrompt {
    /// Raw JSON-serialized JSON-RPC `id` (supports both numeric and string IDs cleanly).
    pub request_id_json: String,
    pub session_id: String,
    /// `"form"` or `"url"`.
    pub mode: String,
    pub message: String,
    pub elicitation_id: Option<String>,
    pub url: Option<String>,
    pub fields: Vec<ElicitationField>,
}

/// A queued follow-up prompt item pushed via the Redstart `_redstart_queue_update` extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedPromptSnapshotItem {
    pub id: String,
    pub text: String,
    pub display_label: String,
    pub attachment_count: u32,
}

const MAX_ELICITATION_URL_LEN: usize = 2048;
const MAX_ELICITATION_MESSAGE_LEN: usize = 2048;
const MAX_ELICITATION_TEXT_LEN: usize = 512;
const MAX_ELICITATION_FIELDS: usize = 32;
const MAX_ELICITATION_OPTIONS: usize = 64;

fn is_forbidden_url_char(ch: char) -> bool {
    let cp = u32::from(ch);
    cp <= 0x20
        || cp == 0x7f
        || (0x80..=0x9f).contains(&cp)
        || (0x202a..=0x202e).contains(&cp)
        || (0x2066..=0x2069).contains(&cp)
        || ch == '\\'
}

fn clamp_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

/// Validates that a URL-mode elicitation target uses an explicit `http://` or `https://` scheme
/// with a non-empty host, no userinfo (`@`), no backslashes, and no control or bidirectional characters.
#[must_use]
pub fn is_safe_elicitation_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_ELICITATION_URL_LEN
        || trimmed.chars().any(is_forbidden_url_char)
    {
        return false;
    }
    let Some(after_scheme) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((h, rest)) = bracketed.split_once(']') else {
            return false;
        };
        if rest.is_empty() {
            (h, None)
        } else if let Some(p) = rest.strip_prefix(':') {
            (h, Some(p))
        } else {
            return false;
        }
    } else {
        if authority.contains('[') || authority.contains(']') {
            return false;
        }
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return false;
    }
    if let Some(p) = port
        && (p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
            || p.parse::<u16>().ok().is_none_or(|n| n == 0))
    {
        return false;
    }
    true
}

/// Parses an inbound `elicitation/create` (or `session/create_elicitation`) JSON-RPC request.
#[must_use]
pub fn parse_elicitation_request(request: &Value) -> Option<ElicitationPrompt> {
    let method = request.get("method")?.as_str()?;
    if method != "elicitation/create" && method != "session/create_elicitation" {
        return None;
    }
    let id = request.get("id")?;
    if !matches!(id, Value::Number(_) | Value::String(_)) {
        return None;
    }
    let request_id_json = serde_json::to_string(id).ok()?;
    let params = request.get("params")?;
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let raw_mode = params
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mode = match raw_mode {
        Some(m) if m.eq_ignore_ascii_case("url") => "url".to_owned(),
        Some(m) if m.eq_ignore_ascii_case("form") => "form".to_owned(),
        None if params.get("url").and_then(Value::as_str).is_some() => "url".to_owned(),
        _ => "form".to_owned(),
    };
    let message = clamp_chars(
        params
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Input requested"),
        MAX_ELICITATION_MESSAGE_LEN,
    );
    let elicitation_id = params
        .get("elicitationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clamp_chars(s, MAX_ELICITATION_TEXT_LEN));
    let url = params
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| is_safe_elicitation_url(u))
        .map(ToOwned::to_owned);
    let fields = if mode == "form" {
        parse_requested_schema_fields(params.get("requestedSchema"))
    } else {
        Vec::new()
    };

    Some(ElicitationPrompt {
        request_id_json,
        session_id,
        mode,
        message,
        elicitation_id,
        url,
        fields,
    })
}

/// Parses an inbound `elicitation/complete` notification into `(session_id, elicitation_id)`.
#[must_use]
pub fn parse_elicitation_complete(notification: &Value) -> Option<(String, String)> {
    if notification.get("method")?.as_str()? != "elicitation/complete" {
        return None;
    }
    let params = notification.get("params")?;
    let elicitation_id = params
        .get("elicitationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some((session_id, elicitation_id))
}

/// Builds a spec-compliant JSON-RPC 2.0 response to an ACP `elicitation/create` request.
///
/// `action` is normalized to `"accept"`, `"decline"`, or `"cancel"` (unknown values map to `"cancel"`).
#[must_use]
pub fn build_elicitation_response(
    request_id_json: &str,
    action: &str,
    content: Option<Map<String, Value>>,
) -> String {
    let id = match serde_json::from_str::<Value>(request_id_json) {
        Ok(Value::String(s)) => Value::String(s),
        Ok(Value::Number(n)) if n.is_i64() || n.is_u64() => Value::Number(n),
        _ => Value::String(request_id_json.to_owned()),
    };
    let normalized_action = match action.trim().to_ascii_lowercase().as_str() {
        "accept" => "accept",
        "decline" => "decline",
        _ => "cancel",
    };
    let mut result = Map::new();
    result.insert(
        "action".to_owned(),
        Value::String(normalized_action.to_owned()),
    );
    if normalized_action == "accept"
        && let Some(values) = content
    {
        result.insert("content".to_owned(), Value::Object(values));
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": Value::Object(result),
    })
    .to_string()
}

/// Parses a Redstart `_redstart_queue_update` `session/update` notification into
/// `(session_id, queued_items)`.
#[must_use]
pub fn parse_queue_update(notification: &Value) -> Option<(String, Vec<QueuedPromptSnapshotItem>)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "_redstart_queue_update" {
        return None;
    }
    let items = update
        .get("items")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_owned();
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let display_label = item
                .get("displayLabel")
                .or_else(|| item.get("display_label"))
                .and_then(Value::as_str)
                .unwrap_or(&text)
                .to_owned();
            let attachment_count = item
                .get("attachmentCount")
                .or_else(|| item.get("attachment_count"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            Some(QueuedPromptSnapshotItem {
                id,
                text,
                display_label,
                attachment_count,
            })
        })
        .collect();
    Some((session_id, items))
}

fn parse_requested_schema_fields(schema: Option<&Value>) -> Vec<ElicitationField> {
    let Some(schema_obj) = schema.and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some(props) = schema_obj.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let required_set: Vec<&str> = schema_obj
        .get("required")
        .and_then(Value::as_array)
        .map_or_default(|arr| arr.iter().filter_map(Value::as_str).collect());

    props
        .iter()
        .take(MAX_ELICITATION_FIELDS)
        .filter_map(|(name, prop)| {
            let obj = prop.as_object()?;
            let title = clamp_chars(
                obj.get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&prettify_field_name(name)),
                MAX_ELICITATION_TEXT_LEN,
            );
            let description = obj
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| clamp_chars(s, MAX_ELICITATION_TEXT_LEN));
            let required = required_set.iter().any(|r| r == name);
            let default_value = obj
                .get("default")
                .and_then(scalar_to_string)
                .map(|s| clamp_chars(&s, MAX_ELICITATION_TEXT_LEN));
            let (field_type, options) = extract_field_type_and_options(obj);
            Some(ElicitationField {
                name: clamp_chars(name, MAX_ELICITATION_TEXT_LEN),
                title,
                description,
                field_type,
                required,
                options,
                default_value,
            })
        })
        .collect()
}

fn extract_field_type_and_options(obj: &Map<String, Value>) -> (String, Vec<ElicitationOption>) {
    let raw_type = obj
        .get("type")
        .and_then(|t| {
            t.as_str().or_else(|| {
                t.as_array()
                    .and_then(|arr| arr.iter().filter_map(Value::as_str).find(|s| *s != "null"))
            })
        })
        .unwrap_or("string");
    if raw_type == "array" {
        let item_opts = obj
            .get("items")
            .and_then(Value::as_object)
            .map_or_default(extract_options_from_schema);
        if !item_opts.is_empty() {
            return ("multi_enum".to_owned(), item_opts);
        }
    }
    let opts = extract_options_from_schema(obj);
    if !opts.is_empty() {
        return ("enum".to_owned(), opts);
    }
    let normalized_type = match raw_type {
        "boolean" => "boolean",
        "integer" => "integer",
        "number" => "number",
        _ => "string",
    };
    (normalized_type.to_owned(), Vec::new())
}

fn extract_options_from_schema(obj: &Map<String, Value>) -> Vec<ElicitationOption> {
    if let Some(variants) = obj
        .get("oneOf")
        .or_else(|| obj.get("anyOf"))
        .and_then(Value::as_array)
    {
        let parsed: Vec<ElicitationOption> = variants
            .iter()
            .take(MAX_ELICITATION_OPTIONS)
            .filter_map(|v| {
                let item = v.as_object()?;
                let val = clamp_chars(
                    &item.get("const").and_then(scalar_to_string)?,
                    MAX_ELICITATION_TEXT_LEN,
                );
                let label = clamp_chars(
                    item.get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&val),
                    MAX_ELICITATION_TEXT_LEN,
                );
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| clamp_chars(s, MAX_ELICITATION_TEXT_LEN));
                Some(ElicitationOption {
                    value: val,
                    label,
                    description,
                })
            })
            .collect();
        if !parsed.is_empty() {
            return parsed;
        }
    }
    let Some(enum_vals) = obj.get("enum").and_then(Value::as_array) else {
        return Vec::new();
    };
    let enum_names = obj.get("enumNames").and_then(Value::as_array);
    enum_vals
        .iter()
        .take(MAX_ELICITATION_OPTIONS)
        .enumerate()
        .filter_map(|(idx, v)| {
            let val = clamp_chars(&scalar_to_string(v)?, MAX_ELICITATION_TEXT_LEN);
            let label = clamp_chars(
                enum_names
                    .and_then(|names| names.get(idx))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&val),
                MAX_ELICITATION_TEXT_LEN,
            );
            Some(ElicitationOption {
                value: val,
                label,
                description: None,
            })
        })
        .collect()
}

fn scalar_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn prettify_field_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut capitalize_next = true;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' {
            out.push(' ');
            capitalize_next = true;
        } else if capitalize_next {
            out.extend(ch.to_uppercase());
            capitalize_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}
