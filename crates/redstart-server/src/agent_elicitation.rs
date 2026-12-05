use redstart_protocol::is_safe_elicitation_url;
use serde_json::{Map, Value, json};

/// Ensures an outbound `initialize` JSON-RPC request forwarded to an upstream ACP agent
/// advertises Redstart's structured elicitation support (`form` + `url`) in `clientCapabilities`.
#[must_use]
pub(crate) fn inject_client_elicitation_capability(line: String) -> String {
    if !line.contains("\"initialize\"") {
        return line;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    if value.get("method").and_then(Value::as_str) != Some("initialize") {
        return line;
    }
    let Some(params) = value.get_mut("params").and_then(Value::as_object_mut) else {
        return line;
    };
    let caps = params
        .entry("clientCapabilities".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !caps.is_object() {
        *caps = Value::Object(Map::new());
    }
    if let Some(caps_obj) = caps.as_object_mut()
        && !caps_obj.contains_key("elicitation")
    {
        caps_obj.insert(
            "elicitation".to_owned(),
            json!({
                "form": {},
                "url": {}
            }),
        );
        if let Ok(rewritten) = serde_json::to_string(&value) {
            return rewritten;
        }
    }
    line
}

/// Auto-declines an outbound `elicitation/create` (or `session/create_elicitation`) request when
/// it uses `mode: "url"` (or omits `mode` while supplying `url`) with an unsafe/malformed URL so
/// malicious URLs are rejected at the host and never forwarded to clients.
#[must_use]
pub(crate) fn try_reject_unsafe_url_elicitation(
    value: &Value,
    method: &str,
    id: &Value,
) -> Option<String> {
    if method != "elicitation/create" && method != "session/create_elicitation" {
        return None;
    }
    let params = value.get("params")?;
    let raw_mode = params
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let has_url_field = params.get("url").is_some();
    let is_url_mode = raw_mode.is_some_and(|m| m.eq_ignore_ascii_case("url"))
        || (raw_mode.is_none() && has_url_field);
    if !is_url_mode {
        return None;
    }
    let is_safe = params
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(is_safe_elicitation_url);
    if is_safe {
        return None;
    }
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "action": "decline" }
    }))
    .ok()
}

/// Normalizes outbound ACP `elicitation/create` and legacy `session/create_elicitation`
/// requests into canonical Redstart-namespaced ACP v1 elicitation frames:
/// - Rewrites `session/create_elicitation` -> `elicitation/create`
/// - Trims and validates URL-mode targets against `http://` / `https://` (`is_safe_elicitation_url`)
/// - Stamps `params._meta.redstart = { "extension": "elicitation" }`
#[must_use]
pub(crate) fn normalize_elicitation_frame(value: &mut Value) -> bool {
    let Some(method) = value
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return false;
    };
    if method != "elicitation/create" && method != "session/create_elicitation" {
        return false;
    }
    let mut modified = false;
    if method == "session/create_elicitation"
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert(
            "method".to_owned(),
            Value::String("elicitation/create".to_owned()),
        );
        modified = true;
    }
    if let Some(params) = value.get_mut("params").and_then(Value::as_object_mut) {
        if let Some(raw_url) = params.get("url").and_then(Value::as_str).map(str::to_owned) {
            let trimmed = raw_url.trim();
            if !is_safe_elicitation_url(trimmed) {
                params.remove("url");
                modified = true;
            } else if trimmed != raw_url {
                params.insert("url".to_owned(), Value::String(trimmed.to_owned()));
                modified = true;
            }
        }
        let meta = params
            .entry("_meta".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !meta.is_object() {
            *meta = Value::Object(Map::new());
        }
        if let Some(meta_obj) = meta.as_object_mut() {
            meta_obj.insert("redstart".to_owned(), json!({ "extension": "elicitation" }));
            modified = true;
        }
    }
    modified
}

/// Builds a canonical ACP `config_option_update` frame from an updated `configOptions` snapshot.
#[must_use]
pub(crate) fn build_config_option_update_frame(
    session_id: &str,
    options: &[Value],
) -> Option<String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": options
            }
        }
    }))
    .ok()
}

/// Inspects an upstream ACP `initialize` response to detect whether the agent explicitly
/// advertises native mid-turn steering (`_session/steering`).
#[must_use]
pub(crate) fn detect_native_steering(init_result: &Value) -> bool {
    let caps = init_result.get("agentCapabilities");
    let has_session_steer = caps
        .and_then(|c| c.get("sessionCapabilities"))
        .and_then(|sc| sc.get("steering"))
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
    let has_meta_steer = caps
        .and_then(|c| c.get("_meta"))
        .and_then(|m| m.get("steering"))
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
    has_session_steer || has_meta_steer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_elicitation_client_capability_on_initialize() {
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"terminal":true}}}"#.to_owned();
        let out = inject_client_elicitation_capability(req);
        let v: Value = serde_json::from_str(&out).expect("json");
        assert!(v["params"]["clientCapabilities"]["elicitation"]["form"].is_object());
        assert!(v["params"]["clientCapabilities"]["elicitation"]["url"].is_object());
    }

    #[test]
    fn normalizes_legacy_elicitation_and_strips_unsafe_urls() {
        let mut frame = json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "session/create_elicitation",
            "params": {
                "sessionId": "s-1",
                "mode": "url",
                "url": "javascript:alert(1)",
                "message": "Sign in"
            }
        });
        assert!(normalize_elicitation_frame(&mut frame));
        assert_eq!(frame["method"], "elicitation/create");
        assert!(frame["params"].get("url").is_none());
        assert_eq!(
            frame["params"]["_meta"]["redstart"]["extension"],
            "elicitation"
        );
    }

    #[test]
    fn detects_native_steering_only_with_explicit_capability() {
        assert!(!detect_native_steering(&json!({"protocolVersion": 1})));
        assert!(!detect_native_steering(&json!({"protocolVersion": 2})));
        assert!(detect_native_steering(&json!({
            "protocolVersion": 1,
            "agentCapabilities": { "sessionCapabilities": { "steering": {} } }
        })));
    }
}
