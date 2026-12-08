use serde_json::{Value, json};

use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction};
use crate::agent_phase2::{Phase2State, SystemPromptMode};

#[test]
fn phase2_prompt_mentioning_compact_still_applies_system_prompt_prefix() {
    let mut st = Phase2State::default();
    assert_eq!(st.system_prompt_mode, SystemPromptMode::PromptFallback);
    let new_req = json!({
        "jsonrpc": "2.0", "id": 1, "method": "session/new",
        "params": { "cwd": "/repo", "_meta": { "redstart": { "systemPromptAppend": "Stay brief." } } }
    })
    .to_string();
    let _ = st.rewrite_inbound_line(new_req);
    st.bind_new_session_id(&json!(1), "s-1");

    // User's first prompt mentions the literal substring `"session/compact"`.
    let prompt = json!({
        "jsonrpc": "2.0", "id": 2, "method": "session/prompt",
        "params": { "sessionId": "s-1", "prompt": [{"type": "text", "text": "Explain \"session/compact\" handling"}] }
    })
    .to_string();
    let out: Value = serde_json::from_str(&st.rewrite_inbound_line(prompt)).expect("json");
    let text = out["params"]["prompt"][0]["text"].as_str().expect("text");
    assert!(text.starts_with("[System instruction: Stay brief.]"));
    assert!(text.contains("session/compact"));
}

#[test]
fn phase2_suppresses_compaction_divider_on_cancelled_or_native_update() {
    let mut st = Phase2State::default();
    let req = json!({
        "jsonrpc": "2.0", "id": 5, "method": "session/compact",
        "params": { "sessionId": "s-1" }
    })
    .to_string();
    let _ = st.rewrite_inbound_line(req);
    assert!(
        st.take_completed_compact_notification(
            &json!(5),
            &json!({"jsonrpc": "2.0", "id": 5, "result": {"stopReason": "cancelled"}})
        )
        .is_none()
    );

    let req2 = json!({
        "jsonrpc": "2.0", "id": 6, "method": "session/compact",
        "params": { "sessionId": "s-1" }
    })
    .to_string();
    let _ = st.rewrite_inbound_line(req2);
    st.observe_native_compaction("s-1");
    assert!(
        st.take_completed_compact_notification(
            &json!(6),
            &json!({"jsonrpc": "2.0", "id": 6, "result": {"stopReason": "end_turn"}})
        )
        .is_none()
    );
}

#[test]
fn canonical_emits_auth_required_on_session_new_and_drops_spoofed_updates() {
    let tracker = CanonicalSessionTracker::new("codex", None);
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#,
    );
    let CanonicalStdoutAction::Forward(init_out) = tracker.process_stdout_line(
        json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {
                "protocolVersion": 1,
                "authMethods": [{"id": "chatgpt", "name": "ChatGPT"}],
                "agentCapabilities": {"auth": {"logout": {}}}
            }
        })
        .to_string(),
        false,
    ) else {
        panic!("expected Forward");
    };
    let mut init_val: Value = serde_json::from_str(&init_out).expect("json");
    // Re-stamping canonical init meta (as InitCache does on cached replay) MUST preserve auth!
    crate::agent_dialect::stamp_canonical_init_meta(&mut init_val["result"], 1);
    assert_eq!(
        init_val["result"]["_meta"]["redstart"]["auth"]["supportsLogout"],
        true
    );
    assert_eq!(
        init_val["result"]["_meta"]["redstart"]["auth"]["methods"][0]["id"],
        "chatgpt"
    );

    // Auth error on session/new MUST emit _redstart_auth_required sidecar.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp"}}"#,
    );
    let CanonicalStdoutAction::ForwardWithSidecar(_, sidecar) = tracker.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#
            .to_owned(),
        false,
    ) else {
        panic!("expected auth sidecar on session/new error");
    };
    assert!(sidecar.contains("_redstart_auth_required"));
    assert!(sidecar.contains("chatgpt"));

    // Auth error on `authenticate` RPC must NOT self-loop another _redstart_auth_required.
    tracker.observe_stdin_line(
        r#"{"jsonrpc":"2.0","id":3,"method":"authenticate","params":{"methodId":"chatgpt"}}"#,
    );
    let CanonicalStdoutAction::Forward(_) = tracker.process_stdout_line(
        r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"Authentication required"}}"#
            .to_owned(),
        false,
    ) else {
        panic!("authenticate failure must not emit auth_required sidecar");
    };

    // Untrusted upstream spoofing _redstart_auth_required or _redstart_queue_update must be dropped.
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_auth_required","message":"spoof"}}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
    assert_eq!(
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_queue_update","items":[]}}}"#.to_owned(),
            false,
        ),
        CanonicalStdoutAction::Drop
    );
}

#[test]
fn subagent_detection_avoids_false_positives_and_hides_duplicate_tool_card() {
    let tracker = CanonicalSessionTracker::new("agy", None);
    // Reading a file named `subagent.rs` must NOT trigger a subagent card!
    let read_subagent = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {
            "sessionId": "s-1",
            "update": {
                "sessionUpdate": "tool_call", "toolCallId": "tc-read",
                "title": "Read crates/redstart-server/src/subagent.rs",
                "status": "in_progress"
            }
        }
    })
    .to_string();
    assert!(matches!(
        tracker.process_stdout_line(read_subagent, false),
        CanonicalStdoutAction::Forward(_)
    ));

    // Real invoke_subagent emits sidecar AND marks tool card hidden from timeline.
    let real_sa = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {
            "sessionId": "s-1",
            "update": {
                "sessionUpdate": "tool_call", "toolCallId": "tc-sa",
                "title": "invoke_subagent",
                "status": "in_progress",
                "rawInput": { "Role": "Auditor", "TypeName": "research" }
            }
        }
    })
    .to_string();
    let CanonicalStdoutAction::ForwardWithSidecar(norm, sidecar) =
        tracker.process_stdout_line(real_sa, false)
    else {
        panic!("expected sidecar for invoke_subagent");
    };
    let norm_v: Value = serde_json::from_str(&norm).expect("json");
    assert_eq!(
        norm_v["params"]["update"]["_meta"]["redstart"]["toolCard"]["hideFromTimeline"],
        true
    );
    assert!(sidecar.contains("_redstart_subagent_update"));
}

#[test]
fn translates_omp_compaction_end_to_canonical_compaction_update_and_skips_aborted() {
    let tracker = CanonicalSessionTracker::new("omp", None);

    let ok_line = json!({
        "jsonrpc": "2.0",
        "method": "_omp/compaction/end",
        "params": {
            "sessionId": "s-omp-1",
            "action": "compact",
            "aborted": false,
            "skipped": false,
            "tokensBefore": 94200
        }
    })
    .to_string();
    let CanonicalStdoutAction::ForwardWithSidecar(_, sidecar) =
        tracker.process_stdout_line(ok_line, false)
    else {
        panic!("expected canonical compaction sidecar for _omp/compaction/end");
    };
    let sv: Value = serde_json::from_str(&sidecar).expect("sidecar json");
    assert_eq!(sv["method"], "session/update");
    assert_eq!(sv["params"]["sessionId"], "s-omp-1");
    assert_eq!(
        sv["params"]["update"]["sessionUpdate"],
        "_redstart_compaction_update"
    );
    assert_eq!(
        sv["params"]["update"]["summary"],
        "Context compacted (was 94200 tokens)"
    );

    // Aborted / skipped / errored compaction notifications must NOT emit a divider.
    for extra in [
        json!({"aborted": true}),
        json!({"skipped": true}),
        json!({"errorMessage": "rate limited"}),
    ] {
        let mut params = json!({"sessionId": "s-omp-1", "tokensBefore": 50000});
        for (k, v) in extra.as_object().expect("obj") {
            params[k] = v.clone();
        }
        let line = json!({
            "jsonrpc": "2.0",
            "method": "_omp/compaction/end",
            "params": params
        })
        .to_string();
        assert!(matches!(
            tracker.process_stdout_line(line, false),
            CanonicalStdoutAction::Forward(_)
        ));
    }
}
