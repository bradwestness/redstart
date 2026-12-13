use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

pub(crate) use crate::agent_canonical_dispatch::{
    CanonicalStdoutAction, NativeSteerRetryContext, RetryStdinRequest,
};
use crate::agent_canonical_dispatch::{handle_stdout_method, handle_stdout_response};
use crate::agent_canonical_inbound::{InboundTrackFlags, track_inbound_rpc};
use crate::agent_dialect::{CANONICAL_ACP_V1, resolve_abs_cwd};
use crate::agent_dialect_config::{
    FastModelTracker, InboundConfigAction, PendingConfigChange, SessionConfigCache,
};
use crate::agent_elicitation::PendingNativeSteer;
use crate::agent_frame_security::{is_reserved_host_method, rpc_ids_equal};
use crate::agent_mcp_inject::{McpTransport, inject_redstart_mcp};
use crate::agent_phase2::{Phase2State, SystemPromptMode};
use crate::agent_phase3::Phase3State;
use crate::agent_stream_state::CancelledAsyncSteer;
use crate::agent_turn_coord::SteerTransitionGuard;
use crate::mcp_context_tokens::{
    McpContextTokenStore, RpcPrefixCtxTokenGuard, SessionCtxTokenBinding, StagedCtxToken,
};
use crate::session_cwd::{
    SessionCwdCache, collect_known_session_cwds, rewrite_session_rpc_cwd_with_lookup,
};

const MAX_PENDING_CONFIG_REQS: usize = 32;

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
    pub(crate) async_steers: crate::agent_stream_state::AsyncSteerTracker,
    pub(crate) tool_outputs: crate::agent_stream_state::ToolOutputAccumulator,
    pub(crate) pending_prompt_ids: Vec<(Value, String, bool)>,
    pub(crate) configs: SessionConfigCache,
    pub(crate) ctx_binding: SessionCtxTokenBinding,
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
        let cmd_low = command.to_ascii_lowercase();
        let mut st = CanonicalState {
            negotiated_version: CANONICAL_ACP_V1,
            is_per_cwd_lister: cmd_low.contains("qwen") || cmd_low.contains("opencode"),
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

    #[cfg(test)]
    pub(crate) fn observe_stdin_line(&self, line: &str) {
        let _ = self.observe_stdin_line_returning(line);
    }

    #[must_use]
    pub(crate) fn observe_stdin_line_returning(&self, line: &str) -> Option<CancelledAsyncSteer> {
        self.observe_stdin_line_with_steer(line, None)
    }

    pub(crate) fn abort_staged_load(&self, req_id: &Value, staged: Option<&StagedCtxToken>) {
        let binding = {
            let mut guard = self.lock();
            if let Some(pos) = guard
                .pending_load_ids
                .iter()
                .rposition(|(id, _, _)| rpc_ids_equal(id, req_id))
            {
                guard.pending_load_ids.remove(pos);
            }
            guard.ctx_binding.clone()
        };
        if let Some(tok) = staged {
            binding.abort_staged(tok);
        }
    }

    #[must_use]
    pub(crate) fn ctx_binding(&self) -> SessionCtxTokenBinding {
        self.lock().ctx_binding.clone()
    }

    #[must_use]
    pub(crate) fn current_ctx_token_seq(&self) -> u64 {
        self.ctx_binding().current_seq()
    }

    /// Runs `session/close` canonical cleanup after an atomic idle-close commit without
    /// revoking tokens ordered after `close_world_seq` or cancelling a newer guarded async steer.
    #[must_use]
    pub(crate) fn observe_idle_close(
        &self,
        session_id: &str,
        close_world_seq: u64,
        max_ctx_seq: u64,
    ) -> Option<CancelledAsyncSteer> {
        let mut guard = self.lock();
        guard
            .ctx_binding
            .revoke_for_session_at(session_id, close_world_seq, max_ctx_seq);
        guard
            .async_steers
            .remove_unguarded(session_id)
            .map(CancelledAsyncSteer::cancelled)
    }

    /// Observes a host-generated retry RPC iff `reset_gen == expected_gen`, marking any
    /// fallback `session/prompt` so [`Self::reset`] notifies the client on child crash/restart.
    #[must_use]
    pub(crate) fn observe_retry_stdin_if_gen(
        &self,
        line: &str,
        expected_gen: u64,
    ) -> (bool, Option<CancelledAsyncSteer>) {
        let (ok, evicted, _) = self.observe_stdin_inner(
            line,
            None,
            Some(expected_gen),
            InboundTrackFlags {
                notify_prompt_on_reset: true,
                defer_close_token_revoke: false,
            },
        );
        (ok, evicted)
    }

    /// Observes an inbound RPC before `AgentSessionWorld` commit, deferring `session/close`
    /// correlation-token revocation so it can be ordered by the authoritative world `commit_seq`.
    #[must_use]
    pub(crate) fn observe_stdin_for_commit(
        &self,
        line: &str,
    ) -> (Option<CancelledAsyncSteer>, Option<(String, u64)>) {
        let (_, evicted, close_ctx) = self.observe_stdin_inner(
            line,
            None,
            None,
            InboundTrackFlags {
                notify_prompt_on_reset: false,
                defer_close_token_revoke: true,
            },
        );
        (evicted, close_ctx)
    }

    /// Observes an outbound JSON-RPC line written to child stdin, optionally binding a
    /// `(expected_preempt_gen, SteerTransitionGuard)` to a `_session/steering` request.
    /// Returns any evicted/cancelled async steer so callers settle it outside `canonical.inner`.
    #[must_use]
    pub(crate) fn observe_stdin_line_with_steer(
        &self,
        line: &str,
        steer_ctx: Option<(u64, SteerTransitionGuard)>,
    ) -> Option<CancelledAsyncSteer> {
        self.observe_stdin_inner(line, steer_ctx, None, InboundTrackFlags::default())
            .1
    }

    fn observe_stdin_inner(
        &self,
        line: &str,
        mut steer_ctx: Option<(u64, SteerTransitionGuard)>,
        expected_gen: Option<u64>,
        flags: InboundTrackFlags,
    ) -> (bool, Option<CancelledAsyncSteer>, Option<(String, u64)>) {
        let parsed = serde_json::from_str::<Value>(line).ok();
        let method = parsed
            .as_ref()
            .and_then(|v| v.get("method").and_then(Value::as_str));
        let (Some(value), Some(method)) = (parsed.as_ref(), method) else {
            let ok = expected_gen.is_none_or(|g| self.lock().reset_gen == g);
            drop(steer_ctx);
            return (ok, None, None);
        };
        let mut committed = true;
        let (evicted, close_ctx) = {
            let mut guard = self.lock();
            if expected_gen.is_some_and(|g| guard.reset_gen != g) {
                committed = false;
                (None, None)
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
                    flags,
                )
            }
        };
        drop(steer_ctx);
        (committed, evicted, close_ctx)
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
            let (action, completed_guard) = {
                let mut guard = self.lock();
                handle_stdout_method(&mut guard, &method_owned, line, &mut value, is_loading)
            };
            if let Some(g) = completed_guard {
                g.set_suppressed_finish("end_turn", false);
                drop(g);
            }
            return action;
        }
        let Some(resp_id) = value.get("id").cloned() else {
            return CanonicalStdoutAction::Forward(line);
        };
        let (action, cleanup) = {
            let mut guard = self.lock();
            handle_stdout_response(&mut guard, &resp_id, line, &mut value)
        };
        cleanup.finish();
        action
    }

    #[must_use]
    pub(crate) fn is_per_cwd_lister(&self) -> bool {
        self.lock().is_per_cwd_lister
    }

    #[must_use]
    pub(crate) fn snapshot_fanout_cwds(&self) -> Option<(Option<String>, Vec<String>)> {
        let g = self.lock();
        g.is_per_cwd_lister.then(|| {
            (
                g.default_cwd.clone(),
                g.known_cwds.iter().cloned().collect(),
            )
        })
    }

    pub(crate) fn observe_session_list_entries(&self, entries: &[Value]) {
        self.lock()
            .session_cwds
            .observe_session_list_result(&serde_json::json!({ "sessions": entries }));
    }

    #[must_use]
    pub(crate) fn plan_session_list_fanout(
        &self,
        line: &str,
        extra_hints: &[String],
    ) -> Option<(Value, Vec<String>)> {
        let (default_cwd, known_cwds) = self.snapshot_fanout_cwds()?;
        crate::agent_list_fanout::plan_fanout_cwds(
            line,
            default_cwd.as_deref(),
            known_cwds.iter(),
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
    pub(crate) fn all_session_cwds(&self, limit: usize) -> Vec<String> {
        let guard = self.lock();
        collect_known_session_cwds(&guard.session_cwds, &guard.known_cwds, limit)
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

    pub(crate) fn attach_ctx_tokens(&self, agent_id: String, store: McpContextTokenStore) {
        self.lock().ctx_binding.attach(agent_id, store);
    }

    #[must_use]
    pub(crate) fn bind_rpc_prefix_ctx_token(
        &self,
        prefix: &str,
        token: &str,
    ) -> RpcPrefixCtxTokenGuard {
        self.lock().ctx_binding.bind_rpc_prefix(prefix, token)
    }

    #[must_use]
    pub(crate) fn rewrite_inbound_phase2(&self, line: String) -> (String, Option<StagedCtxToken>) {
        let mut guard = self.lock();
        let allow_hint = guard.phase2.system_prompt_mode != SystemPromptMode::PromptFallback;
        let (url, staged) = guard.ctx_binding.resolve_mcp_url_staged(
            &line,
            guard.default_cwd.as_deref(),
            MAX_PENDING_CONFIG_REQS,
        );
        let exe = std::env::current_exe().ok();
        let with_mcp = inject_redstart_mcp(
            line,
            guard.mcp_transport,
            allow_hint,
            url.as_deref(),
            exe.as_deref(),
        );
        (guard.phase2.rewrite_inbound_line(with_mcp), staged)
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
        let (dropped_steers, dropped_async, fallback_prompts) = {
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
            guard.ctx_binding.reset_pending();
            guard.tool_outputs.clear();
            let fallbacks: Vec<Value> = guard
                .pending_prompt_ids
                .drain(..)
                .filter_map(|(id, _, notify)| notify.then_some(id))
                .collect();
            guard.configs.clear();
            (
                std::mem::take(&mut guard.pending_steer_ids),
                guard.async_steers.drain_all(),
                fallbacks,
            )
        };
        let mut interrupted_ids: Vec<Value> =
            dropped_steers.iter().map(|s| s.req_id.clone()).collect();
        for req_id in dropped_async
            .iter()
            .map(|p| p.req_id.clone())
            .chain(fallback_prompts)
        {
            if !interrupted_ids.iter().any(|e| rpc_ids_equal(e, &req_id)) {
                interrupted_ids.push(req_id);
            }
        }
        drop((dropped_steers, dropped_async));
        interrupted_ids
    }
}
