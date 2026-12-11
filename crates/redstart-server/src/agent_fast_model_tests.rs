use super::*;

#[test]
fn synthesizes_acp_v1_compliant_redstart_fast_model_option() {
    let model_opts = vec![json!({
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": "llama-primary",
        "options": [
            { "value": "llama-primary", "name": "llama-primary" },
            { "value": "llama-fast", "name": "llama-fast" }
        ]
    })];

    let synthesized =
        synthesize_fast_model_option(FastModelBackend::Qwen, &model_opts, Some("llama-fast"))
            .expect("synthesized");
    assert_eq!(synthesized["id"], FAST_MODEL_CONFIG_ID);
    assert_eq!(synthesized["category"], FAST_MODEL_CATEGORY);
    assert!(
        synthesized["category"]
            .as_str()
            .expect("cat")
            .starts_with('_')
    );
    assert_eq!(synthesized["currentValue"], "llama-fast");
    assert_eq!(synthesized["options"][0]["value"], FAST_MODEL_DEFAULT_VALUE);
    assert_eq!(synthesized["_meta"]["redstart"]["extension"], "fast_model");
    assert_eq!(synthesized["_meta"]["redstart"]["chipPrefix"], "Fast");

    // Builds valid Qwen setCoreValue RPC mapping __default__ -> ""
    let rpc = FastModelBackend::Qwen
        .build_rpc_mutation(&json!(7), FAST_MODEL_DEFAULT_VALUE, Some("/repo"))
        .expect("rpc");
    let parsed: Value = serde_json::from_str(&rpc).expect("json");
    assert_eq!(parsed["method"], "qwen/settings/setCoreValue");
    assert_eq!(parsed["params"]["key"], "fastModel");
    assert_eq!(parsed["params"]["value"], "");
    assert_eq!(parsed["params"]["scope"], "user");
    assert_eq!(parsed["params"]["cwd"], "/repo");
}

#[test]
fn strips_qwen_auth_type_suffix_for_fast_model_matching_and_rpc_writes() {
    let model_opts = vec![json!({
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": "llama-primary(openai)",
        "options": [
            { "value": "llama-primary(openai)", "name": "llama-primary" },
            { "value": "llama-fast(openai)", "name": "llama-fast" }
        ]
    })];

    let synthesized =
        synthesize_fast_model_option(FastModelBackend::Qwen, &model_opts, Some("llama-fast"))
            .expect("synthesized");
    assert_eq!(synthesized["currentValue"], "llama-fast");
    let opts = synthesized["options"].as_array().expect("options");
    // Auto + llama-primary + llama-fast (NO duplicate llama-fast entry!)
    assert_eq!(opts.len(), 3);
    assert_eq!(opts[1]["value"], "llama-primary");
    assert_eq!(opts[2]["value"], "llama-fast");

    // Even if a client submits the suffixed form, RPC strips `(openai)` before persisting.
    let rpc = FastModelBackend::Qwen
        .build_rpc_mutation(&json!(8), "llama-fast(openai)", Some("/repo"))
        .expect("rpc");
    let parsed: Value = serde_json::from_str(&rpc).expect("json");
    assert_eq!(parsed["params"]["value"], "llama-fast");
}

#[test]
fn qwen_base_model_id_preserves_legitimate_non_auth_parenthesized_suffixes() {
    assert_eq!(qwen_base_model_id("llama-fast(openai)"), "llama-fast");
    assert_eq!(
        qwen_base_model_id("qwen3-coder(preview)(openai)"),
        "qwen3-coder(preview)"
    );
    assert_eq!(
        qwen_base_model_id("qwen3-coder(preview)"),
        "qwen3-coder(preview)"
    );
    assert_eq!(qwen_base_model_id("my-model(v2)"), "my-model(v2)");
}
