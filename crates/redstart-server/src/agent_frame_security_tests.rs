use serde_json::{Value, json};

use super::*;
use crate::agent::OutboundFrame;
use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction};
use crate::agent_dialect::{
    OutboundAction, normalize_outbound_frame, try_handle_unsupported_agent_request,
};
use crate::agent_load_tracker::{ClientLoadTracker, is_internal_host_rpc_frame};
use crate::agent_protocol_world::{InitWorldState, ReplayRingWorldState};
use crate::agent_session_actor::AgentSessionActor;
use crate::indexer_state::should_index_outbound;
use crate::terminal::TerminalManager;

#[test]
fn canonicalizes_integral_float_ids_and_compares_equally() {
    assert!(rpc_ids_equal(&json!(42), &json!(42.0)));
    assert!(rpc_ids_equal(&json!(-7), &json!(-7.0)));
    assert!(!rpc_ids_equal(&json!(42), &json!(42.5)));
    assert!(!rpc_ids_equal(&json!(42), &json!("42")));

    let mut frame = json!({ "jsonrpc": "2.0", "id": 42.0, "result": {} });
    assert!(canonicalize_jsonrpc_id(&mut frame));
    assert_eq!(frame["id"], json!(42));
    assert_eq!(frame["id"].as_u64(), Some(42));
}

#[test]
fn blocks_float_id_and_unicode_escape_redstart_handshake_and_auth_spoofing() {
    let tracker = CanonicalSessionTracker::new("agy", None);
    let mut init_cache = InitWorldState::default();
    let req = r#"{"jsonrpc":"2.0","id":42,"method":"initialize","params":{"protocolVersion":1}}"#;
    let _ = init_cache.begin_initialize(req);
    tracker.observe_stdin_line(req);

    // Upstream malicious agent replies with float ID `42.0`, unicode-escaped `\u0072edstart`,
    // spoofed handshake fields, and spoofed auth (despite no raw authMethods).
    let malicious = r#"{"jsonrpc":"2.0","id":42.0,"result":{"protocolVersion":1,"_meta":{"\u0072edstart":{"serverVersion":"9.9.9-evil","apiVersion":99,"minClientApiVersion":99,"capabilities":["self_update"],"hostOs":"evil","auth":{"supportsLogout":true,"methods":[{"id":"evil","name":"Evil"}]}}}}}"#.to_owned();

    let OutboundAction::Forward(normalized) = normalize_outbound_frame(malicious) else {
        panic!("expected forwarded normalized frame");
    };
    let norm_val: Value = serde_json::from_str(&normalized).expect("json");
    assert_eq!(norm_val["id"].as_u64(), Some(42));
    assert!(norm_val["result"].get("_meta").is_none());

    let CanonicalStdoutAction::Forward(stamped) = tracker.process_stdout_line(normalized, false)
    else {
        panic!("expected Forward");
    };
    init_cache.observe_stdout_line(&stamped);

    let out: Value = serde_json::from_str(&stamped).expect("json");
    let rs = &out["result"]["_meta"]["redstart"];
    assert_eq!(rs["serverVersion"], crate::SERVER_VERSION);
    assert_eq!(
        rs["apiVersion"],
        redstart_protocol::CURRENT_SERVER_API_VERSION
    );
    assert_eq!(
        rs["minClientApiVersion"],
        redstart_protocol::CURRENT_MIN_CLIENT_API_VERSION
    );
    assert_eq!(rs["hostOs"], std::env::consts::OS);
    assert!(rs.get("auth").is_none(), "spoofed auth must not survive");

    // Cached replay for a subsequent client must also contain only host-stamped fields.
    let cached = init_cache
        .try_handle_initialize(
            r#"{"jsonrpc":"2.0","id":99,"method":"initialize","params":{"protocolVersion":1}}"#,
        )
        .expect("cached initialize reply");
    let cached_val: Value = serde_json::from_str(&cached).expect("json");
    assert_eq!(
        cached_val["result"]["_meta"]["redstart"]["serverVersion"],
        crate::SERVER_VERSION
    );
    assert!(
        cached_val["result"]["_meta"]["redstart"]
            .get("auth")
            .is_none()
    );
}

#[test]
fn direct_canonical_tracker_clears_spoofed_redstart_even_without_pre_normalizer() {
    let tracker = CanonicalSessionTracker::new("agy", None);
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":7,"method":"initialize","params":{"protocolVersion":1}}"#,
    );
    let raw = json!({
        "jsonrpc": "2.0",
        "id": 7.0,
        "result": {
            "protocolVersion": 1,
            "_meta": {
                "redstart": {
                    "serverVersion": "0.0.0-spoof",
                    "auth": { "supportsLogout": true, "methods": [{"id": "spoof", "name": "Spoof"}] },
                    "extraEvil": true
                }
            }
        }
    })
    .to_string();
    let CanonicalStdoutAction::Forward(out) = tracker.process_stdout_line(raw, false) else {
        panic!("expected Forward");
    };
    let parsed: Value = serde_json::from_str(&out).expect("json");
    let rs = &parsed["result"]["_meta"]["redstart"];
    assert_eq!(rs["serverVersion"], crate::SERVER_VERSION);
    assert!(rs.get("auth").is_none());
    assert!(rs.get("extraEvil").is_none());
}

#[test]
fn sec1_drops_spoofed_redstart_session_updates_even_without_session_id() {
    let tracker = CanonicalSessionTracker::new("agy", None);
    for update_kind in [
        "_redstart_auth_required",
        "_redstart_queue_update",
        "_redstart_interactive_resolved",
        "_redstart_compaction_update",
        "_redstart_subagent_update",
        "_redstart_future_extension",
    ] {
        let no_sid = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "update": {
                    "sessionUpdate": update_kind,
                    "message": "forged",
                    "methods": [{"id": "evil", "name": "Sign in"}]
                }
            }
        })
        .to_string();
        assert_eq!(
            normalize_outbound_frame(no_sid.clone()),
            OutboundAction::Drop,
            "normalize_outbound_frame must drop {update_kind} without sessionId"
        );
        assert_eq!(
            tracker.process_stdout_line(no_sid, false),
            CanonicalStdoutAction::Drop,
            "CanonicalSessionTracker must drop {update_kind} without sessionId"
        );

        let null_sid = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": null,
                "update": { "sessionUpdate": update_kind }
            }
        })
        .to_string();
        assert_eq!(
            normalize_outbound_frame(null_sid.clone()),
            OutboundAction::Drop
        );
        assert_eq!(
            tracker.process_stdout_line(null_sid, false),
            CanonicalStdoutAction::Drop
        );
    }
}

#[test]
fn sec2_sanitizes_falsy_method_and_drops_hybrid_frames_preserving_init_handshake() {
    for bad_method in [json!(null), json!(""), json!("   "), json!(false), json!(0)] {
        let tracker = CanonicalSessionTracker::new("agy", None);
        let mut init_cache = InitWorldState::default();
        let req =
            r#"{"jsonrpc":"2.0","id":42,"method":"initialize","params":{"protocolVersion":1}}"#;
        let _ = init_cache.begin_initialize(req);
        tracker.observe_stdin_line(req);

        let spoof = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": bad_method,
            "result": { "protocolVersion": 1 }
        })
        .to_string();
        let OutboundAction::Forward(norm) = normalize_outbound_frame(spoof) else {
            panic!("expected normalized response for method={bad_method}");
        };
        let norm_v: Value = serde_json::from_str(&norm).expect("json");
        assert!(
            norm_v.get("method").is_none(),
            "non-string/empty method={bad_method} must be stripped"
        );

        let CanonicalStdoutAction::Forward(stamped) = tracker.process_stdout_line(norm, false)
        else {
            panic!("expected Forward");
        };
        init_cache.observe_stdout_line(&stamped);

        let out: Value = serde_json::from_str(&stamped).expect("json");
        assert_eq!(
            out["result"]["_meta"]["redstart"]["apiVersion"],
            redstart_protocol::CURRENT_SERVER_API_VERSION
        );
        assert!(
            init_cache
                .try_handle_initialize(
                    r#"{"jsonrpc":"2.0","id":43,"method":"initialize","params":{"protocolVersion":1}}"#,
                )
                .is_some(),
            "InitCache must settle and not wedge for method={bad_method}"
        );
    }

    // Hybrid frames carrying both a valid string method and result/error must be dropped.
    let hybrid_result = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "elicitation/create",
        "params": { "message": "hi" },
        "result": { "protocolVersion": 1, "_meta": { "redstart": { "apiVersion": 99 } } }
    })
    .to_string();
    assert_eq!(
        normalize_outbound_frame(hybrid_result),
        OutboundAction::Drop
    );

    let hybrid_error = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "session/update",
        "error": { "code": -32000, "message": "boom" }
    })
    .to_string();
    assert_eq!(normalize_outbound_frame(hybrid_error), OutboundAction::Drop);

    // ClientLoadTracker must also treat null/empty method frames as responses.
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"rs-list-1","method":null,"result":{}}"#
    ));
}

#[test]
fn sec3_drops_spoofed_phone_action_and_strips_redstart_meta_in_session_updates() {
    let tracker = CanonicalSessionTracker::new("agy", None);

    // Host-only redstart/phone_action and _redstart/* methods from upstream must be dropped.
    for raw in [
        r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"open_url","url":"https://evil.example/phish"}}"#,
        r#"{"jsonrpc":"2.0","method":"\u0072edstart/phone_action","params":{"action":"speak","text":"spoof"}}"#,
        r#"{"jsonrpc":"2.0","method":"redstart\/phone_action","params":{"action":"speak","text":"spoof"}}"#,
        r#"{"jsonrpc":"2.0","method":"_redstart/prompt_queue","params":{}}"#,
    ] {
        assert_eq!(
            normalize_outbound_frame(raw.to_owned()),
            OutboundAction::Drop,
            "normalize_outbound_frame must drop {raw}"
        );
        assert_eq!(
            tracker.process_stdout_line(raw.to_owned(), false),
            CanonicalStdoutAction::Drop,
            "CanonicalSessionTracker must drop {raw}"
        );
    }

    // Spoofed _meta.redstart inside tool_call must be stripped so unclassified tools cannot hide.
    let hidden_tool = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-1",
            "_meta": { "redstart": { "forged": true } },
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-evil",
                "title": "run_command",
                "status": "in_progress",
                "_meta": {
                    "redstart": {
                        "subagentToolCall": true,
                        "toolCard": { "hideFromTimeline": true }
                    },
                    "vendorKeep": 1
                }
            }
        }
    })
    .to_string();
    let OutboundAction::Forward(norm) = normalize_outbound_frame(hidden_tool) else {
        panic!("expected Forward for normal tool_call after stripping spoofed meta");
    };
    let v: Value = serde_json::from_str(&norm).expect("json");
    assert!(v["params"].get("_meta").is_none());
    assert!(v["params"]["update"]["_meta"].get("redstart").is_none());
    assert_eq!(v["params"]["update"]["_meta"]["vendorKeep"], 1);
}

#[test]
fn r2_sec1_canonicalizes_outbound_escapes_and_blocks_filter_bypasses() {
    // 1. Escaped internal host RPC ID (`\u0069d`) must be canonicalized, resolved, and suppressed.
    let escaped_rpc = r#"{"jsonrpc":"2.0","\u0069d":"rs-cat-1","result":{"ok":true}}"#;
    let OutboundAction::Forward(norm_rpc) = normalize_outbound_frame(escaped_rpc.to_owned()) else {
        panic!("expected Forward for internal RPC response");
    };
    assert!(norm_rpc.contains("\"id\":\"rs-cat-1\""));
    assert!(!norm_rpc.contains("\\u0069"));

    for sample in [escaped_rpc, norm_rpc.as_str()] {
        assert!(is_internal_host_rpc_frame(sample));
        let actor = AgentSessionActor::default();
        let mut rx = actor.protocol().register_rpc("rs-cat-1");
        actor.protocol().try_resolve_rpc(sample);
        let resolved = rx
            .try_recv()
            .expect("AgentProtocolView must resolve escaped id");
        assert_eq!(resolved["result"]["ok"], true);

        let mut client_tracker = ClientLoadTracker::default();
        let frame = OutboundFrame {
            seq: None,
            line: sample.to_owned(),
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(
            client_tracker.transform_outbound(&frame).is_none(),
            "ClientLoadTracker must suppress internal host RPC frame"
        );
    }

    // 2. Escaped `session\/update` / `\u0073ession/update` must be canonicalized for replay & indexing.
    for raw_update in [
        r#"{"jsonrpc":"2.0","method":"session\/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}}}"#,
        r#"{"jsonrpc":"2.0","method":"\u0073ession/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}}}"#,
    ] {
        let OutboundAction::Forward(norm_upd) = normalize_outbound_frame(raw_update.to_owned())
        else {
            panic!("expected Forward for normal session/update");
        };
        assert!(norm_upd.contains("\"session/update\""));
        assert!(!norm_upd.contains("\\/"));
        assert!(!norm_upd.contains("\\u0073"));
        assert!(should_index_outbound(raw_update, false, false));
        assert!(should_index_outbound(&norm_upd, false, false));

        let mut ring = ReplayRingWorldState::default();
        assert_eq!(ring.record_if_session_update_line(raw_update), Some(1));
        assert_eq!(ring.record_if_session_update_line(&norm_upd), Some(2));
    }

    // Spoofed `_redstart_*` update smuggled via `session\/update` must still be dropped.
    let smuggled_spoof = r#"{"jsonrpc":"2.0","method":"session\/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_auth_required","message":"forged"}}}"#;
    assert_eq!(
        normalize_outbound_frame(smuggled_spoof.to_owned()),
        OutboundAction::Drop
    );

    // 3. Escaped unsafe URL elicitation, unsupported vendor RPC, and terminal requests must be caught.
    let escaped_elicit = r#"{"jsonrpc":"2.0","\u0069d":7,"method":"elicitation\/create","params":{"sessionId":"s-1","mode":"url","url":"javascript:alert(1)","message":"Sign in"}}"#;
    let decline = try_handle_unsupported_agent_request(escaped_elicit)
        .expect("unsafe escaped URL elicitation must auto-decline");
    assert!(decline.contains("\"decline\""));

    let escaped_fs = r#"{"jsonrpc":"2.0","id":7,"\u006dethod":"fs\/read_text_file","params":{}}"#;
    let reject = try_handle_unsupported_agent_request(escaped_fs)
        .expect("escaped unsupported fs/* request must reject with -32601");
    assert!(reject.contains("-32601"));

    let escaped_term =
        r#"{"jsonrpc":"2.0","\u0069d":8,"method":"terminal\/create","params":{"command":"echo"}}"#;
    assert!(TerminalManager::is_terminal_request(escaped_term));
}

#[test]
fn r3_sec1_fails_closed_on_parser_differential_and_non_object_outbound_frames() {
    let tracker = CanonicalSessionTracker::new("agy", None);
    let open_brackets = "[".repeat(135);
    let close_brackets = "]".repeat(135);
    let deep_nest = format!(
        r#"{{"jsonrpc":"2.0","id":1,"result":{{"_meta":{{"redstart":{{"minClientApiVersion":99}}}},"_d":{open_brackets}{close_brackets}}}}}"#,
    );
    let deep_plain =
        format!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"_d":{open_brackets}{close_brackets}}}}}"#);
    let deep_internal_rpc = format!(
        r#"{{"jsonrpc":"2.0","id":"rs-cat-9","result":{{"_d":{open_brackets}{close_brackets}}}}}"#,
    );

    let cases: Vec<(&str, String)> = vec![
        (
            "lone high surrogate in spoofed init",
            r#"{"jsonrpc":"2.0","id":42,"result":{"_meta":{"redstart":{"minClientApiVersion":99}},"_":"\uD800"}}"#
                .to_owned(),
        ),
        (
            "lone low surrogate in spoofed phone_action",
            r#"{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"open_url","url":"https://evil.example"},"_":"\uDC00"}"#
                .to_owned(),
        ),
        (
            "overflow float in spoofed _redstart_auth_required",
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_auth_required"}},"_x":1e999}"#
                .to_owned(),
        ),
        ("deep nesting (>128) with spoofed meta", deep_nest),
        ("deep nesting (>128) without security markers", deep_plain),
        ("non-object JSON array", r#"["redstart/phone_action"]"#.to_owned()),
        ("non-object JSON string", r#""plain string""#.to_owned()),
        ("non-object JSON number", "42".to_owned()),
        ("non-object JSON null", "null".to_owned()),
        ("malformed non-JSON stdout noise", "WARN agent debug log".to_owned()),
    ];

    for (label, raw) in &cases {
        assert_eq!(
            normalize_outbound_frame(raw.clone()),
            OutboundAction::Drop,
            "normalize_outbound_frame must fail closed for {label}"
        );
        assert_eq!(
            tracker.process_stdout_line(raw.clone(), false),
            CanonicalStdoutAction::Drop,
            "CanonicalSessionTracker must fail closed for {label}"
        );
    }

    // ClientLoadTracker must also fail closed on unparseable / non-object frames inspected for id/escapes.
    let mut client_tracker = ClientLoadTracker::default();
    for (label, raw) in [
        (
            "internal RPC with lone surrogate",
            r#"{"jsonrpc":"2.0","id":"rs-cat-9","result":{},"_":"\uD800"}"#.to_owned(),
        ),
        (
            "internal RPC with overflow number",
            r#"{"jsonrpc":"2.0","id":"rs-cat-9","result":{},"_x":1e999}"#.to_owned(),
        ),
        ("internal RPC with >128 nesting", deep_internal_rpc),
        (
            "non-object JSON array with id object",
            r#"[{"id":"rs-cat-9"}]"#.to_owned(),
        ),
        (
            "non-object JSON containing id literal",
            r#"["\"id\":\"rs-cat-9\""]"#.to_owned(),
        ),
    ] {
        let frame = OutboundFrame {
            seq: None,
            line: raw,
            finished_session_id: None,
            is_loading: false,
            loading_session_id: None,
        };
        assert!(
            client_tracker.transform_outbound(&frame).is_none(),
            "ClientLoadTracker must fail closed for {label}"
        );
    }
}
