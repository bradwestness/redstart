use super::*;

#[test]
fn negotiates_canonical_version_and_stamps_init_meta() {
    let req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"_meta":{"redstart":{"supportedCanonicalVersions":[1,2]}}}}"#;
    let versions = extract_client_canonical_versions(req);
    assert_eq!(versions, vec![1, 2]);
    let negotiated = negotiate_canonical_version(&versions);
    assert_eq!(negotiated, 1);

    let mut res = json!({ "protocolVersion": 1, "agentInfo": { "name": "qwen-code" } });
    stamp_canonical_init_meta(&mut res, negotiated);
    assert_eq!(res["_meta"]["redstart"]["canonicalVersion"], 1);
    assert_eq!(res["_meta"]["redstart"]["normalized"], true);
    assert!(res["_meta"]["redstart"]["hostId"].is_string());
    assert!(res["_meta"]["redstart"]["hostName"].is_string());
}

#[test]
fn normalizes_outbound_noise_config_options_diffs_and_errors() {
    let empty_chunk = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": ""}, "_meta": {"executionLifecycle": {"phase": "started"}}}}
    })
    .to_string();
    assert_eq!(normalize_outbound_frame(empty_chunk), OutboundAction::Drop);

    let life_tool = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc1", "_meta": {"toolLifecycle": {"phase": "started"}}}}
    })
    .to_string();
    assert_eq!(normalize_outbound_frame(life_tool), OutboundAction::Drop);

    let diff_tool = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc1", "status": "completed", "rawInput": {}, "content": [{"type": "diff", "path": "a.rs", "oldText": null, "newText": "hi"}]}}
    })
    .to_string();
    let OutboundAction::Forward(norm_diff) = normalize_outbound_frame(diff_tool) else {
        panic!("expected forward");
    };
    let v: Value = serde_json::from_str(&norm_diff).expect("json");
    assert_eq!(v["params"]["update"]["content"][0]["oldText"], "");
    assert!(v["params"]["update"].get("rawInput").is_none());

    let gemini_new = json!({
        "jsonrpc": "2.0", "id": 2,
        "result": {
            "sessionId": "g-1",
            "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}]},
            "models": {"currentModelId": "gemini-2.5-pro", "availableModels": [{"modelId": "gemini-2.5-pro", "name": "Pro"}]}
        }
    })
    .to_string();
    let OutboundAction::Forward(norm_gem) = normalize_outbound_frame(gemini_new) else {
        panic!("expected forward");
    };
    let gv: Value = serde_json::from_str(&norm_gem).expect("json");
    assert_eq!(gv["result"]["configOptions"].as_array().unwrap().len(), 2);

    let goose_err = json!({
        "jsonrpc": "2.0", "id": 3,
        "error": {"code": -32603, "message": "Internal error", "data": "Provider unavailable"}
    })
    .to_string();
    let OutboundAction::Forward(norm_err) = normalize_outbound_frame(goose_err) else {
        panic!("expected forward");
    };
    let ev: Value = serde_json::from_str(&norm_err).expect("json");
    assert_eq!(ev["error"]["message"], "Provider unavailable");
}

#[test]
fn rejects_unsupported_vendor_agent_requests_with_method_not_found() {
    for req in [
        r#"{"jsonrpc":"2.0","id":0,"method":"craft/drainMidTurnQueue","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"_goose/unstable/recipe_params","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"fs/read_text_file","params":{}}"#,
    ] {
        let reply = try_handle_unsupported_agent_request(req).expect("should reject");
        assert!(reply.contains("-32601"));
    }
    assert!(
        try_handle_unsupported_agent_request(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{}}"#
        )
        .is_none()
    );
    assert!(
        try_handle_unsupported_agent_request(
            r#"{"jsonrpc":"2.0","id":2,"method":"elicitation/create","params":{}}"#
        )
        .is_none()
    );
}
