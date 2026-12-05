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

/// Validates that a URL-mode elicitation target uses an explicit `http://` or `https://` scheme
/// with a non-empty host and no ASCII control characters.
#[must_use]
pub fn is_safe_elicitation_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return false;
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"));
    let Some(after_scheme) = rest else {
        return false;
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    !host.is_empty() && !host.contains('@')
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
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Input requested")
        .to_owned();
    let elicitation_id = params
        .get("elicitationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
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
    let id = serde_json::from_str::<Value>(request_id_json)
        .unwrap_or_else(|_| Value::String(request_id_json.to_owned()));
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
        .filter_map(|(name, prop)| {
            let obj = prop.as_object()?;
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| prettify_field_name(name), ToOwned::to_owned);
            let description = obj
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let required = required_set.iter().any(|r| r == name);
            let default_value = obj.get("default").and_then(scalar_to_string);
            let (field_type, options) = extract_field_type_and_options(obj);
            Some(ElicitationField {
                name: name.clone(),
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
    let raw_type = obj.get("type").and_then(Value::as_str).unwrap_or("string");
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
            .filter_map(|v| {
                let item = v.as_object()?;
                let val = item.get("const").and_then(scalar_to_string)?;
                let label = item
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| val.clone(), ToOwned::to_owned);
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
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
        .enumerate()
        .filter_map(|(idx, v)| {
            let val = scalar_to_string(v)?;
            let label = enum_names
                .and_then(|names| names.get(idx))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| val.clone(), ToOwned::to_owned);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_form_and_url_elicitations_and_builds_responses() {
        let form_req = json!({
            "jsonrpc": "2.0",
            "id": 43,
            "method": "elicitation/create",
            "params": {
                "sessionId": "sess-1",
                "mode": "form",
                "message": "Choose refactor strategy",
                "requestedSchema": {
                    "type": "object",
                    "properties": {
                        "strategy": {
                            "type": "string",
                            "title": "Strategy",
                            "enum": ["conservative", "balanced"],
                            "enumNames": ["Conservative", "Balanced"],
                            "default": "balanced"
                        },
                        "dry_run": { "type": "boolean", "default": true }
                    },
                    "required": ["strategy"]
                }
            }
        });
        let parsed = parse_elicitation_request(&form_req).expect("form elicitation");
        assert_eq!(parsed.request_id_json, "43");
        assert_eq!(parsed.mode, "form");
        assert_eq!(parsed.fields.len(), 2);
        let strategy = parsed
            .fields
            .iter()
            .find(|f| f.name == "strategy")
            .expect("strategy field");
        assert_eq!(strategy.field_type, "enum");
        assert!(strategy.required);
        assert_eq!(strategy.options.len(), 2);
        assert_eq!(strategy.options[1].label, "Balanced");

        let mut content = Map::new();
        content.insert("strategy".to_owned(), json!("balanced"));
        let resp: Value =
            serde_json::from_str(&build_elicitation_response("43", "accept", Some(content)))
                .expect("resp");
        assert_eq!(resp["id"], 43);
        assert_eq!(resp["result"]["action"], "accept");
        assert_eq!(resp["result"]["content"]["strategy"], "balanced");

        let url_req = json!({
            "jsonrpc": "2.0",
            "id": "e-44",
            "method": "session/create_elicitation",
            "params": {
                "sessionId": "sess-1",
                "mode": "url",
                "elicitationId": "oauth-1",
                "url": "https://github.com/login/device",
                "message": "Authorize GitHub"
            }
        });
        let parsed_url = parse_elicitation_request(&url_req).expect("url elicitation");
        assert_eq!(parsed_url.mode, "url");
        assert_eq!(parsed_url.elicitation_id.as_deref(), Some("oauth-1"));
        assert_eq!(
            parsed_url.url.as_deref(),
            Some("https://github.com/login/device")
        );

        assert!(!is_safe_elicitation_url("javascript:alert(1)"));
        assert!(!is_safe_elicitation_url("file:///etc/passwd"));
        assert!(is_safe_elicitation_url("https://example.com/auth?id=1"));
    }

    #[test]
    fn parses_queue_update_and_elicitation_complete() {
        let q_notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-9",
                "update": {
                    "sessionUpdate": "_redstart_queue_update",
                    "items": [
                        { "id": "q-1", "text": "Run tests", "displayLabel": "Run tests", "attachmentCount": 0 }
                    ]
                }
            }
        });
        let (sid, items) = parse_queue_update(&q_notif).expect("queue update");
        assert_eq!(sid, "s-9");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "q-1");

        let comp = json!({
            "jsonrpc": "2.0",
            "method": "elicitation/complete",
            "params": { "sessionId": "s-9", "elicitationId": "oauth-1" }
        });
        assert_eq!(
            parse_elicitation_complete(&comp),
            Some(("s-9".to_owned(), "oauth-1".to_owned()))
        );
    }
}
