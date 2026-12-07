use redstart_protocol::is_safe_elicitation_url;
use serde_json::{Map, Value, json};

use crate::agent_canonical::{CanonicalStdoutAction, NativeSteerRetryContext, RetryStdinRequest};
use crate::agent_turn_coord::SteerTransitionGuard;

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

fn steering_cap_enabled(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Object(obj) => obj
            .get("supported")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        _ => true,
    }
}

/// Inspects an upstream ACP `initialize` response to detect whether the agent explicitly
/// advertises native mid-turn steering (`_session/steering`).
#[must_use]
pub(crate) fn detect_native_steering(init_result: &Value) -> bool {
    let caps = init_result.get("agentCapabilities");
    let has_session_steer = caps
        .and_then(|c| c.get("sessionCapabilities"))
        .and_then(|sc| sc.get("steering"))
        .is_some_and(steering_cap_enabled);
    let has_caps_meta_steer = caps
        .and_then(|c| c.get("_meta"))
        .and_then(|m| m.get("steering"))
        .is_some_and(steering_cap_enabled);
    let has_top_meta_steer = init_result
        .get("_meta")
        .and_then(|m| m.get("steering"))
        .is_some_and(steering_cap_enabled);
    has_session_steer || has_caps_meta_steer || has_top_meta_steer
}

/// Pending native `_session/steering` RPC tracked until the upstream agent replies.
pub(crate) struct PendingNativeSteer {
    pub(crate) req_id: Value,
    pub(crate) session_id: Option<String>,
    pub(crate) expected_preempt_gen: Option<u64>,
    pub(crate) fallback_prompt_line: Option<String>,
    pub(crate) steer_guard: Option<SteerTransitionGuard>,
}

/// Captures a fallback `session/prompt` request for an outbound `_session/steering` RPC so
/// turn-end races (`outcome: "promptRequired"`) can transparently re-dispatch without dropping
/// the user's prompt, while preserving `SessionPreemptTracker` and `SteerTransitionGuard` state.
#[must_use]
pub(crate) fn build_pending_native_steer(
    req_id: Value,
    value: &Value,
    expected_preempt_gen: Option<u64>,
    steer_guard: Option<SteerTransitionGuard>,
) -> PendingNativeSteer {
    let session_id = value
        .get("params")
        .and_then(|params| params.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let fallback_prompt_line = session_id.as_deref().and_then(|sid| {
        let prompt = value
            .get("params")
            .and_then(|params| params.get("prompt"))
            .and_then(Value::as_array)
            .filter(|arr| !arr.is_empty())?;
        serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/prompt",
            "params": {
                "sessionId": sid,
                "prompt": prompt,
            }
        }))
        .ok()
    });
    PendingNativeSteer {
        req_id,
        session_id,
        expected_preempt_gen,
        fallback_prompt_line,
        steer_guard,
    }
}

/// Resolves an upstream JSON-RPC response to a pending `_session/steering` request.
///
/// Always returns any unused `SteerTransitionGuard` in the second tuple element so callers drop
/// it **after** releasing `canonical.inner` (preventing lock-order inversion with `active_turns`).
#[must_use]
pub(crate) fn resolve_native_steer_response(
    mut pending: PendingNativeSteer,
    resp_id: &Value,
    value: &mut Value,
) -> (Option<CanonicalStdoutAction>, Option<SteerTransitionGuard>) {
    let steer_guard = pending.steer_guard.take();
    if !value.get("error").is_none_or(Value::is_null) {
        return (None, steer_guard);
    }
    let Some(res) = value.get_mut("result").and_then(Value::as_object_mut) else {
        return (None, steer_guard);
    };
    let outcome = res
        .get("outcome")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match outcome {
        None => {
            res.entry("stopReason".to_owned())
                .or_insert_with(|| Value::String("steered".to_owned()));
            let act = serde_json::to_string(value)
                .ok()
                .map(CanonicalStdoutAction::Forward);
            (act, steer_guard)
        }
        Some(o)
            if o.eq_ignore_ascii_case("injected")
                || o.eq_ignore_ascii_case("accepted")
                || o.eq_ignore_ascii_case("steered") =>
        {
            res.entry("stopReason".to_owned())
                .or_insert_with(|| Value::String("steered".to_owned()));
            let act = serde_json::to_string(value)
                .ok()
                .map(CanonicalStdoutAction::Forward);
            (act, steer_guard)
        }
        Some(o)
            if o.eq_ignore_ascii_case("promptRequired")
                || o.eq_ignore_ascii_case("prompt_required") =>
        {
            if let Some(prompt_line) = pending.fallback_prompt_line {
                let (native_steer, returned_guard) = match pending.session_id {
                    Some(session_id) => (
                        Some(NativeSteerRetryContext {
                            session_id,
                            expected_preempt_gen: pending.expected_preempt_gen,
                            steer_guard,
                        }),
                        None,
                    ),
                    None => (None, steer_guard),
                };
                return (
                    Some(CanonicalStdoutAction::RetryStdin(RetryStdinRequest {
                        req_id: pending.req_id,
                        line: prompt_line,
                        native_steer,
                    })),
                    returned_guard,
                );
            }
            let msg = res
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Active turn finished before steering arrived; please resend prompt.");
            let act = serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": resp_id,
                "error": { "code": -32000, "message": msg }
            }))
            .ok()
            .map(CanonicalStdoutAction::Forward);
            (act, steer_guard)
        }
        Some(other) => {
            let fallback = format!("Native steering failed ({other})");
            let msg = res
                .get("reason")
                .or_else(|| res.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&fallback);
            let act = serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": resp_id,
                "error": { "code": -32000, "message": msg }
            }))
            .ok()
            .map(CanonicalStdoutAction::Forward);
            (act, steer_guard)
        }
    }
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
        assert!(detect_native_steering(&json!({
            "protocolVersion": 1,
            "_meta": { "steering": { "supported": true } }
        })));
        assert!(!detect_native_steering(&json!({
            "protocolVersion": 1,
            "_meta": { "steering": { "supported": false } }
        })));
        assert!(!detect_native_steering(&json!({
            "protocolVersion": 1,
            "agentCapabilities": { "_meta": { "steering": { "supported": false } } }
        })));
    }

    #[test]
    fn resolves_native_steering_outcomes_without_dropping_prompts() {
        let steer_req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "_session/steering",
            "params": {
                "sessionId": "s-omp",
                "prompt": [{"type": "text", "text": "Switch to tests"}]
            }
        });

        // 1. `outcome: "injected"` stamps stopReason: "steered" and forwards.
        let pending = build_pending_native_steer(json!(42), &steer_req, Some(7), None);
        let mut injected = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "result": { "outcome": "injected", "queue": "steering" }
        });
        let (Some(CanonicalStdoutAction::Forward(out)), None) =
            resolve_native_steer_response(pending, &json!(42), &mut injected)
        else {
            panic!("expected Forward");
        };
        let v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v["result"]["stopReason"], "steered");

        // 2. Absent `outcome` (generic ACP agent returning `{}`) still stamps stopReason: "steered".
        let pending = build_pending_native_steer(json!(43), &steer_req, Some(7), None);
        let mut generic = json!({ "jsonrpc": "2.0", "id": 43, "result": {} });
        let (Some(CanonicalStdoutAction::Forward(out)), None) =
            resolve_native_steer_response(pending, &json!(43), &mut generic)
        else {
            panic!("expected Forward");
        };
        let v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v["result"]["stopReason"], "steered");

        // 3. `outcome: "promptRequired"` retries as a standard `session/prompt` carrying preempt gen.
        let pending = build_pending_native_steer(json!(42), &steer_req, Some(9), None);
        let mut prompt_req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "result": { "outcome": "promptRequired", "queue": "steering" }
        });
        let (Some(CanonicalStdoutAction::RetryStdin(retry_req)), None) =
            resolve_native_steer_response(pending, &json!(42), &mut prompt_req)
        else {
            panic!("expected RetryStdin");
        };
        let retry: Value = serde_json::from_str(&retry_req.line).expect("json");
        assert_eq!(retry_req.req_id, 42);
        assert_eq!(retry["id"], 42);
        assert_eq!(retry["method"], "session/prompt");
        assert_eq!(retry["params"]["sessionId"], "s-omp");
        assert_eq!(retry["params"]["prompt"][0]["text"], "Switch to tests");
        let steer_ctx = retry_req.native_steer.expect("native steer context");
        assert_eq!(steer_ctx.session_id, "s-omp");
        assert_eq!(steer_ctx.expected_preempt_gen, Some(9));

        // 4. `outcome: "failed"` rewrites into JSON-RPC error carrying `reason`.
        let pending = build_pending_native_steer(json!(44), &steer_req, Some(7), None);
        let mut failed = json!({
            "jsonrpc": "2.0",
            "id": 44,
            "result": { "outcome": "failed", "reason": "Turn buffer locked" }
        });
        let (Some(CanonicalStdoutAction::Forward(out)), None) =
            resolve_native_steer_response(pending, &json!(44), &mut failed)
        else {
            panic!("expected Forward error");
        };
        let v: Value = serde_json::from_str(&out).expect("json");
        assert!(v.get("result").is_none());
        assert_eq!(v["error"]["code"], -32000);
        assert_eq!(v["error"]["message"], "Turn buffer locked");

        // 5. Upstream JSON-RPC error passes through untouched (returns None).
        let pending = build_pending_native_steer(json!(45), &steer_req, Some(7), None);
        let mut rpc_err = json!({
            "jsonrpc": "2.0",
            "id": 45,
            "error": { "code": -32601, "message": "Method not found" }
        });
        assert!(
            resolve_native_steer_response(pending, &json!(45), &mut rpc_err)
                .0
                .is_none()
        );
    }
}
