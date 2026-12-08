use std::collections::VecDeque;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::agent_canonical_dispatch::{handle_stdout_method, handle_stdout_response};
use crate::agent_dialect::{
    CANONICAL_ACP_V1, extract_client_canonical_versions, negotiate_canonical_version,
    resolve_abs_cwd,
};
use crate::agent_dialect_config::{
    FastModelTracker, InboundConfigAction, PendingConfigChange, SessionConfigCache,
    parse_set_config_request,
};
use crate::agent_elicitation::{PendingNativeSteer, build_pending_native_steer};
use crate::agent_frame_security::{is_reserved_host_method, rpc_ids_equal};
use crate::agent_mcp_inject::{McpTransport, inject_redstart_mcp, local_mcp_url};
use crate::agent_phase2::{Phase2State, SystemPromptMode};
use crate::agent_phase3::Phase3State;
use crate::agent_turn_coord::SteerTransitionGuard;
use crate::session_cwd::{SessionCwdCache, rewrite_session_rpc_cwd_with_lookup};

const MAX_PENDING_CONFIG_REQS: usize = 32;
const MAX_PENDING_STEERS: usize = 16;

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

/// Action produced by [`CanonicalSessionTracker::process_stdout_line`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CanonicalStdoutAction {
    Forward(String),
    ForwardWithSidecar(String, String),
    RetryStdin(RetryStdinRequest),
    Drop,
}

#[derive(Default)]
pub(crate) struct CanonicalState {
    pub(crate) default_cwd: Option<String>,
    pub(crate) known_cwds: VecDeque<String>,
    pub(crate) session_cwds: SessionCwdCache,
    pub(crate) is_per_cwd_lister: bool,
    pub(crate) supports_native_steering: bool,
    pub(crate) supports_session_close: bool,
    pub(crate) mcp_transport: McpTransport,
    pub(crate) fast_model: FastModelTracker,
    pub(crate) phase2: Phase2State,
    pub(crate) phase3: Phase3State,
    pub(crate) negotiated_version: u32,
    pub(crate) reset_gen: u64,
    pub(crate) pending_init_ids: Vec<(Value, u32)>,
    pub(crate) pending_new_ids: Vec<(Value, Option<String>)>,
    pub(crate) pending_load_ids: Vec<(Value, String, Option<String>)>,
    pub(crate) pending_config_reqs: Vec<PendingConfigChange>,
    pub(crate) pending_auth_ids: Vec<Value>,
    pub(crate) pending_steer_ids: Vec<PendingNativeSteer>,
    pub(crate) pending_prompt_ids: Vec<(Value, String, bool)>,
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
        let dropped = self.observe_stdin_line_with_steer(line, None);
        drop(dropped);
    }

    /// Observes a host-generated retry RPC iff `reset_gen == expected_gen`, marking any
    /// fallback `session/prompt` so [`Self::reset`] notifies the client on child crash/restart.
    #[must_use]
    pub(crate) fn observe_retry_stdin_if_gen(&self, line: &str, expected_gen: u64) -> bool {
        let (committed, evicted) = self.observe_stdin_inner(line, None, Some(expected_gen), true);
        drop(evicted);
        committed
    }

    /// Observes an outbound JSON-RPC line written to child stdin, optionally binding a
    /// `(expected_preempt_gen, SteerTransitionGuard)` to a `_session/steering` request.
    /// Returns any evicted or unconsumed guard so callers drop it outside `canonical.inner`.
    #[must_use]
    pub(crate) fn observe_stdin_line_with_steer(
        &self,
        line: &str,
        steer_ctx: Option<(u64, SteerTransitionGuard)>,
    ) -> Option<SteerTransitionGuard> {
        self.observe_stdin_inner(line, steer_ctx, None, false).1
    }

    fn observe_stdin_inner(
        &self,
        line: &str,
        mut steer_ctx: Option<(u64, SteerTransitionGuard)>,
        expected_gen: Option<u64>,
        notify_prompt_on_reset: bool,
    ) -> (bool, Option<SteerTransitionGuard>) {
        let parsed = serde_json::from_str::<Value>(line).ok();
        let method = parsed
            .as_ref()
            .and_then(|v| v.get("method").and_then(Value::as_str));
        let (Some(value), Some(method)) = (parsed.as_ref(), method) else {
            let ok = expected_gen.is_none_or(|g| self.lock().reset_gen == g);
            return (ok, steer_ctx.map(|(_, g)| g));
        };
        let mut committed = true;
        let evicted = {
            let mut guard = self.lock();
            if expected_gen.is_some_and(|g| guard.reset_gen != g) {
                committed = false;
                None
            } else {
                let resolved_cwd = value
                    .get("params")
                    .and_then(|p| p.get("cwd"))
                    .and_then(Value::as_str)
                    .and_then(resolve_abs_cwd);
                if let Some(ref raw_cwd) = resolved_cwd {
                    crate::agent_list_fanout::record_known_cwd(
                        &mut guard.known_cwds,
                        raw_cwd.clone(),
                    );
                }
                track_inbound_rpc(
                    &mut guard,
                    method,
                    value,
                    resolved_cwd,
                    line,
                    &mut steer_ctx,
                    notify_prompt_on_reset,
                )
            }
        };
        (committed, evicted.or_else(|| steer_ctx.map(|(_, g)| g)))
    }

    /// Intercepts inbound `session/set_config_option` for host-managed extensions (`fast_model`).
    #[must_use]
    pub(crate) fn try_intercept_inbound_set_config(&self, line: String) -> InboundConfigAction {
        let mut guard = self.lock();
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
            let method_owned = method.to_owned();
            return handle_stdout_method(
                &mut self.lock(),
                &method_owned,
                line,
                &mut value,
                is_loading,
            );
        }
        let Some(resp_id) = value.get("id").cloned() else {
            return CanonicalStdoutAction::Forward(line);
        };
        let (action, dropped_guard) = {
            let mut guard = self.lock();
            handle_stdout_response(&mut guard, &resp_id, line, &mut value)
        };
        drop(dropped_guard);
        action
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
    pub(crate) fn session_cwd(&self, session_id: &str) -> Option<String> {
        self.lock().session_cwds.get(session_id)
    }

    #[must_use]
    pub(crate) fn rewrite_session_cwd(&self, line: String) -> String {
        let default_cwd = self.default_cwd();
        rewrite_session_rpc_cwd_with_lookup(
            line,
            |sid| self.session_cwd(sid),
            default_cwd.as_deref(),
        )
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
    pub(crate) fn supports_session_close(&self) -> bool {
        self.lock().supports_session_close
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

    pub(crate) fn reset(&self) -> Vec<Value> {
        let (dropped_steers, fallback_prompts) = {
            let mut guard = self.lock();
            guard.reset_gen = guard.reset_gen.wrapping_add(1);
            guard.supports_native_steering = false;
            guard.supports_session_close = false;
            guard.mcp_transport = McpTransport::default();
            guard.fast_model.reset();
            guard.phase2.reset();
            guard.phase3.reset();
            guard.pending_init_ids.clear();
            guard.pending_new_ids.clear();
            guard.pending_load_ids.clear();
            guard.pending_config_reqs.clear();
            guard.pending_auth_ids.clear();
            let fallbacks: Vec<Value> = guard
                .pending_prompt_ids
                .drain(..)
                .filter_map(|(id, _, notify)| notify.then_some(id))
                .collect();
            guard.configs.clear();
            (std::mem::take(&mut guard.pending_steer_ids), fallbacks)
        };
        let mut interrupted_ids: Vec<Value> =
            dropped_steers.iter().map(|s| s.req_id.clone()).collect();
        for req_id in fallback_prompts {
            if !interrupted_ids.iter().any(|e| rpc_ids_equal(e, &req_id)) {
                interrupted_ids.push(req_id);
            }
        }
        drop(dropped_steers);
        interrupted_ids
    }
}

fn track_inbound_rpc(
    guard: &mut CanonicalState,
    method: &str,
    value: &Value,
    resolved_cwd: Option<String>,
    line: &str,
    steer_ctx: &mut Option<(u64, SteerTransitionGuard)>,
    notify_prompt_on_reset: bool,
) -> Option<SteerTransitionGuard> {
    let id = value
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
        .cloned();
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
                    (req_id, sid, notify_prompt_on_reset),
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
                let (expected_preempt_gen, steer_guard) = match steer_ctx.take() {
                    Some((g, guard)) => (Some(g), Some(guard)),
                    None => (None, None),
                };
                let pending =
                    build_pending_native_steer(req_id, value, expected_preempt_gen, steer_guard);
                return push_bounded_returning(
                    &mut guard.pending_steer_ids,
                    pending,
                    MAX_PENDING_STEERS,
                )
                .and_then(|evicted| evicted.steer_guard);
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
    None
}

fn push_bounded<T>(vec: &mut Vec<T>, item: T, max: usize) {
    let _ = push_bounded_returning(vec, item, max);
}

fn push_bounded_returning<T>(vec: &mut Vec<T>, item: T, max: usize) -> Option<T> {
    let evicted = (vec.len() >= max).then(|| vec.remove(0));
    vec.push(item);
    evicted
}
