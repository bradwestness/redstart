use serde_json::Value;
use tracing::debug;

use crate::agent_canonical::{CanonicalState, CanonicalStdoutAction};
use crate::agent_dialect::stamp_canonical_init_meta;
use crate::agent_dialect_config::resolve_set_config_response;
use crate::agent_frame_security::{
    is_reserved_host_session_update, rpc_ids_equal, strip_untrusted_redstart_meta,
};

pub(crate) fn handle_stdout_response(
    guard: &mut CanonicalState,
    resp_id: &Value,
    line: String,
    value: &mut Value,
) -> CanonicalStdoutAction {
    let is_auth_rpc = if let Some(pos) = guard
        .pending_auth_ids
        .iter()
        .position(|p| rpc_ids_equal(p, resp_id))
    {
        guard.pending_auth_ids.remove(pos);
        true
    } else {
        false
    };

    if let Some(pos) = guard
        .pending_steer_ids
        .iter()
        .position(|p| rpc_ids_equal(p, resp_id))
    {
        guard.pending_steer_ids.remove(pos);
        if value.get("error").is_none_or(Value::is_null)
            && let Some(res) = value.get_mut("result").and_then(Value::as_object_mut)
        {
            res.entry("stopReason".to_owned())
                .or_insert_with(|| Value::String("steered".to_owned()));
            if let Ok(rewritten) = serde_json::to_string(value) {
                return CanonicalStdoutAction::Forward(rewritten);
            }
        }
        return maybe_with_auth_sidecar(guard, line, value, is_auth_rpc);
    }

    if let Some(pos) = guard
        .pending_prompt_ids
        .iter()
        .position(|(p, _)| rpc_ids_equal(p, resp_id))
    {
        let (_, sid) = guard.pending_prompt_ids.remove(pos);
        if value.get("error").is_none_or(Value::is_null) {
            guard.phase2.mark_session_prompted(&sid);
        }
    }

    if let Some(action) =
        handle_session_lifecycle_response(guard, resp_id, &line, value, is_auth_rpc)
    {
        return action;
    }

    if let Some(sidecar) = guard
        .phase2
        .take_completed_compact_notification(resp_id, value)
    {
        return CanonicalStdoutAction::ForwardWithSidecar(line, sidecar);
    }

    if let Some(pos) = guard
        .pending_config_reqs
        .iter()
        .position(|p| rpc_ids_equal(&p.req_id, resp_id))
    {
        let default_cwd = guard.default_cwd.clone();
        let CanonicalState {
            pending_config_reqs,
            configs,
            fast_model,
            ..
        } = guard;
        let (retry, out_line) = resolve_set_config_response(
            pending_config_reqs,
            pos,
            configs,
            fast_model,
            default_cwd.as_deref(),
            line,
            value,
        );
        if let Some(req_line) = retry {
            debug!("Translating -32601 set_config_option into legacy fallback RPC on host");
            return CanonicalStdoutAction::RetryStdin(req_line);
        }
        return maybe_with_auth_sidecar(guard, out_line, value, is_auth_rpc);
    }

    maybe_with_auth_sidecar(guard, line, value, is_auth_rpc)
}

pub(crate) fn handle_session_update(
    guard: &mut CanonicalState,
    line: String,
    value: &mut Value,
    is_loading: bool,
) -> CanonicalStdoutAction {
    let kind = value
        .get("params")
        .and_then(|p| p.get("update"))
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if is_reserved_host_session_update(&kind) {
        return CanonicalStdoutAction::Drop;
    }
    let Some(sid) = value
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return CanonicalStdoutAction::Forward(line);
    };
    match kind.as_str() {
        "config_option_update" => {
            if let Some(opts) = value
                .get_mut("params")
                .and_then(|p| p.get_mut("update"))
                .and_then(|u| u.get_mut("configOptions"))
                .and_then(Value::as_array_mut)
            {
                let default_cwd = guard.default_cwd.clone();
                let injected = guard
                    .fast_model
                    .sync_and_inject(&sid, opts, default_cwd.as_deref());
                guard.configs.store(&sid, opts.clone());
                if injected && let Ok(rewritten) = serde_json::to_string(value) {
                    return CanonicalStdoutAction::Forward(rewritten);
                }
            }
        }
        "current_mode_update" => {
            if let Some(next_mode) = value
                .get("params")
                .and_then(|p| p.get("update"))
                .and_then(|u| u.get("currentModeId").or_else(|| u.get("modeId")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Some(updated_opts) = guard.configs.apply_value(&sid, "mode", next_mode)
                && let Some(rewritten) =
                    crate::agent_elicitation::build_config_option_update_frame(&sid, &updated_opts)
            {
                return CanonicalStdoutAction::Forward(rewritten);
            }
        }
        "available_commands_update" => {
            if let Some(cmds) = value
                .get("params")
                .and_then(|p| p.get("update"))
                .and_then(|u| u.get("availableCommands"))
                .and_then(Value::as_array)
            {
                guard.phase2.observe_available_commands(cmds);
            }
        }
        "session_compaction" | "compaction" => {
            guard.phase2.observe_native_compaction(&sid);
        }
        _ => {}
    }
    if !is_loading && let Some(sidecar) = guard.phase3.observe_session_update(&sid, &kind, value) {
        let out_line = serde_json::to_string(value).unwrap_or(line);
        return CanonicalStdoutAction::ForwardWithSidecar(out_line, sidecar);
    }
    if kind == "subagent_update"
        && let Ok(rewritten) = serde_json::to_string(value)
    {
        return CanonicalStdoutAction::Forward(rewritten);
    }
    CanonicalStdoutAction::Forward(line)
}

fn maybe_with_auth_sidecar(
    guard: &CanonicalState,
    line: String,
    value: &Value,
    is_auth_rpc: bool,
) -> CanonicalStdoutAction {
    if !is_auth_rpc && let Some(sidecar) = guard.phase3.maybe_build_auth_required_sidecar(value) {
        return CanonicalStdoutAction::ForwardWithSidecar(line, sidecar);
    }
    CanonicalStdoutAction::Forward(line)
}

fn apply_init_response(
    guard: &mut CanonicalState,
    negotiated: u32,
    line: String,
    value: &mut Value,
) -> CanonicalStdoutAction {
    if let Some(result) = value.get_mut("result") {
        if let Some(name) = result
            .get("agentInfo")
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
        {
            if name.to_ascii_lowercase().contains("qwen") {
                guard.is_per_cwd_lister = true;
            }
            guard.fast_model.observe_agent_name(name);
        }
        guard.supports_native_steering = crate::agent_elicitation::detect_native_steering(result);
        guard.mcp_transport = crate::agent_mcp_inject::detect_mcp_transport(result);
        guard.phase2.observe_init_result(result);
        strip_untrusted_redstart_meta(result);
        stamp_canonical_init_meta(result, negotiated);
        guard.phase3.observe_and_stamp_init_auth(result);
        if let Ok(rewritten) = serde_json::to_string(value) {
            return CanonicalStdoutAction::Forward(rewritten);
        }
    }
    maybe_with_auth_sidecar(guard, line, value, false)
}

fn handle_session_lifecycle_response(
    guard: &mut CanonicalState,
    resp_id: &Value,
    line: &str,
    value: &mut Value,
    is_auth_rpc: bool,
) -> Option<CanonicalStdoutAction> {
    if let Some(pos) = guard
        .pending_init_ids
        .iter()
        .position(|(p, _)| rpc_ids_equal(p, resp_id))
    {
        let (_, negotiated) = guard.pending_init_ids.remove(pos);
        return Some(apply_init_response(
            guard,
            negotiated,
            line.to_owned(),
            value,
        ));
    }
    if let Some(pos) = guard
        .pending_new_ids
        .iter()
        .position(|(p, _)| rpc_ids_equal(p, resp_id))
    {
        let (_, req_cwd) = guard.pending_new_ids.remove(pos);
        let sid = value
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut changed = guard.phase2.augment_session_response(value, false);
        if let Some(sid) = sid {
            guard.fast_model.record_session_cwd(&sid, req_cwd);
            guard.phase2.bind_new_session_id(resp_id, &sid);
            changed |= augment_result_config_options(guard, &sid, value);
        } else {
            guard.phase2.discard_pending_new_prompt(resp_id);
        }
        let out = if changed {
            serde_json::to_string(value).unwrap_or_else(|_| line.to_owned())
        } else {
            line.to_owned()
        };
        return Some(maybe_with_auth_sidecar(guard, out, value, is_auth_rpc));
    }
    if let Some(pos) = guard
        .pending_load_ids
        .iter()
        .position(|(p, _, _)| rpc_ids_equal(p, resp_id))
    {
        let (_, sid, req_cwd) = guard.pending_load_ids.remove(pos);
        guard.fast_model.record_session_cwd(&sid, req_cwd);
        let mut changed = guard.phase2.augment_session_response(value, true);
        changed |= augment_result_config_options(guard, &sid, value);
        let out = if changed {
            serde_json::to_string(value).unwrap_or_else(|_| line.to_owned())
        } else {
            line.to_owned()
        };
        return Some(maybe_with_auth_sidecar(guard, out, value, is_auth_rpc));
    }
    None
}

fn augment_result_config_options(guard: &mut CanonicalState, sid: &str, value: &mut Value) -> bool {
    let Some(opts) = value
        .get_mut("result")
        .and_then(|r| r.get_mut("configOptions"))
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let default_cwd = guard.default_cwd.clone();
    let injected = guard
        .fast_model
        .sync_and_inject(sid, opts, default_cwd.as_deref());
    guard.configs.store(sid, opts.clone());
    injected
}

#[cfg(test)]
mod tests {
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
}
