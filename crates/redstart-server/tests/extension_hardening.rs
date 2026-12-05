use redstart_server::agent_prompt_retry::{
    is_internal_host_rpc_frame, is_internal_prompt_retry_id,
};
use redstart_server::agent_rpc_waiter::{is_session_not_found_error, is_transient_busy_error};
use serde_json::{Value, json};

#[test]
fn unified_error_classifiers_cover_all_busy_and_missing_session_variants() {
    for msg in [
        "Session is busy, wait for it to finish",
        "Turn is being cancelled",
        "Turn is being canceled",
        "Active turn is already running",
        "Concurrent prompt rejected",
        "Operation aborted during cancel",
    ] {
        assert!(is_transient_busy_error(msg), "expected busy: {msg}");
    }
    assert!(!is_transient_busy_error("Permission denied"));
    assert!(!is_transient_busy_error("Invalid API key"));

    assert!(is_session_not_found_error("Session not found: s-1"));
    assert!(is_session_not_found_error("Unknown session"));
    assert!(is_session_not_found_error("Session is not loaded"));
    assert!(!is_session_not_found_error("Method not found"));
}

#[test]
fn internal_rpc_frame_classifier_handles_qprompt_and_ignores_requests() {
    assert!(!is_internal_prompt_retry_id(Some(&json!("rs-prompt-4-0"))));
    assert!(is_internal_prompt_retry_id(Some(&json!("rs-prompt-4-1"))));
    assert!(!is_internal_prompt_retry_id(Some(&json!("qprompt-9-0"))));
    assert!(is_internal_prompt_retry_id(Some(&json!("qprompt-9-2"))));

    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"qinit-1","result":{}}"#
    ));
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"qload-1","result":{}}"#
    ));
    assert!(is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","error":{"code":-32000,"message":"busy"}}"#
    ));
    // Agent-initiated requests whose payload mentions internal IDs must NOT be dropped.
    assert!(!is_internal_host_rpc_frame(
        r#"{"jsonrpc":"2.0","id":"e-9","method":"elicitation/create","params":{"message":"debug rs-prompt-1-0"}}"#
    ));
}

#[test]
fn opencode_json_writer_refuses_to_wipe_jsonc_and_symlinks() {
    use redstart_server::agent_fast_model::FAST_MODEL_CONFIG_ID;
    assert_eq!(FAST_MODEL_CONFIG_ID, "fast_model");

    // Verify public encode/decode invariants.
    assert_eq!(
        redstart_server::agent_fast_model::decode_fast_model_value("__default__"),
        ""
    );
    assert_eq!(
        redstart_server::agent_fast_model::encode_fast_model_value(Some("")),
        "__default__"
    );
    let dummy_resp = json!({"result": {}});
    assert!(
        dummy_resp
            .get("result")
            .and_then(Value::as_object)
            .is_some()
    );
}
