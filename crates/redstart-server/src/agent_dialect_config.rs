use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Map, Value, json};

use crate::agent_fast_model::{
    FAST_MODEL_CONFIG_ID, FastModelBackend, decode_fast_model_value, has_fast_model_option,
    inject_fast_model_option,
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
    let req_id = val.get("id").filter(|v| !v.is_null())?.clone();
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
    session_cwds: HashMap<String, String>,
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
            self.session_cwds.insert(sid.to_owned(), c);
        }
    }

    pub(crate) fn record_override(&mut self, raw_value: &str) {
        self.override_val = Some(decode_fast_model_value(raw_value).to_owned());
    }

    pub(crate) fn sync_and_inject(
        &mut self,
        sid: &str,
        opts: &mut Vec<Value>,
        default_cwd: Option<&str>,
    ) -> bool {
        if has_fast_model_option(opts) {
            self.native_sessions.insert(sid.to_owned());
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
        let cwd = self
            .session_cwds
            .get(&req.session_id)
            .map(String::as_str)
            .or(default_cwd);
        if let Some(rpc_line) = self
            .backend
            .build_rpc_mutation(&req.req_id, &req.value, cwd)
        {
            if pending_reqs.len() >= max_pending {
                pending_reqs.remove(0);
            }
            pending_reqs.push(PendingConfigChange {
                req_id: req.req_id,
                session_id: req.session_id,
                config_id: req.config_id,
                value: req.value,
                fallback_sent: true,
                is_fast_model_rpc: true,
            });
            return InboundConfigAction::RewriteToAgent(rpc_line);
        }
        match self.backend.apply_local_config_mutation(&req.value) {
            Ok(true) => {
                self.record_override(&req.value);
                let updated = configs.apply_value(&req.session_id, &req.config_id, &req.value).unwrap_or_default();
                InboundConfigAction::DirectReply(json!({"jsonrpc": "2.0", "id": req.req_id, "result": {"configOptions": updated}}).to_string())
            }
            Ok(false) => InboundConfigAction::PassThrough(line),
            Err(msg) => InboundConfigAction::DirectReply(json!({"jsonrpc": "2.0", "id": req.req_id, "error": {"code": -32000, "message": msg}}).to_string()),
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
        let updated = configs
            .apply_value(&pending.session_id, &pending.config_id, &pending.value)
            .unwrap_or_default();
        if let Some(obj) = value.as_object_mut() {
            obj.insert("result".to_owned(), json!({ "configOptions": updated }));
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

pub(crate) fn normalize_config_options_in_container(container: &mut Map<String, Value>) -> bool {
    if let Some(arr) = container
        .get("configOptions")
        .and_then(Value::as_array)
        .cloned()
    {
        let canonical = canonicalize_config_option_array(&arr);
        if canonical != arr {
            container.insert("configOptions".to_owned(), Value::Array(canonical));
            return true;
        }
        return false;
    }
    let synthesized = synthesize_legacy_config_options(container);
    if !synthesized.is_empty() {
        container.insert("configOptions".to_owned(), Value::Array(synthesized));
        return true;
    }
    false
}

fn is_config_option_available(item: &Value) -> bool {
    let Some(meta) = item.get("_meta").and_then(Value::as_object) else {
        return true;
    };
    !meta
        .values()
        .any(|v| v.get("available").and_then(Value::as_bool) == Some(false))
}

fn canonicalize_config_option_array(arr: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if !is_config_option_available(item) {
            continue;
        }
        let Some(mut obj) = item.as_object().cloned() else {
            continue;
        };
        if !obj.contains_key("id")
            && let Some(cid) = obj.get("configId").cloned()
        {
            obj.insert("id".to_owned(), cid);
        }
        if let Some(id_str) = obj.get("id").and_then(Value::as_str).map(str::to_owned)
            && matches!(
                id_str.as_str(),
                "fast_model" | "small_model" | "fastModel" | "utility_model"
            )
        {
            let needs_cat = obj
                .get("category")
                .and_then(Value::as_str)
                .is_none_or(|c| !c.starts_with('_'));
            if needs_cat {
                obj.insert(
                    "category".to_owned(),
                    Value::String(crate::agent_fast_model::FAST_MODEL_CATEGORY.to_owned()),
                );
            }
        }
        if let Some(b) = obj.get("currentValue").and_then(Value::as_bool) {
            obj.insert(
                "currentValue".to_owned(),
                Value::String(if b { "true" } else { "false" }.to_owned()),
            );
            let missing_opts = obj
                .get("options")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty);
            if missing_opts {
                obj.insert(
                    "options".to_owned(),
                    json!([
                        { "value": "false", "name": "Off" },
                        { "value": "true", "name": "On" }
                    ]),
                );
            }
        }
        out.push(Value::Object(obj));
    }
    out
}

fn synthesize_legacy_config_options(container: &Map<String, Value>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(modes) = container.get("modes").and_then(Value::as_object)
        && let Some(avail) = modes.get("availableModes").and_then(Value::as_array)
        && !avail.is_empty()
    {
        let current = modes
            .get("currentModeId")
            .and_then(Value::as_str)
            .or_else(|| avail[0].get("id").and_then(Value::as_str))
            .unwrap_or("");
        let options = map_legacy_choices(avail, "id", None);
        if !options.is_empty() {
            out.push(json!({
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": current,
                "options": options
            }));
        }
    }
    if let Some(models) = container.get("models").and_then(Value::as_object)
        && let Some(avail) = models.get("availableModels").and_then(Value::as_array)
        && !avail.is_empty()
    {
        let current = models
            .get("currentModelId")
            .and_then(Value::as_str)
            .or_else(|| avail[0].get("modelId").and_then(Value::as_str))
            .unwrap_or("");
        let options = map_legacy_choices(avail, "modelId", Some("id"));
        if !options.is_empty() {
            out.push(json!({
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": current,
                "options": options
            }));
        }
    }
    out
}

fn map_legacy_choices(avail: &[Value], primary_key: &str, alt_key: Option<&str>) -> Vec<Value> {
    avail
        .iter()
        .filter_map(|m| {
            let id = m
                .get(primary_key)
                .or_else(|| alt_key.and_then(|k| m.get(k)))
                .and_then(Value::as_str)?;
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            let mut o = json!({ "value": id, "name": name });
            if let Some(desc) = m.get("description").and_then(Value::as_str)
                && let Some(map) = o.as_object_mut()
            {
                map.insert("description".to_owned(), Value::String(desc.to_owned()));
            }
            Some(o)
        })
        .collect()
}

pub(crate) fn build_legacy_config_fallback(
    req_id: &Value,
    session_id: &str,
    config_id: &str,
    value: &str,
) -> Option<String> {
    let (method, field) = match config_id {
        "mode" => ("session/set_mode", "modeId"),
        "model" => ("session/set_model", "modelId"),
        _ => return None,
    };
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": method,
        "params": {
            "sessionId": session_id,
            field: value,
        }
    }))
    .ok()
}

pub(crate) fn update_config_options_value(
    opts: &mut [Value],
    config_id: &str,
    next_val: &str,
) -> bool {
    let mut changed = false;
    for opt in opts.iter_mut() {
        if let Some(obj) = opt.as_object_mut() {
            let matches = obj.get("id").and_then(Value::as_str) == Some(config_id)
                || (config_id == "mode"
                    && obj.get("category").and_then(Value::as_str) == Some("mode"));
            if matches {
                obj.insert(
                    "currentValue".to_owned(),
                    Value::String(next_val.to_owned()),
                );
                changed = true;
            }
        }
    }
    changed
}
