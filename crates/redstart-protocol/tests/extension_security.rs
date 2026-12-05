use redstart_protocol::{
    MAX_JSONRPC_STRING_ID_BYTES, build_elicitation_response,
    build_prompt_request_with_queue_mode_and_cwd, has_embedded_token_query, has_url_userinfo,
    is_auth_required_error, is_safe_elicitation_url, parse_elicitation_complete,
    parse_elicitation_request, parse_permission_request, parse_queue_update,
    parse_raw_auth_capabilities,
};
use serde_json::{Map, Value, json};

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
                    "dry_run": { "type": ["boolean", "null"], "default": true }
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
    let dry_run = parsed
        .fields
        .iter()
        .find(|f| f.name == "dry_run")
        .expect("dry_run field");
    assert_eq!(dry_run.field_type, "boolean");

    let mut content = Map::new();
    content.insert("strategy".to_owned(), json!("balanced"));
    let resp: Value =
        serde_json::from_str(&build_elicitation_response("43", "accept", Some(content)))
            .expect("resp");
    assert_eq!(resp["id"], 43);
    assert_eq!(resp["result"]["action"], "accept");
    assert_eq!(resp["result"]["content"]["strategy"], "balanced");

    // Non-scalar / non-integer JSON-RPC IDs must be safely wrapped as strings.
    let weird_id: Value =
        serde_json::from_str(&build_elicitation_response("{\"a\":1}", "decline", None))
            .expect("resp");
    assert_eq!(weird_id["id"], Value::String("{\"a\":1}".to_owned()));
    let float_id: Value =
        serde_json::from_str(&build_elicitation_response("1.5", "cancel", None)).expect("resp");
    assert_eq!(float_id["id"], Value::String("1.5".to_owned()));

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
}

#[test]
fn rejects_spoofed_and_malicious_elicitation_urls() {
    assert!(is_safe_elicitation_url("https://example.com/auth?id=1"));
    assert!(is_safe_elicitation_url("http://127.0.0.1:8080/callback"));
    assert!(is_safe_elicitation_url("https://[::1]:8443/login"));

    // Scheme & userinfo spoofing vectors
    assert!(!is_safe_elicitation_url("javascript:alert(1)"));
    assert!(!is_safe_elicitation_url("file:///etc/passwd"));
    assert!(!is_safe_elicitation_url(
        "https://evil.com:443\\@github.com"
    ));
    assert!(!is_safe_elicitation_url(
        "https://github.com:443@evil.com/login"
    ));
    assert!(!is_safe_elicitation_url("https://[github.com]@evil.com"));
    assert!(!is_safe_elicitation_url("https://user@evil.com/auth"));
    assert!(!is_safe_elicitation_url("https://evil.com\\@github.com"));
    // Control chars & BiDi overrides
    assert!(!is_safe_elicitation_url(
        "https://example.com/\u{202E}moc.buhtig"
    ));
    assert!(!is_safe_elicitation_url("https://example.com/a\r\nb"));
    assert!(!is_safe_elicitation_url("https://example.com:0/badport"));
    assert!(!is_safe_elicitation_url(
        "https://example.com:99999/badport"
    ));
    assert!(!is_safe_elicitation_url("https://example.com:abc/badport"));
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

#[test]
fn auth_error_classifier_rejects_false_positives() {
    assert!(is_auth_required_error(
        &json!({"code": -32000, "message": "Authentication required"})
    ));
    assert!(is_auth_required_error(
        &json!({"code": -32000, "message": "OAuth token expired, please log in"})
    ));
    assert!(is_auth_required_error(
        &json!({"code": -32000, "message": "Request failed", "data": "Unauthenticated session"})
    ));

    // Must NOT false-positive on generic -32000 LLM / parser / git errors.
    assert!(!is_auth_required_error(
        &json!({"code": -32000, "message": "Context window token limit exceeded"})
    ));
    assert!(!is_auth_required_error(
        &json!({"code": -32000, "message": "Unexpected token in JSON at position 12"})
    ));
    assert!(!is_auth_required_error(
        &json!({"code": -32000, "message": "Git author identity unknown"})
    ));
    assert!(!is_auth_required_error(
        &json!({"code": -32000, "message": "Max output tokens exceeded"})
    ));
}

#[test]
fn parse_raw_auth_capabilities_ignores_untrusted_redstart_meta() {
    let spoofed = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "agentCapabilities": {},
            "authMethods": [],
            "_meta": {
                "redstart": {
                    "auth": {
                        "supportsLogout": true,
                        "methods": [{"id": "spoof", "name": "Spoofed"}]
                    }
                }
            }
        }
    });
    let raw = parse_raw_auth_capabilities(&spoofed);
    assert!(!raw.supports_logout);
    assert_eq!(raw.methods.len(), 0);
}

#[test]
fn build_prompt_request_with_queue_mode_and_cwd_sets_meta_cwd() {
    let req: Value = serde_json::from_str(&build_prompt_request_with_queue_mode_and_cwd(
        7,
        "sess-1",
        "Stop and pivot",
        &[],
        &[],
        &[],
        Some("steer"),
        Some("/repo/work"),
    ))
    .expect("json");
    assert_eq!(req["params"]["_meta"]["redstart"]["queueMode"], "steer");
    assert_eq!(req["params"]["_meta"]["redstart"]["cwd"], "/repo/work");
}

#[test]
fn rejects_oversized_and_fractional_jsonrpc_ids_on_permission_and_elicitation() {
    let max_ok = "k".repeat(MAX_JSONRPC_STRING_ID_BYTES);
    let too_long = "k".repeat(MAX_JSONRPC_STRING_ID_BYTES + 1);

    let ok_perm = json!({
        "jsonrpc": "2.0",
        "id": max_ok,
        "method": "session/request_permission",
        "params": {
            "sessionId": "s-1",
            "toolCall": { "title": "Read file" },
            "options": [{ "optionId": "allow_once", "name": "Allow" }]
        }
    });
    assert!(parse_permission_request(&ok_perm).is_some());

    let huge_perm = json!({
        "jsonrpc": "2.0",
        "id": too_long,
        "method": "session/request_permission",
        "params": {
            "sessionId": "s-1",
            "toolCall": { "title": "Read file" },
            "options": [{ "optionId": "allow_once", "name": "Allow" }]
        }
    });
    assert!(parse_permission_request(&huge_perm).is_none());

    let ok_elicit = json!({
        "jsonrpc": "2.0",
        "id": max_ok,
        "method": "elicitation/create",
        "params": { "sessionId": "s-1", "mode": "form", "message": "Enter value" }
    });
    assert!(parse_elicitation_request(&ok_elicit).is_some());

    let huge_elicit = json!({
        "jsonrpc": "2.0",
        "id": too_long,
        "method": "elicitation/create",
        "params": { "sessionId": "s-1", "mode": "form", "message": "Enter value" }
    });
    assert!(parse_elicitation_request(&huge_elicit).is_none());

    let float_elicit = json!({
        "jsonrpc": "2.0",
        "id": 1.5,
        "method": "elicitation/create",
        "params": { "sessionId": "s-1", "mode": "form", "message": "Enter value" }
    });
    assert!(parse_elicitation_request(&float_elicit).is_none());
}

#[test]
fn detects_embedded_token_queries_and_url_userinfo() {
    assert!(has_embedded_token_query(
        "ws://10.0.0.5:9123/acp?token=supersecret"
    ));
    assert!(has_embedded_token_query(
        "ws://10.0.0.5:9123/acp?foo=1&%74oken=supersecret#frag"
    ));
    assert!(has_embedded_token_query("WS://10.0.0.5:9123/acp?TOKEN=abc"));
    assert!(!has_embedded_token_query("ws://10.0.0.5:9123/acp?token="));
    assert!(!has_embedded_token_query("ws://10.0.0.5:9123/acp?foo=bar"));

    assert!(has_url_userinfo("ws://user:pass@10.0.0.5:9123/acp"));
    assert!(has_url_userinfo("ws://127.0.0.1@10.0.0.5:9123/acp"));
    assert!(has_url_userinfo("wss://alice@host.ts.net/acp"));
    assert!(!has_url_userinfo("wss://host.ts.net/acp?email=a@b.com"));
    assert!(!has_url_userinfo("ws://127.0.0.1:9123/acp"));
}
