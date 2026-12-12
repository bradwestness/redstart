use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Map, Value, json};

pub(crate) use crate::agent_config_norm::normalize_config_options_in_container;
use crate::agent_config_norm::{build_legacy_config_fallback, update_config_options_value};
use crate::agent_fast_model::{
    FAST_MODEL_CONFIG_ID, FastModelBackend, decode_fast_model_value, encode_fast_model_value,
    has_fast_model_option, inject_fast_model_option, validate_fast_model_value,
};

const MAX_TRACKED_CONFIG_SESSIONS: usize = 64;

/// Action produced when intercepting an inbound `session/set_config_option` for a host-managed
/// Redstart extension (such as `fast_model`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundConfigAction {
    PassThrough(String),
    RewriteToAgent(String),
    DirectReply(String),
}

/// Parsed fields of an inbound `session/set_config_option` request.
#[derive(Debug, Clone)]
pub(crate) struct SetConfigRequest {
    pub req_id: Value,
    pub session_id: String,
    pub config_id: String,
    pub value: String,
}

#[must_use]
pub(crate) fn parse_set_config_request(line: &str) -> Option<SetConfigRequest> {
    if !line.contains("\"session/set_config_option\"") {
        return None;
    }
    let val: Value = serde_json::from_str(line).ok()?;
    if val.get("method").and_then(Value::as_str) != Some("session/set_config_option") {
        return None;
    }
    let req_id = val
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))?
        .clone();
    let params = val.get("params")?;
    let session_id = params.get("sessionId").and_then(Value::as_str)?.to_owned();
    let config_id = params.get("configId").and_then(Value::as_str)?.to_owned();
    let value = params.get("value").and_then(|v| {
        v.as_str()
            .map(str::to_owned)
            .or_else(|| v.as_bool().map(|b| b.to_string()))
    })?;
    Some(SetConfigRequest {
        req_id,
        session_id,
        config_id,
        value,
    })
}

/// Stateful per-agent tracker for the Redstart `_redstart_fast_model` ACP extension.
#[derive(Default)]
pub(crate) struct FastModelTracker {
    backend: FastModelBackend,
    override_val: Option<String>,
    native_sessions: HashSet<String>,
    native_order: VecDeque<String>,
    session_cwds: HashMap<String, String>,
    cwd_order: VecDeque<String>,
}

impl FastModelTracker {
    #[must_use]
    pub(crate) fn new(command: &str) -> Self {
        Self {
            backend: FastModelBackend::detect(command),
            ..Self::default()
        }
    }

    pub(crate) fn observe_agent_name(&mut self, name: &str) {
        let detected = FastModelBackend::detect(name);
        if detected.is_enabled() {
            self.backend = detected;
        }
    }

    pub(crate) fn record_session_cwd(&mut self, sid: &str, cwd: Option<String>) {
        if let Some(c) = cwd {
            if !self.session_cwds.contains_key(sid) {
                while self.session_cwds.len() >= MAX_TRACKED_CONFIG_SESSIONS {
                    if let Some(evicted) = self.cwd_order.pop_front() {
                        self.session_cwds.remove(&evicted);
                    } else {
                        break;
                    }
                }
                self.cwd_order.push_back(sid.to_owned());
            }
            self.session_cwds.insert(sid.to_owned(), c);
        }
    }

    pub(crate) fn record_override(&mut self, raw_value: &str) {
        self.override_val = Some(decode_fast_model_value(raw_value).to_owned());
    }

    pub(crate) fn reset(&mut self) {
        self.override_val = None;
        self.native_sessions.clear();
        self.native_order.clear();
        self.session_cwds.clear();
        self.cwd_order.clear();
    }

    pub(crate) fn sync_and_inject(
        &mut self,
        sid: &str,
        opts: &mut Vec<Value>,
        default_cwd: Option<&str>,
    ) -> bool {
        if has_fast_model_option(opts) {
            if self.native_sessions.insert(sid.to_owned()) {
                while self.native_sessions.len() > MAX_TRACKED_CONFIG_SESSIONS {
                    if let Some(evicted) = self.native_order.pop_front() {
                        self.native_sessions.remove(&evicted);
                    } else {
                        break;
                    }
                }
                self.native_order.push_back(sid.to_owned());
            }
            return false;
        }
        let cwd = self
            .session_cwds
            .get(sid)
            .map(String::as_str)
            .or(default_cwd);
        inject_fast_model_option(self.backend, opts, self.override_val.as_deref(), cwd)
    }

    pub(crate) fn intercept_set_config(
        &mut self,
        line: String,
        default_cwd: Option<&str>,
        pending_reqs: &mut Vec<PendingConfigChange>,
        configs: &mut SessionConfigCache,
        max_pending: usize,
    ) -> InboundConfigAction {
        let Some(req) = parse_set_config_request(&line) else {
            return InboundConfigAction::PassThrough(line);
        };
        if req.config_id != FAST_MODEL_CONFIG_ID
            || !self.backend.is_enabled()
            || self.native_sessions.contains(&req.session_id)
        {
            return InboundConfigAction::PassThrough(line);
        }
        if let Err(msg) = validate_fast_model_value(&req.value) {
            return InboundConfigAction::DirectReply(
                json!({"jsonrpc": "2.0", "id": req.req_id, "error": {"code": -32602, "message": msg}})
                    .to_string(),
            );
        }
        let decoded = decode_fast_model_value(&req.value);
        let canonical_val = if self.backend == FastModelBackend::Qwen {
            crate::agent_fast_model::qwen_base_model_id(decoded)
        } else {
            decoded
        };
        let normalized_val = encode_fast_model_value(Some(canonical_val));
        let cwd = self
            .session_cwds
            .get(&req.session_id)
            .map(String::as_str)
            .or(default_cwd);
        if let Some(rpc_line) = self
            .backend
            .build_rpc_mutation(&req.req_id, &normalized_val, cwd)
        {
            if pending_reqs.len() >= max_pending {
                pending_reqs.remove(0);
            }
            pending_reqs.push(PendingConfigChange {
                req_id: req.req_id,
                session_id: req.session_id,
                config_id: req.config_id,
                value: normalized_val,
                fallback_sent: true,
                is_fast_model_rpc: true,
            });
            return InboundConfigAction::RewriteToAgent(rpc_line);
        }
        match self.backend.apply_local_config_mutation(&normalized_val) {
            Ok(true) => {
                self.record_override(&normalized_val);
                let mut result = Map::new();
                if let Some(updated) =
                    configs.apply_value(&req.session_id, &req.config_id, &normalized_val)
                {
                    result.insert("configOptions".to_owned(), Value::Array(updated));
                }
                result.insert(
                    "_meta".to_owned(),
                    json!({ "redstart": { "sessionId": req.session_id } }),
                );
                InboundConfigAction::DirectReply(
                    json!({"jsonrpc": "2.0", "id": req.req_id, "result": Value::Object(result)})
                        .to_string(),
                )
            }
            Ok(false) => InboundConfigAction::PassThrough(line),
            Err(msg) => InboundConfigAction::DirectReply(
                json!({"jsonrpc": "2.0", "id": req.req_id, "error": {"code": -32000, "message": msg}})
                    .to_string(),
            ),
        }
    }
}

/// Bounded per-session cache of canonical `configOptions` snapshots.
#[derive(Default)]
pub(crate) struct SessionConfigCache {
    configs: HashMap<String, Vec<Value>>,
    order: VecDeque<String>,
}

impl SessionConfigCache {
    pub(crate) fn store(&mut self, sid: &str, opts: Vec<Value>) {
        if !self.configs.contains_key(sid) {
            while self.configs.len() >= MAX_TRACKED_CONFIG_SESSIONS {
                if let Some(evicted) = self.order.pop_front() {
                    self.configs.remove(&evicted);
                } else {
                    break;
                }
            }
            self.order.push_back(sid.to_owned());
        }
        self.configs.insert(sid.to_owned(), opts);
    }

    pub(crate) fn apply_value(
        &mut self,
        sid: &str,
        config_id: &str,
        next_val: &str,
    ) -> Option<Vec<Value>> {
        let opts = self.configs.get_mut(sid)?;
        if update_config_options_value(opts, config_id, next_val) {
            Some(opts.clone())
        } else {
            None
        }
    }

    pub(crate) fn get(&self, sid: &str) -> Option<Vec<Value>> {
        self.configs.get(sid).cloned()
    }

    pub(crate) fn clear(&mut self) {
        self.configs.clear();
        self.order.clear();
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PendingConfigChange {
    pub req_id: Value,
    pub session_id: String,
    pub config_id: String,
    pub value: String,
    pub fallback_sent: bool,
    pub is_fast_model_rpc: bool,
}

/// Resolves an outbound response to a tracked `session/set_config_option` (or translated vendor
/// RPC), returning `(retry_stdin_line, optional_rewritten_stdout_line)`.
pub(crate) fn resolve_set_config_response(
    pending_reqs: &mut Vec<PendingConfigChange>,
    pos: usize,
    configs: &mut SessionConfigCache,
    fast_model: &mut FastModelTracker,
    default_cwd: Option<&str>,
    line: String,
    value: &mut Value,
) -> (Option<String>, String) {
    let is_method_not_found = value
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_i64)
        == Some(-32601);

    if is_method_not_found && !pending_reqs[pos].fallback_sent {
        let pending = &mut pending_reqs[pos];
        if let Some(req_line) = build_legacy_config_fallback(
            &pending.req_id,
            &pending.session_id,
            &pending.config_id,
            &pending.value,
        ) {
            pending.fallback_sent = true;
            return (Some(req_line), line);
        }
    }

    let pending = pending_reqs.remove(pos);
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return (None, line);
    }

    if let Some(opts) = value
        .get_mut("result")
        .and_then(|r| r.get_mut("configOptions"))
        .and_then(Value::as_array_mut)
    {
        let injected = fast_model.sync_and_inject(&pending.session_id, opts, default_cwd);
        configs.store(&pending.session_id, opts.clone());
        if injected && let Ok(rewritten) = serde_json::to_string(value) {
            return (None, rewritten);
        }
        return (None, line);
    }

    if pending.is_fast_model_rpc {
        fast_model.record_override(&pending.value);
        if let Some(obj) = value.as_object_mut() {
            let result = if let Some(updated) =
                configs.apply_value(&pending.session_id, &pending.config_id, &pending.value)
            {
                json!({ "configOptions": updated })
            } else {
                json!({})
            };
            obj.insert("result".to_owned(), result);
            if let Ok(rewritten) = serde_json::to_string(value) {
                return (None, rewritten);
            }
        }
        return (None, line);
    }

    if let Some(updated_opts) =
        configs.apply_value(&pending.session_id, &pending.config_id, &pending.value)
        && let Some(res_obj) = value.get_mut("result").and_then(Value::as_object_mut)
    {
        res_obj.insert("configOptions".to_owned(), Value::Array(updated_opts));
        if let Ok(rewritten) = serde_json::to_string(value) {
            return (None, rewritten);
        }
    }
    (None, line)
}

pub(crate) fn track_inbound_rpc(
    guard: &mut crate::agent_canonical::CanonicalState,
    method: &str,
    value: &Value,
    resolved_cwd: Option<String>,
    line: &str,
    steer_ctx: &mut Option<(u64, crate::agent_turn_coord::SteerTransitionGuard)>,
    notify_prompt_on_reset: bool,
) -> Option<crate::agent_stream_state::CancelledAsyncSteer> {
    const MAX_PENDING_CONFIG_REQS: usize = 32;
    const MAX_PENDING_STEERS: usize = 16;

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
                let negotiated = crate::agent_dialect::negotiate_canonical_version(
                    &crate::agent_dialect::extract_client_canonical_versions(line),
                );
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
                let stale = guard
                    .async_steers
                    .remove(&sid)
                    .map(crate::agent_stream_state::CancelledAsyncSteer::superseded);
                push_bounded(
                    &mut guard.pending_prompt_ids,
                    (req_id, sid, notify_prompt_on_reset),
                    MAX_PENDING_CONFIG_REQS,
                );
                return stale;
            }
        }
        "session/cancel" => {
            if let Some(sid) = extract_sid() {
                return guard
                    .async_steers
                    .remove(&sid)
                    .map(crate::agent_stream_state::CancelledAsyncSteer::cancelled);
            }
        }
        "session/close" => {
            if let Some(sid) = extract_sid() {
                guard.ctx_binding.revoke_for_session(&sid);
                return guard
                    .async_steers
                    .remove(&sid)
                    .map(crate::agent_stream_state::CancelledAsyncSteer::cancelled);
            }
        }
        "authenticate" | "_session/steering" | "session/set_config_option" => {
            return crate::agent_canonical::track_inbound_aux_rpc(
                guard,
                method,
                id,
                value,
                line,
                steer_ctx,
                MAX_PENDING_CONFIG_REQS,
                MAX_PENDING_STEERS,
            );
        }
        _ => {}
    }
    None
}

pub(crate) fn push_bounded<T>(vec: &mut Vec<T>, item: T, max: usize) {
    let _ = push_bounded_returning(vec, item, max);
}

pub(crate) fn push_bounded_returning<T>(vec: &mut Vec<T>, item: T, max: usize) -> Option<T> {
    let evicted = (vec.len() >= max).then(|| vec.remove(0));
    vec.push(item);
    evicted
}
