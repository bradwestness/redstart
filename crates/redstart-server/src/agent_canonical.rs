use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::agent_canonical_dispatch::{handle_session_update, handle_stdout_response};
use crate::agent_dialect::{
    CANONICAL_ACP_V1, extract_client_canonical_versions, negotiate_canonical_version,
    resolve_abs_cwd,
};
use crate::agent_dialect_config::{
    FastModelTracker, InboundConfigAction, PendingConfigChange, SessionConfigCache,
    parse_set_config_request,
};
use crate::agent_frame_security::is_reserved_host_method;
use crate::agent_mcp_inject::{McpTransport, inject_redstart_mcp, local_mcp_url};
use crate::agent_phase2::{Phase2State, SystemPromptMode};
use crate::agent_phase3::Phase3State;

const MAX_PENDING_CONFIG_REQS: usize = 32;

/// Action produced by [`CanonicalSessionTracker::process_stdout_line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CanonicalStdoutAction {
    Forward(String),
    ForwardWithSidecar(String, String),
    RetryStdin(String),
    Drop,
}

#[derive(Default)]
pub(crate) struct CanonicalState {
    pub(crate) default_cwd: Option<String>,
    pub(crate) known_cwds: VecDeque<String>,
    pub(crate) is_per_cwd_lister: bool,
    pub(crate) supports_native_steering: bool,
    pub(crate) mcp_transport: McpTransport,
    pub(crate) fast_model: FastModelTracker,
    pub(crate) phase2: Phase2State,
    pub(crate) phase3: Phase3State,
    pub(crate) negotiated_version: u32,
    pub(crate) pending_init_ids: Vec<(Value, u32)>,
    pub(crate) pending_new_ids: Vec<(Value, Option<String>)>,
    pub(crate) pending_load_ids: Vec<(Value, String, Option<String>)>,
    pub(crate) pending_config_reqs: Vec<PendingConfigChange>,
    pub(crate) pending_auth_ids: Vec<Value>,
    pub(crate) pending_steer_ids: Vec<Value>,
    pub(crate) pending_prompt_ids: Vec<(Value, String)>,
    pub(crate) configs: SessionConfigCache,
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

        let id = value
            .get("id")
            .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
            .cloned();
        track_inbound_rpc(&mut guard, method, id, &value, resolved_cwd, line);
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

    pub(crate) fn process_stdout_line(
        &self,
        line: String,
        is_loading: bool,
    ) -> CanonicalStdoutAction {
        let Ok(mut value) = serde_json::from_str::<Value>(&line) else {
            return CanonicalStdoutAction::Drop;
        };
        if !value.is_object() {
            return CanonicalStdoutAction::Drop;
        }
        if let Some(method) = value.get("method").and_then(Value::as_str)
            && !method.trim().is_empty()
        {
            if is_reserved_host_method(method) {
                return CanonicalStdoutAction::Drop;
            }
            if method == "session/update" {
                let mut guard = self.lock();
                return handle_session_update(&mut guard, line, &mut value, is_loading);
            }
            return CanonicalStdoutAction::Forward(line);
        }
        let Some(resp_id) = value.get("id").cloned() else {
            return CanonicalStdoutAction::Forward(line);
        };
        let mut guard = self.lock();
        handle_stdout_response(&mut guard, &resp_id, line, &mut value)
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
        let mut guard = self.lock();
        let allow_hint = guard.phase2.system_prompt_mode != SystemPromptMode::PromptFallback;
        let url = local_mcp_url();
        let exe = std::env::current_exe().ok();
        let with_mcp = inject_redstart_mcp(
            line,
            guard.mcp_transport,
            allow_hint,
            url.as_deref(),
            exe.as_deref(),
        );
        guard.phase2.rewrite_inbound_line(with_mcp)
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
        guard.mcp_transport = McpTransport::default();
        guard.fast_model.reset();
        guard.phase2.reset();
        guard.phase3.reset();
        guard.pending_init_ids.clear();
        guard.pending_new_ids.clear();
        guard.pending_load_ids.clear();
        guard.pending_config_reqs.clear();
        guard.pending_auth_ids.clear();
        guard.pending_steer_ids.clear();
        guard.pending_prompt_ids.clear();
        guard.configs.clear();
    }
}

fn track_inbound_rpc(
    guard: &mut CanonicalState,
    method: &str,
    id: Option<Value>,
    value: &Value,
    resolved_cwd: Option<String>,
    line: &str,
) {
    let extract_sid = || {
        value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match method {
        "initialize" => {
            if let Some(req_id) = id {
                let negotiated =
                    negotiate_canonical_version(&extract_client_canonical_versions(line));
                guard.negotiated_version = negotiated;
                push_bounded(
                    &mut guard.pending_init_ids,
                    (req_id, negotiated),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "session/new" | "session/fork" => {
            if let Some(req_id) = id {
                push_bounded(
                    &mut guard.pending_new_ids,
                    (req_id, resolved_cwd),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "session/load" | "session/resume" => {
            if let (Some(req_id), Some(sid)) = (id, extract_sid()) {
                push_bounded(
                    &mut guard.pending_load_ids,
                    (req_id, sid, resolved_cwd),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "session/prompt" => {
            if let (Some(req_id), Some(sid)) = (id, extract_sid()) {
                push_bounded(
                    &mut guard.pending_prompt_ids,
                    (req_id, sid),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "authenticate" => {
            if let Some(req_id) = id {
                push_bounded(&mut guard.pending_auth_ids, req_id, MAX_PENDING_CONFIG_REQS);
            }
        }
        "_session/steering" => {
            if let Some(req_id) = id {
                push_bounded(
                    &mut guard.pending_steer_ids,
                    req_id,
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

fn push_bounded<T>(vec: &mut Vec<T>, item: T, max: usize) {
    if vec.len() >= max {
        vec.remove(0);
    }
    vec.push(item);
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::agent_state::LiveEmptySessionCache;

    #[test]
    fn live_empty_session_cache_updates_config_and_evicts_on_prompt() {
        let cache = LiveEmptySessionCache::default();
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":10,"method":"session/new","params":{"cwd":"/tmp"}}"#,
        );
        cache.observe_stdout_line(
            r#"{"jsonrpc":"2.0","id":10,"result":{"sessionId":"qwen-1","configOptions":[{"id":"mode","name":"Mode","currentValue":"auto","options":[{"value":"auto","name":"Auto"}]}]}}"#,
        );
        cache.update_config_options(
            "qwen-1",
            &json!([{"id":"fast_model","name":"Fast Model","currentValue":"llama-fast","options":[]}]),
        );
        let load = cache
            .try_handle_load_or_resume(
                r#"{"jsonrpc":"2.0","id":11,"method":"session/load","params":{"sessionId":"qwen-1","cwd":"/tmp"}}"#,
            )
            .expect("cached");
        let parsed: Value = serde_json::from_str(&load).expect("json");
        assert_eq!(
            parsed["result"]["configOptions"][0]["currentValue"],
            "llama-fast"
        );
        cache.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":12,"method":"session/prompt","params":{"sessionId":"qwen-1","prompt":[]}}"#,
        );
        assert!(
            cache
                .try_handle_load_or_resume(
                    r#"{"jsonrpc":"2.0","id":13,"method":"session/load","params":{"sessionId":"qwen-1","cwd":"/tmp"}}"#,
                )
                .is_none()
        );
    }
}
