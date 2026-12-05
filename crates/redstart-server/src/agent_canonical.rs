use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tracing::debug;

use crate::agent_dialect::{
    CANONICAL_ACP_V1, extract_client_canonical_versions, negotiate_canonical_version,
    resolve_abs_cwd, stamp_canonical_init_meta,
};
use crate::agent_dialect_config::{
    FastModelTracker, InboundConfigAction, PendingConfigChange, SessionConfigCache,
    parse_set_config_request, resolve_set_config_response,
};
use crate::agent_phase2::Phase2State;
use crate::agent_phase3::Phase3State;

const MAX_PENDING_CONFIG_REQS: usize = 32;

/// Action produced by [`CanonicalSessionTracker::process_stdout_line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CanonicalStdoutAction {
    Forward(String),
    ForwardWithSidecar(String, String),
    RetryStdin(String),
}

#[derive(Default)]
struct CanonicalState {
    default_cwd: Option<String>,
    known_cwds: VecDeque<String>,
    is_per_cwd_lister: bool,
    supports_native_steering: bool,
    fast_model: FastModelTracker,
    phase2: Phase2State,
    phase3: Phase3State,
    negotiated_version: u32,
    pending_init_ids: Vec<(Value, u32)>,
    pending_new_ids: Vec<(Value, Option<String>)>,
    pending_load_ids: Vec<(Value, String, Option<String>)>,
    pending_config_reqs: Vec<PendingConfigChange>,
    configs: SessionConfigCache,
}

/// Stateful host-side ACP canonicalizer attached to each [`AgentHandle`].
///
/// Owns per-session canonical `configOptions` snapshots, transparent `session/set_config_option`
/// -> `session/set_mode`/`session/set_model` fallback (Gemini CLI), `current_mode_update` ->
/// `config_option_update` translation, `initialize` canonical version negotiation, and known
/// workspace `cwd` tracking for per-workspace `session/list` fan-out (Qwen).
#[derive(Clone, Default)]
pub(crate) struct CanonicalSessionTracker {
    inner: Arc<Mutex<CanonicalState>>,
}

impl CanonicalSessionTracker {
    #[must_use]
    pub(crate) fn new(command: &str, cwd: Option<&Path>) -> Self {
        let mut st = CanonicalState {
            negotiated_version: CANONICAL_ACP_V1,
            is_per_cwd_lister: command.to_ascii_lowercase().contains("qwen"),
            fast_model: FastModelTracker::new(command),
            ..CanonicalState::default()
        };
        if let Some(dir) = cwd.and_then(Path::to_str).and_then(resolve_abs_cwd) {
            st.default_cwd = Some(dir.clone());
            st.known_cwds.push_back(dir);
        }
        Self {
            inner: Arc::new(Mutex::new(st)),
        }
    }

    pub(crate) fn observe_stdin_line(&self, line: &str) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return;
        };
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let resolved_cwd = value
            .get("params")
            .and_then(|p| p.get("cwd"))
            .and_then(Value::as_str)
            .and_then(resolve_abs_cwd);
        if let Some(ref raw_cwd) = resolved_cwd {
            crate::agent_list_fanout::record_known_cwd(&mut guard.known_cwds, raw_cwd.clone());
        }

        let id = value.get("id").filter(|v| !v.is_null()).cloned();
        match method {
            "initialize" => {
                if let Some(req_id) = id {
                    let versions = extract_client_canonical_versions(line);
                    let negotiated = negotiate_canonical_version(&versions);
                    guard.negotiated_version = negotiated;
                    push_bounded(
                        &mut guard.pending_init_ids,
                        (req_id, negotiated),
                        MAX_PENDING_CONFIG_REQS,
                    );
                }
            }
            "session/new" => {
                if let Some(req_id) = id {
                    push_bounded(
                        &mut guard.pending_new_ids,
                        (req_id, resolved_cwd),
                        MAX_PENDING_CONFIG_REQS,
                    );
                }
            }
            "session/load" | "session/resume" => {
                if let Some(req_id) = id
                    && let Some(sid) = value
                        .get("params")
                        .and_then(|p| p.get("sessionId"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                {
                    push_bounded(
                        &mut guard.pending_load_ids,
                        (req_id, sid.to_owned(), resolved_cwd),
                        MAX_PENDING_CONFIG_REQS,
                    );
                }
            }
            "session/set_config_option" => {
                if let Some(req) = parse_set_config_request(line) {
                    push_bounded(
                        &mut guard.pending_config_reqs,
                        PendingConfigChange {
                            req_id: req.req_id,
                            session_id: req.session_id,
                            config_id: req.config_id,
                            value: req.value,
                            fallback_sent: false,
                            is_fast_model_rpc: false,
                        },
                        MAX_PENDING_CONFIG_REQS,
                    );
                }
            }
            _ => {}
        }
    }

    /// Intercepts inbound `session/set_config_option` for host-managed extensions (`fast_model`).
    #[must_use]
    pub(crate) fn try_intercept_inbound_set_config(&self, line: String) -> InboundConfigAction {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let default_cwd = guard.default_cwd.clone();
        let CanonicalState {
            fast_model,
            pending_config_reqs,
            configs,
            ..
        } = &mut *guard;
        fast_model.intercept_set_config(
            line,
            default_cwd.as_deref(),
            pending_config_reqs,
            configs,
            MAX_PENDING_CONFIG_REQS,
        )
    }

    pub(crate) fn process_stdout_line(&self, line: String) -> CanonicalStdoutAction {
        let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
            return CanonicalStdoutAction::Forward(line);
        };

        if value.get("method").and_then(Value::as_str) == Some("session/update") {
            return self.process_session_update(line, &mut value);
        }

        if value.get("method").is_some() {
            return CanonicalStdoutAction::Forward(line);
        }
        let Some(resp_id) = value.get("id").cloned() else {
            return CanonicalStdoutAction::Forward(line);
        };

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if let Some(pos) = guard
            .pending_init_ids
            .iter()
            .position(|(p, _)| p == &resp_id)
        {
            let (_, negotiated) = guard.pending_init_ids.remove(pos);
            return apply_init_response(&mut guard, negotiated, line, &mut value);
        }

        if let Some(pos) = guard
            .pending_new_ids
            .iter()
            .position(|(p, _)| p == &resp_id)
        {
            let (_, req_cwd) = guard.pending_new_ids.remove(pos);
            let sid = value
                .get("result")
                .and_then(|r| r.get("sessionId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let mut changed = guard.phase2.augment_session_response(&mut value, false);
            if let Some(sid) = sid {
                guard.fast_model.record_session_cwd(&sid, req_cwd);
                guard.phase2.bind_new_session_id(&resp_id, &sid);
                changed |= augment_result_config_options(&mut guard, &sid, &mut value);
            }
            if changed && let Ok(rewritten) = serde_json::to_string(&value) {
                return CanonicalStdoutAction::Forward(rewritten);
            }
            return CanonicalStdoutAction::Forward(line);
        }

        if let Some(pos) = guard
            .pending_load_ids
            .iter()
            .position(|(p, _, _)| p == &resp_id)
        {
            let (_, sid, req_cwd) = guard.pending_load_ids.remove(pos);
            guard.fast_model.record_session_cwd(&sid, req_cwd);
            let mut changed = guard.phase2.augment_session_response(&mut value, true);
            changed |= augment_result_config_options(&mut guard, &sid, &mut value);
            if changed && let Ok(rewritten) = serde_json::to_string(&value) {
                return CanonicalStdoutAction::Forward(rewritten);
            }
            return CanonicalStdoutAction::Forward(line);
        }

        if let Some(sidecar) = guard
            .phase2
            .take_completed_compact_notification(&resp_id, &value)
        {
            return CanonicalStdoutAction::ForwardWithSidecar(line, sidecar);
        }

        if let Some(pos) = guard
            .pending_config_reqs
            .iter()
            .position(|p| p.req_id == resp_id)
        {
            let default_cwd = guard.default_cwd.clone();
            let CanonicalState {
                pending_config_reqs,
                configs,
                fast_model,
                ..
            } = &mut *guard;
            let (retry, out_line) = resolve_set_config_response(
                pending_config_reqs,
                pos,
                configs,
                fast_model,
                default_cwd.as_deref(),
                line,
                &mut value,
            );
            if let Some(req_line) = retry {
                debug!("Translating -32601 set_config_option into legacy fallback RPC on host");
                return CanonicalStdoutAction::RetryStdin(req_line);
            }
            return CanonicalStdoutAction::Forward(out_line);
        }

        if let Some(sidecar) = guard.phase3.maybe_build_auth_required_sidecar(&value) {
            return CanonicalStdoutAction::ForwardWithSidecar(line, sidecar);
        }

        CanonicalStdoutAction::Forward(line)
    }

    fn process_session_update(&self, line: String, value: &mut Value) -> CanonicalStdoutAction {
        let Some(sid) = value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return CanonicalStdoutAction::Forward(line);
        };
        let kind = value
            .get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match kind.as_str() {
            "config_option_update" => {
                if let Some(opts) = value
                    .get_mut("params")
                    .and_then(|p| p.get_mut("update"))
                    .and_then(|u| u.get_mut("configOptions"))
                    .and_then(Value::as_array_mut)
                {
                    let default_cwd = guard.default_cwd.clone();
                    let injected =
                        guard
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
                        crate::agent_elicitation::build_config_option_update_frame(
                            &sid,
                            &updated_opts,
                        )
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
            _ => {}
        }
        if let Some(sidecar) = guard.phase3.observe_session_update(&sid, &kind, value) {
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

    /// Returns `(req_id, extra_cwds)` when an inbound `session/list {}` (no `cwd`) should be
    /// fanned out across known workspace directories for a per-`cwd` agent such as `qwen`.
    #[must_use]
    pub(crate) fn plan_session_list_fanout(
        &self,
        line: &str,
        extra_hints: &[String],
    ) -> Option<(Value, Vec<String>)> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.is_per_cwd_lister {
            return None;
        }
        crate::agent_list_fanout::plan_fanout_cwds(
            line,
            guard.default_cwd.as_deref(),
            guard.known_cwds.iter(),
            extra_hints,
        )
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CanonicalState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[must_use]
    pub(crate) fn default_cwd(&self) -> Option<String> {
        self.lock().default_cwd.clone()
    }

    #[must_use]
    pub(crate) fn cached_config_options(&self, sid: &str) -> Option<Vec<Value>> {
        self.lock().configs.get(sid)
    }

    #[must_use]
    pub(crate) fn supports_native_steering(&self) -> bool {
        self.lock().supports_native_steering
    }

    #[must_use]
    pub(crate) fn rewrite_inbound_phase2(&self, line: String) -> String {
        self.lock().phase2.rewrite_inbound_line(line)
    }

    #[must_use]
    pub(crate) fn cached_available_commands(&self) -> Vec<Value> {
        self.lock().phase2.cached_commands()
    }

    #[must_use]
    pub(crate) fn augment_short_circuited_load_response(&self, resp: String) -> String {
        let Ok(mut val) = serde_json::from_str::<Value>(&resp) else {
            return resp;
        };
        if self.lock().phase2.augment_session_response(&mut val, true)
            && let Ok(rewritten) = serde_json::to_string(&val)
        {
            return rewritten;
        }
        resp
    }

    pub(crate) fn reset(&self) {
        let mut guard = self.lock();
        guard.supports_native_steering = false;
        guard.phase2.reset();
        guard.phase3.reset();
        guard.pending_init_ids.clear();
        guard.pending_new_ids.clear();
        guard.pending_load_ids.clear();
        guard.pending_config_reqs.clear();
        guard.configs.clear();
    }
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
        guard.phase2.observe_init_result(result);
        stamp_canonical_init_meta(result, negotiated);
        guard.phase3.observe_and_stamp_init_auth(result);
        if let Ok(rewritten) = serde_json::to_string(value) {
            return CanonicalStdoutAction::Forward(rewritten);
        }
    }
    CanonicalStdoutAction::Forward(line)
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

fn push_bounded<T>(vec: &mut Vec<T>, item: T, max: usize) {
    if vec.len() >= max {
        vec.remove(0);
    }
    vec.push(item);
}
