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

#[test]
fn accumulates_codex_terminal_meta_and_drops_hook_warning_chunks() {
    use crate::agent_canonical::CanonicalSessionTracker;
    use crate::agent_canonical_dispatch::CanonicalStdoutAction;

    let tracker = CanonicalSessionTracker::new("codex-acp", None);
    let chunk1 = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-codex",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "exec-1",
                "_meta": { "terminal_output_delta": { "data": "line1\n", "terminal_id": "exec-1" } }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(norm1) = normalize_outbound_frame(chunk1) else {
        panic!("expected chunk1 to pass normalize_outbound_frame");
    };
    let CanonicalStdoutAction::Forward(out1) = tracker.process_stdout_line(norm1, false) else {
        panic!("expected chunk1 Forward");
    };
    let v1: Value = serde_json::from_str(&out1).expect("json");
    assert_eq!(
        v1["params"]["update"]["content"][0]["content"]["text"],
        "line1\n"
    );

    let chunk2 = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-codex",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "exec-1",
                "status": "failed",
                "_meta": {
                    "terminal_output_delta": { "data": "line2", "terminal_id": "exec-1" },
                    "terminal_exit": { "exit_code": 2, "signal": null }
                }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(norm2) = normalize_outbound_frame(chunk2) else {
        panic!("expected chunk2 forward");
    };
    let CanonicalStdoutAction::Forward(out2) = tracker.process_stdout_line(norm2, false) else {
        panic!("expected chunk2 Forward");
    };
    let v2: Value = serde_json::from_str(&out2).expect("json");
    assert_eq!(
        v2["params"]["update"]["content"][0]["content"]["text"],
        "line1\nline2\n[exit code 2]"
    );

    // Codex synthetic hook warnings (Unix, Windows, null messageId, multi-line) are dropped.
    for warn_text in [
        "Warning: clamping SessionEnd hook timeout to 3s in /etc/codex/hooks.json\n\n",
        "Warning: clamping SessionEnd hook timeout to 3s in C:\\Users\\a\\.codex\\hooks.json\nWarning: clamping PreToolUse hook timeout to 3s in C:\\Users\\a\\.codex\\hooks.json",
    ] {
        let hook_warn = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-codex",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": null,
                    "content": { "type": "text", "text": warn_text }
                }
            }
        })
        .to_string();
        assert_eq!(normalize_outbound_frame(hook_warn), OutboundAction::Drop);
    }

    // Same text WITH a non-empty messageId (assistant prose quoting it) is preserved.
    let real_prose = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-codex",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "messageId": "msg-1",
                "content": { "type": "text", "text": "Warning: clamping SessionEnd hook timeout to 3s in /etc/codex/hooks.json" }
            }
        }
    })
    .to_string();
    assert!(matches!(
        normalize_outbound_frame(real_prose),
        OutboundAction::Forward(_)
    ));
}

#[test]
fn materializes_claude_edit_tool_response_diff() {
    let claude_edit = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-claude",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "toolu_1",
                "_meta": {
                    "claudeCode": {
                        "toolName": "Edit",
                        "toolResponse": {
                            "filePath": "/repo/hello.txt",
                            "oldString": "hello\n",
                            "newString": "hello\nworld\n"
                        }
                    }
                }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(claude_out) = normalize_outbound_frame(claude_edit) else {
        panic!("expected Claude Edit toolResponse to be materialized");
    };
    let claude_val: Value = serde_json::from_str(&claude_out).expect("json");
    assert_eq!(claude_val["params"]["update"]["content"][0]["type"], "diff");
    assert_eq!(
        claude_val["params"]["update"]["content"][0]["path"],
        "/repo/hello.txt"
    );
    assert_eq!(
        claude_val["params"]["update"]["content"][0]["oldText"],
        "hello\n"
    );
    assert_eq!(
        claude_val["params"]["update"]["content"][0]["newText"],
        "hello\nworld\n"
    );
    assert!(
        claude_val["params"]["update"]["_meta"]["claudeCode"]["toolResponse"]
            .get("oldString")
            .is_none()
    );
}

#[test]
fn materializes_omp_raw_output_diff_and_strips_internal_details() {
    let omp_edit = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-omp",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_1",
                "status": "completed",
                "rawOutput": {
                    "content": [{ "type": "text", "text": "[hello.txt#3030]\n1:hello\n2:world" }],
                    "details": { "path": "/repo/hello.txt", "oldText": "hello\n", "newText": "hello\nworld\n", "meta": { "big": true } }
                }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(omp_edit_out) = normalize_outbound_frame(omp_edit) else {
        panic!("expected forward");
    };
    let omp_edit_val: Value = serde_json::from_str(&omp_edit_out).expect("json");
    assert_eq!(
        omp_edit_val["params"]["update"]["content"][0]["type"],
        "diff"
    );
    assert_eq!(
        omp_edit_val["params"]["update"]["content"][0]["newText"],
        "hello\nworld\n"
    );
    assert!(
        omp_edit_val["params"]["update"]["rawOutput"]["details"]
            .get("meta")
            .is_none()
    );

    let omp_bash = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-omp",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_2",
                "status": "completed",
                "rawOutput": {
                    "content": [{ "type": "text", "text": "PROBE_OK\n" }],
                    "details": { "trace": { "units": [1, 2, 3] }, "wallTimeMs": 12 }
                }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(omp_bash_out) = normalize_outbound_frame(omp_bash) else {
        panic!("expected forward");
    };
    let omp_bash_val: Value = serde_json::from_str(&omp_bash_out).expect("json");
    assert_eq!(
        omp_bash_val["params"]["update"]["content"][0]["content"]["text"],
        "PROBE_OK\n"
    );
    assert!(
        omp_bash_val["params"]["update"]["rawOutput"]["details"]
            .get("trace")
            .is_none()
    );
}

#[test]
fn materializes_goose_kind_edit_diff_and_live_output() {
    use crate::agent_canonical::CanonicalSessionTracker;
    use crate::agent_canonical_dispatch::CanonicalStdoutAction;
    let goose_edit = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-goose",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "g-1",
                "title": "edit · hello.txt",
                "rawInput": { "path": "hello.txt", "before": "hello", "after": "hello\nworld" },
                "_meta": { "goose": { "toolCall": { "toolName": "edit", "extensionName": "developer" } } }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(goose_edit_out) = normalize_outbound_frame(goose_edit) else {
        panic!("expected forward");
    };
    let goose_edit_val: Value = serde_json::from_str(&goose_edit_out).expect("json");
    assert_eq!(goose_edit_val["params"]["update"]["kind"], "edit");
    assert_eq!(
        goose_edit_val["params"]["update"]["content"][0]["type"],
        "diff"
    );
    assert_eq!(
        goose_edit_val["params"]["update"]["content"][0]["oldText"],
        "hello"
    );
    assert_eq!(
        goose_edit_val["params"]["update"]["content"][0]["newText"],
        "hello\nworld"
    );
    assert!(
        goose_edit_val["params"]["update"]["rawInput"]
            .get("before")
            .is_none()
    );

    let tracker = CanonicalSessionTracker::new("goose", None);
    let goose_live = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-goose",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "g-2",
                "status": "in_progress",
                "_meta": {
                    "toolNotification": {
                        "type": "live_output",
                        "params": { "chunks": [{ "stream": "stdout", "output": "PROBE_OK\n" }] }
                    }
                }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(norm_gl) = normalize_outbound_frame(goose_live) else {
        panic!("expected forward");
    };
    let CanonicalStdoutAction::Forward(goose_live_out) =
        tracker.process_stdout_line(norm_gl, false)
    else {
        panic!("expected stateful Forward");
    };
    let goose_live_val: Value = serde_json::from_str(&goose_live_out).expect("json");
    assert_eq!(
        goose_live_val["params"]["update"]["content"][0]["content"]["text"],
        "PROBE_OK\n"
    );
}

#[test]
fn parks_codex_started_new_turn_steer_until_thread_idle_and_completes_cleanly() {
    use crate::agent_canonical::CanonicalSessionTracker;
    use crate::agent_canonical_dispatch::CanonicalStdoutAction;

    let tracker = CanonicalSessionTracker::new("codex-acp", None);
    let steer_req = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "_session/steering",
        "params": { "sessionId": "s-1", "prompt": [{ "type": "text", "text": "continue" }] }
    })
    .to_string();
    tracker.observe_stdin_line(&steer_req);

    let resp = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "result": { "outcome": "startedNewTurn" }
    })
    .to_string();
    assert_eq!(
        tracker.process_stdout_line(resp, false),
        CanonicalStdoutAction::Drop
    );

    let idle_notif = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-1",
            "update": {
                "sessionUpdate": "session_info_update",
                "_meta": { "codex": { "threadStatus": { "type": "idle" } } }
            }
        }
    })
    .to_string();
    let CanonicalStdoutAction::ForwardWithSidecar(_, sidecar) =
        tracker.process_stdout_line(idle_notif, false)
    else {
        panic!("expected ForwardWithSidecar resolving parked steer turn on Codex idle");
    };
    let sv: Value = serde_json::from_str(&sidecar).expect("json");
    assert_eq!(sv["id"], 99);
    assert_eq!(sv["result"]["stopReason"], "end_turn");
}
