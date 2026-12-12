use std::fmt;

use serde_json::Value;
use tracing::debug;

use crate::agent_canonical::CanonicalState;
use crate::agent_dialect::stamp_canonical_init_meta;
use crate::agent_dialect_config::resolve_set_config_response;
use crate::agent_frame_security::{
    is_reserved_host_session_update, rpc_ids_equal, strip_untrusted_redstart_meta,
};
use crate::agent_stream_state::{ResponseGuardCleanup, park_started_new_turn};
use crate::agent_turn_coord::SteerTransitionGuard;

/// State carried across a native `_session/steering` -> `promptRequired` -> `session/prompt` retry.
pub(crate) struct NativeSteerRetryContext {
    pub(crate) session_id: String,
    pub(crate) expected_preempt_gen: Option<u64>,
    pub(crate) steer_guard: Option<SteerTransitionGuard>,
}

impl fmt::Debug for NativeSteerRetryContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeSteerRetryContext")
            .field("session_id", &self.session_id)
            .field("expected_preempt_gen", &self.expected_preempt_gen)
            .field("has_steer_guard", &self.steer_guard.is_some())
            .finish()
    }
}

impl PartialEq for NativeSteerRetryContext {
    fn eq(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.expected_preempt_gen == other.expected_preempt_gen
            && self.steer_guard.is_some() == other.steer_guard.is_some()
    }
}

impl Eq for NativeSteerRetryContext {}

/// Host-generated retry RPC to write back to child stdin after an upstream fallback response.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RetryStdinRequest {
    pub(crate) req_id: Value,
    pub(crate) line: String,
    pub(crate) native_steer: Option<NativeSteerRetryContext>,
}

/// Action produced by [`crate::agent_canonical::CanonicalSessionTracker::process_stdout_line`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CanonicalStdoutAction {
    Forward(String),
    ForwardWithSidecar(String, String),
    RetryStdin(RetryStdinRequest),
    Drop,
}

pub(crate) fn handle_stdout_response(
    guard: &mut CanonicalState,
    resp_id: &Value,
    line: String,
    value: &mut Value,
) -> (CanonicalStdoutAction, ResponseGuardCleanup) {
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
        .position(|p| rpc_ids_equal(&p.req_id, resp_id))
    {
        let pending = guard.pending_steer_ids.remove(pos);
        if crate::agent_stream_state::is_started_new_turn_outcome(value)
            && let Some(sid) = pending.session_id
        {
            return park_started_new_turn(
                &mut guard.async_steers,
                sid,
                pending.req_id,
                pending.steer_guard,
            );
        }
        let (action_opt, dropped_guard) =
            crate::agent_elicitation::resolve_native_steer_response(pending, resp_id, value);
        let action =
            action_opt.unwrap_or_else(|| maybe_with_auth_sidecar(guard, line, value, is_auth_rpc));
        return (action, ResponseGuardCleanup::drop_only(dropped_guard));
    }
    if let Some(pos) = guard
        .pending_prompt_ids
        .iter()
        .position(|(p, _, _)| rpc_ids_equal(p, resp_id))
    {
        let (_, sid, _) = guard.pending_prompt_ids.remove(pos);
        if value.get("error").is_none_or(Value::is_null) {
            guard.phase2.mark_session_prompted(&sid);
        }
    }

    if let Some(result) = value.get("result") {
        guard.session_cwds.observe_session_list_result(result);
    }

    if let Some(action) =
        handle_session_lifecycle_response(guard, resp_id, &line, value, is_auth_rpc)
    {
        return (action, ResponseGuardCleanup::default());
    }

    if let Some(sidecar) = guard
        .phase2
        .take_completed_compact_notification(resp_id, value)
    {
        return (
            CanonicalStdoutAction::ForwardWithSidecar(line, sidecar),
            ResponseGuardCleanup::default(),
        );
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
            return (
                CanonicalStdoutAction::RetryStdin(RetryStdinRequest {
                    req_id: resp_id.clone(),
                    line: req_line,
                    native_steer: None,
                }),
                ResponseGuardCleanup::default(),
            );
        }
        return (
            maybe_with_auth_sidecar(guard, out_line, value, is_auth_rpc),
            ResponseGuardCleanup::default(),
        );
    }

    (
        maybe_with_auth_sidecar(guard, line, value, is_auth_rpc),
        ResponseGuardCleanup::default(),
    )
}

pub(crate) fn handle_stdout_method(
    guard: &mut CanonicalState,
    method: &str,
    line: String,
    value: &mut Value,
    is_loading: bool,
) -> (CanonicalStdoutAction, Option<SteerTransitionGuard>) {
    if method == "session/update" {
        return handle_session_update(guard, line, value, is_loading);
    }
    if method == "_omp/compaction/end"
        && !is_loading
        && let Some(sidecar) = translate_omp_compaction_end(guard, value)
    {
        return (
            CanonicalStdoutAction::ForwardWithSidecar(line, sidecar),
            None,
        );
    }
    (CanonicalStdoutAction::Forward(line), None)
}

fn translate_omp_compaction_end(guard: &mut CanonicalState, value: &Value) -> Option<String> {
    let params = value.get("params")?;
    let sid = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if params.get("aborted").and_then(Value::as_bool) == Some(true)
        || params.get("skipped").and_then(Value::as_bool) == Some(true)
        || params
            .get("errorMessage")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    {
        return None;
    }
    guard.phase2.observe_native_compaction(sid);
    let summary = params
        .get("tokensBefore")
        .and_then(Value::as_u64)
        .filter(|&t| t > 0)
        .map_or_else(
            || "Context compacted".to_owned(),
            |t| format!("Context compacted (was {t} tokens)"),
        );
    Some(crate::agent_phase2::build_compaction_update_frame(
        sid, &summary, None,
    ))
}

pub(crate) fn handle_session_update(
    guard: &mut CanonicalState,
    mut line: String,
    value: &mut Value,
    is_loading: bool,
) -> (CanonicalStdoutAction, Option<SteerTransitionGuard>) {
    let kind = value
        .get("params")
        .and_then(|p| p.get("update"))
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if is_reserved_host_session_update(&kind) {
        return (CanonicalStdoutAction::Drop, None);
    }
    let Some(sid) = value
        .get("params")
        .and_then(|p| p.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return (CanonicalStdoutAction::Forward(line), None);
    };
    match kind.as_str() {
        "user_message_chunk" => {
            if let Some(update) = value.get_mut("params").and_then(|p| p.get_mut("update")) {
                match crate::user_harness_filter::sanitize_user_message_chunk_update(update) {
                    crate::user_harness_filter::UserChunkSanitizeOutcome::DropEmpty => {
                        return (CanonicalStdoutAction::Drop, None);
                    }
                    crate::user_harness_filter::UserChunkSanitizeOutcome::Modified => {
                        if let Ok(rewritten) = serde_json::to_string(value) {
                            return (CanonicalStdoutAction::Forward(rewritten), None);
                        }
                    }
                    crate::user_harness_filter::UserChunkSanitizeOutcome::Unchanged => {}
                }
            }
        }
        "tool_call" | "tool_call_update" => {
            if crate::agent_stream_state::apply_tool_stream_update(
                &mut guard.tool_outputs,
                &sid,
                &kind,
                &mut line,
                value,
            ) {
                return (CanonicalStdoutAction::Drop, None);
            }
        }
        "session_info_update" => {
            if !is_loading
                && let Some((sidecar, guard_opt)) = guard.async_steers.complete_on_idle(&sid, value)
            {
                return (
                    CanonicalStdoutAction::ForwardWithSidecar(line, sidecar),
                    guard_opt,
                );
            }
        }
        "config_option_update" => {
            if let Some(rewritten) = apply_config_option_update(guard, &sid, value) {
                return (CanonicalStdoutAction::Forward(rewritten), None);
            }
        }
        "current_mode_update" => {
            if let Some(rewritten) = apply_current_mode_update(guard, &sid, value) {
                return (CanonicalStdoutAction::Forward(rewritten), None);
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
        "session_compaction" | "compaction" => guard.phase2.observe_native_compaction(&sid),
        _ => {}
    }
    if !is_loading && let Some(sidecar) = guard.phase3.observe_session_update(&sid, &kind, value) {
        let out_line = serde_json::to_string(value).unwrap_or(line);
        return (
            CanonicalStdoutAction::ForwardWithSidecar(out_line, sidecar),
            None,
        );
    }
    if kind == "subagent_update"
        && let Ok(rewritten) = serde_json::to_string(value)
    {
        return (CanonicalStdoutAction::Forward(rewritten), None);
    }
    (CanonicalStdoutAction::Forward(line), None)
}

fn apply_config_option_update(g: &mut CanonicalState, sid: &str, v: &mut Value) -> Option<String> {
    let opts = v
        .get_mut("params")?
        .get_mut("update")?
        .get_mut("configOptions")?
        .as_array_mut()?;
    let injected = g
        .fast_model
        .sync_and_inject(sid, opts, g.default_cwd.clone().as_deref());
    g.configs.store(sid, opts.clone());
    injected.then(|| serde_json::to_string(v).ok()).flatten()
}

fn apply_current_mode_update(g: &mut CanonicalState, sid: &str, v: &Value) -> Option<String> {
    let upd = v.get("params")?.get("update")?;
    let mode = upd
        .get("currentModeId")
        .or_else(|| upd.get("modeId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let opts = g.configs.apply_value(sid, "mode", mode)?;
    crate::agent_elicitation::build_config_option_update_frame(sid, &opts)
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
            let name_low = name.to_ascii_lowercase();
            if name_low.contains("qwen") || name_low.contains("opencode") {
                guard.is_per_cwd_lister = true;
            }
            guard.fast_model.observe_agent_name(name);
        }
        guard.supports_native_steering = crate::agent_elicitation::detect_native_steering(result);
        guard.supports_session_close = result
            .get("agentCapabilities")
            .and_then(|c| c.get("sessionCapabilities"))
            .and_then(|sc| sc.get("close"))
            .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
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
        guard
            .ctx_binding
            .complete_new_session(resp_id, sid.as_deref());
        let mut changed = guard.phase2.augment_session_response(value, false);
        if let Some(sid) = sid {
            if let Some(ref cwd) = req_cwd {
                guard.session_cwds.record(&sid, cwd);
            }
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
        if value.get("error").is_none_or(Value::is_null)
            && guard.session_cwds.get(&sid).is_none()
            && let Some(ref cwd) = req_cwd
        {
            guard.session_cwds.record(&sid, cwd);
        }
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
#[path = "agent_canonical_dispatch_tests.rs"]
mod tests;
