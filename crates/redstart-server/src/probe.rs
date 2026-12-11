use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use redstart_protocol::{
    ContextUsage, build_initialize_request, build_list_sessions_request, build_new_session_request,
    build_prompt_request, format_rpc_error, parse_agent_capabilities, parse_agent_info,
    parse_available_commands, parse_config_options, parse_context_usage, parse_permission_request,
    parse_plan_update, parse_session_info_update, parse_session_list, parse_session_text_delta,
    parse_session_thought_delta, parse_stop_reason, parse_tool_call_update, parse_user_text_delta,
};
use serde::Serialize;
use serde_json::Value;

use crate::agent::AgentHandle;
use crate::registry::AgentSpec;

/// Compatibility probe outcome for a single ACP agent CLI.
#[derive(Debug, Clone, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct ProbeReport {
    pub agent_id: String,
    pub label: String,
    pub command: String,
    pub passed: bool,
    pub initialized: bool,
    pub agent_info: Option<String>,
    pub load_session: bool,
    pub mcp_http: Option<bool>,
    pub mcp_sse: Option<bool>,
    pub list_sessions_ok: Option<usize>,
    pub new_session_ok: bool,
    pub config_option_count: usize,
    pub commands_count: usize,
    pub usage: Option<ContextUsage>,
    pub prompt_ok: Option<bool>,
    pub unknown_updates: Vec<String>,
    pub meta_keys: Vec<String>,
    pub errors: Vec<String>,
}

impl ProbeReport {
    #[must_use]
    pub fn passed(&self) -> bool {
        self.initialized
            && self.new_session_ok
            && self.prompt_ok != Some(false)
            && self.errors.is_empty()
    }
}

#[derive(Default)]
struct ProbeObservations {
    unknown_updates: BTreeSet<String>,
    meta_keys: BTreeSet<String>,
    commands_count: usize,
    usage: Option<ContextUsage>,
}

fn collect_meta_keys(val: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    if let Some(obj) = val.get("_meta").and_then(Value::as_object) {
        for key in obj.keys() {
            out.insert(format!("{prefix}.{key}"));
        }
    }
    if let Some(res) = val.get("result")
        && let Some(obj) = res.get("_meta").and_then(Value::as_object)
    {
        for key in obj.keys() {
            out.insert(format!("{prefix}.result.{key}"));
        }
    }
    if let Some(update) = val.get("params").and_then(|p| p.get("update"))
        && let Some(obj) = update.get("_meta").and_then(Value::as_object)
    {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("update");
        for key in obj.keys() {
            out.insert(format!("{kind}.{key}"));
        }
    }
}

/// Runs a live end-to-end ACP protocol compatibility check against `spec` using Redstart's real
/// `AgentHandle` supervisor and `redstart-protocol` parsers.
#[allow(clippy::too_many_lines)]
pub async fn probe_agent_spec(
    spec: &AgentSpec,
    cwd: &Path,
    run_prompt: bool,
    timeout: Duration,
) -> ProbeReport {
    let mut report = ProbeReport {
        agent_id: spec.id.clone(),
        label: spec.label.clone(),
        command: spec.command_summary(),
        passed: false,
        initialized: false,
        agent_info: None,
        load_session: false,
        mcp_http: None,
        mcp_sse: None,
        list_sessions_ok: None,
        new_session_ok: false,
        config_option_count: 0,
        commands_count: 0,
        usage: None,
        prompt_ok: None,
        unknown_updates: Vec::new(),
        meta_keys: Vec::new(),
        errors: Vec::new(),
    };

    let handle = AgentHandle::spawn_with_id(
        Some(spec.id.clone()),
        spec.command.clone(),
        spec.args.clone(),
        Some(cwd.to_path_buf()),
    );
    let mut rx = handle.subscribe();
    let mut obs = ProbeObservations::default();

    // 1. initialize
    let init_id = 101u64;
    if let Err(err) = handle
        .send_line(build_initialize_request(
            init_id,
            "redstart-probe",
            crate::SERVER_VERSION,
        ))
        .await
    {
        report.errors.push(format!("initialize send failed: {err}"));
        handle.shutdown();
        return report;
    }

    let init_resp = match wait_for_response(&mut rx, init_id, timeout, &mut obs).await {
        Ok(v) => v,
        Err(msg) => {
            report.errors.push(format!("initialize: {msg}"));
            handle.shutdown();
            return report;
        }
    };
    collect_meta_keys(&init_resp, "initialize", &mut obs.meta_keys);

    if let Some(err) = init_resp.get("error").filter(|e| !e.is_null()) {
        report
            .errors
            .push(format!("initialize error: {}", format_rpc_error(err)));
        handle.shutdown();
        return report;
    }

    report.initialized = true;
    report.agent_info = parse_agent_info(&init_resp).map(|i| format!("{} {}", i.name, i.version));
    let caps = parse_agent_capabilities(&init_resp);
    report.load_session = caps.load_session;
    if let Some(mcp_caps) = init_resp
        .get("result")
        .and_then(|r| r.get("agentCapabilities"))
        .and_then(|c| c.get("mcpCapabilities"))
        .and_then(Value::as_object)
    {
        report.mcp_http = mcp_caps.get("http").and_then(Value::as_bool);
        report.mcp_sse = mcp_caps.get("sse").and_then(Value::as_bool);
    }

    // 2. session/list (when advertised)
    if caps.list_sessions {
        let list_id = 102u64;
        if handle
            .send_line(build_list_sessions_request(list_id))
            .await
            .is_ok()
        {
            match wait_for_response(&mut rx, list_id, timeout, &mut obs).await {
                Ok(resp) if resp.get("error").is_none_or(Value::is_null) => {
                    report.list_sessions_ok = Some(parse_session_list(&resp).len());
                }
                Ok(resp) => {
                    let msg = resp
                        .get("error")
                        .map_or_else(|| "unknown error".to_owned(), format_rpc_error);
                    report.errors.push(format!("session/list: {msg}"));
                }
                Err(msg) => report.errors.push(format!("session/list: {msg}")),
            }
        }
    }

    // 3. session/new + configOptions parsing
    let new_id = 103u64;
    let cwd_str = cwd.display().to_string();
    if let Err(err) = handle
        .send_line(build_new_session_request(new_id, &cwd_str))
        .await
    {
        report
            .errors
            .push(format!("session/new send failed: {err}"));
        handle.shutdown();
        return report;
    }

    let new_resp = match wait_for_response(&mut rx, new_id, timeout, &mut obs).await {
        Ok(v) => v,
        Err(msg) => {
            report.errors.push(format!("session/new: {msg}"));
            handle.shutdown();
            return report;
        }
    };
    collect_meta_keys(&new_resp, "session/new", &mut obs.meta_keys);
    if let Some(err) = new_resp.get("error").filter(|e| !e.is_null()) {
        report
            .errors
            .push(format!("session/new error: {}", format_rpc_error(err)));
        handle.shutdown();
        return report;
    }
    let session_id = new_resp
        .get("result")
        .and_then(|r| r.get("sessionId"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    if let Some(sid) = session_id {
        report.new_session_ok = true;
        report.config_option_count = parse_config_options(&new_resp).len();

        // 4. Optional live prompt streaming probe
        if run_prompt {
            let prompt_id = 104u64;
            if handle
                .send_line(build_prompt_request(
                    prompt_id,
                    &sid,
                    "Reply with the single word OK.",
                ))
                .await
                .is_ok()
            {
                match wait_for_response(&mut rx, prompt_id, timeout, &mut obs).await {
                    Ok(resp) if resp.get("error").is_none_or(Value::is_null) => {
                        collect_meta_keys(&resp, "session/prompt", &mut obs.meta_keys);
                        if let Some(u) = parse_context_usage(&resp) {
                            match &mut obs.usage {
                                Some(existing) => existing.merge(&u),
                                None => obs.usage = Some(u),
                            }
                        }
                        let _ = parse_stop_reason(&resp);
                        report.prompt_ok = Some(true);
                    }
                    Ok(resp) => {
                        let msg = resp
                            .get("error")
                            .map_or_else(|| "unknown error".to_owned(), format_rpc_error);
                        report.errors.push(format!("session/prompt: {msg}"));
                        report.prompt_ok = Some(false);
                    }
                    Err(msg) => {
                        report.errors.push(format!("session/prompt: {msg}"));
                        report.prompt_ok = Some(false);
                    }
                }
            }
        }
    } else {
        report
            .errors
            .push("session/new response missing result.sessionId".to_owned());
    }

    report.commands_count = obs.commands_count;
    report.usage = obs.usage;
    report.unknown_updates = obs.unknown_updates.into_iter().collect();
    report.meta_keys = obs.meta_keys.into_iter().collect();
    report.passed = report.passed();
    handle.shutdown();
    report
}

async fn wait_for_response(
    rx: &mut tokio::sync::broadcast::Receiver<crate::agent::OutboundFrame>,
    expected_id: u64,
    timeout: Duration,
    obs: &mut ProbeObservations,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(format!("timed out after {}s", timeout.as_secs()));
        }
        match tokio::time::timeout(deadline - now, rx.recv()).await {
            Ok(Ok(frame)) => {
                let Ok(val) = serde_json::from_str::<Value>(&frame.line) else {
                    continue;
                };
                if val.get("method").is_none()
                    && val.get("id").and_then(Value::as_u64) == Some(expected_id)
                {
                    return Ok(val);
                }
                inspect_notification(&val, obs);
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                return Err("agent stdout stream closed".to_owned());
            }
            Err(_) => {
                return Err(format!("timed out after {}s", timeout.as_secs()));
            }
        }
    }
}

fn inspect_notification(val: &Value, obs: &mut ProbeObservations) {
    collect_meta_keys(val, "notification", &mut obs.meta_keys);
    if let Some((_, cmds)) = parse_available_commands(val) {
        obs.commands_count = obs.commands_count.max(cmds.len());
        return;
    }
    if let Some(usage) = parse_context_usage(val) {
        match &mut obs.usage {
            Some(existing) => existing.merge(&usage),
            None => obs.usage = Some(usage),
        }
        if parse_session_text_delta(val).is_none() {
            return;
        }
    }
    if parse_session_text_delta(val).is_some()
        || parse_user_text_delta(val).is_some()
        || parse_session_thought_delta(val).is_some()
        || parse_tool_call_update(val).is_some()
        || parse_plan_update(val).is_some()
        || parse_session_info_update(val).is_some()
        || parse_permission_request(val).is_some()
        || !parse_config_options(val).is_empty()
        || is_standard_metadata_session_update(val)
    {
        return;
    }
    if let Some(kind) = val
        .get("params")
        .and_then(|p| p.get("update"))
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
    {
        obs.unknown_updates.insert(kind.to_owned());
    } else if let Some(method) = val.get("method").and_then(Value::as_str) {
        obs.unknown_updates.insert(method.to_owned());
    }
}

fn is_standard_metadata_session_update(val: &Value) -> bool {
    val.get("method").and_then(Value::as_str) == Some("session/update")
        && val
            .get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str)
            == Some("session_info_update")
}
