use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tracing::debug;

use crate::agent_dialect::{
    CANONICAL_ACP_V1, extract_client_canonical_versions, negotiate_canonical_version,
    resolve_abs_cwd, stamp_canonical_init_meta,
};
use crate::agent_dialect_config::{SessionConfigCache, build_legacy_config_fallback};

const MAX_KNOWN_CWDS: usize = 8;
const MAX_PENDING_CONFIG_REQS: usize = 32;

/// Action produced by [`CanonicalSessionTracker::process_stdout_line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CanonicalStdoutAction {
    Forward(String),
    RetryStdin(String),
}

#[derive(Debug, Clone)]
struct PendingConfigChange {
    req_id: Value,
    session_id: String,
    config_id: String,
    value: String,
    fallback_sent: bool,
}

#[derive(Default)]
struct CanonicalState {
    default_cwd: Option<String>,
    known_cwds: VecDeque<String>,
    is_per_cwd_lister: bool,
    negotiated_version: u32,
    pending_init_ids: Vec<(Value, u32)>,
    pending_new_ids: Vec<Value>,
    pending_load_ids: Vec<(Value, String)>,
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

        if let Some(raw_cwd) = value
            .get("params")
            .and_then(|p| p.get("cwd"))
            .and_then(Value::as_str)
            .and_then(resolve_abs_cwd)
        {
            record_known_cwd(&mut guard.known_cwds, raw_cwd);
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
                    push_bounded(&mut guard.pending_new_ids, req_id, MAX_PENDING_CONFIG_REQS);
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
                        (req_id, sid.to_owned()),
                        MAX_PENDING_CONFIG_REQS,
                    );
                }
            }
            "session/set_config_option" => {
                if let Some(req_id) = id
                    && let Some(params) = value.get("params")
                    && let Some(sid) = params.get("sessionId").and_then(Value::as_str)
                    && let Some(cid) = params.get("configId").and_then(Value::as_str)
                    && let Some(val) = params.get("value").and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| v.as_bool().map(|b| b.to_string()))
                    })
                {
                    push_bounded(
                        &mut guard.pending_config_reqs,
                        PendingConfigChange {
                            req_id,
                            session_id: sid.to_owned(),
                            config_id: cid.to_owned(),
                            value: val,
                            fallback_sent: false,
                        },
                        MAX_PENDING_CONFIG_REQS,
                    );
                }
            }
            _ => {}
        }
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
            if let Some(result) = value.get_mut("result") {
                if result
                    .get("agentInfo")
                    .and_then(|a| a.get("name"))
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.to_ascii_lowercase().contains("qwen"))
                {
                    guard.is_per_cwd_lister = true;
                }
                stamp_canonical_init_meta(result, negotiated);
                if let Ok(rewritten) = serde_json::to_string(&value) {
                    return CanonicalStdoutAction::Forward(rewritten);
                }
            }
            return CanonicalStdoutAction::Forward(line);
        }

        if let Some(pos) = guard.pending_new_ids.iter().position(|p| p == &resp_id) {
            guard.pending_new_ids.remove(pos);
            if let Some(result) = value.get("result")
                && let Some(sid) = result.get("sessionId").and_then(Value::as_str)
                && let Some(opts) = result.get("configOptions").and_then(Value::as_array)
            {
                guard.configs.store(sid, opts.clone());
            }
            return CanonicalStdoutAction::Forward(line);
        }

        if let Some(pos) = guard
            .pending_load_ids
            .iter()
            .position(|(p, _)| p == &resp_id)
        {
            let (_, sid) = guard.pending_load_ids.remove(pos);
            if let Some(opts) = value
                .get("result")
                .and_then(|r| r.get("configOptions"))
                .and_then(Value::as_array)
            {
                guard.configs.store(&sid, opts.clone());
            }
            return CanonicalStdoutAction::Forward(line);
        }

        if let Some(pos) = guard
            .pending_config_reqs
            .iter()
            .position(|p| p.req_id == resp_id)
        {
            return handle_set_config_response(&mut guard, pos, line, &mut value);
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
            .unwrap_or("");
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match kind {
            "config_option_update" => {
                if let Some(opts) = value
                    .get("params")
                    .and_then(|p| p.get("update"))
                    .and_then(|u| u.get("configOptions"))
                    .and_then(Value::as_array)
                {
                    guard.configs.store(&sid, opts.clone());
                }
            }
            "current_mode_update" => {
                let mode_id = value
                    .get("params")
                    .and_then(|p| p.get("update"))
                    .and_then(|u| u.get("currentModeId").or_else(|| u.get("modeId")))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(next_mode) = mode_id
                    && let Some(updated_opts) = guard.configs.apply_value(&sid, "mode", next_mode)
                {
                    let translated = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": sid,
                            "update": {
                                "sessionUpdate": "config_option_update",
                                "configOptions": updated_opts
                            }
                        }
                    });
                    if let Ok(rewritten) = serde_json::to_string(&translated) {
                        return CanonicalStdoutAction::Forward(rewritten);
                    }
                }
            }
            _ => {}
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

    #[must_use]
    pub(crate) fn default_cwd(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .default_cwd
            .clone()
    }

    #[must_use]
    pub(crate) fn cached_config_options(&self, sid: &str) -> Option<Vec<Value>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .configs
            .get(sid)
    }

    pub(crate) fn reset(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.pending_init_ids.clear();
        guard.pending_new_ids.clear();
        guard.pending_load_ids.clear();
        guard.pending_config_reqs.clear();
        guard.configs.clear();
    }
}

fn handle_set_config_response(
    guard: &mut CanonicalState,
    pos: usize,
    line: String,
    value: &mut Value,
) -> CanonicalStdoutAction {
    let is_method_not_found = value
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_i64)
        == Some(-32601);

    if is_method_not_found && !guard.pending_config_reqs[pos].fallback_sent {
        let pending = &mut guard.pending_config_reqs[pos];
        if let Some(req_line) = build_legacy_config_fallback(
            &pending.req_id,
            &pending.session_id,
            &pending.config_id,
            &pending.value,
        ) {
            pending.fallback_sent = true;
            debug!(
                config_id = %pending.config_id,
                "Translating -32601 set_config_option into legacy fallback RPC on host"
            );
            return CanonicalStdoutAction::RetryStdin(req_line);
        }
    }

    let pending = guard.pending_config_reqs.remove(pos);
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return CanonicalStdoutAction::Forward(line);
    }

    if let Some(opts) = value
        .get("result")
        .and_then(|r| r.get("configOptions"))
        .and_then(Value::as_array)
    {
        guard.configs.store(&pending.session_id, opts.clone());
        return CanonicalStdoutAction::Forward(line);
    }

    if let Some(updated_opts) =
        guard
            .configs
            .apply_value(&pending.session_id, &pending.config_id, &pending.value)
        && let Some(res_obj) = value.get_mut("result").and_then(Value::as_object_mut)
    {
        res_obj.insert("configOptions".to_owned(), Value::Array(updated_opts));
        if let Ok(rewritten) = serde_json::to_string(value) {
            return CanonicalStdoutAction::Forward(rewritten);
        }
    }
    CanonicalStdoutAction::Forward(line)
}

fn push_bounded<T>(vec: &mut Vec<T>, item: T, max: usize) {
    if vec.len() >= max {
        vec.remove(0);
    }
    vec.push(item);
}

fn record_known_cwd(known: &mut VecDeque<String>, cwd: String) {
    if let Some(pos) = known.iter().position(|c| c == &cwd) {
        known.remove(pos);
    }
    known.push_front(cwd);
    while known.len() > MAX_KNOWN_CWDS {
        known.pop_back();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_set_config_option_fallback_and_synthesizes_config_options() {
        let tracker = CanonicalSessionTracker::new("gemini", None);
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/new","params":{"cwd":"/tmp"}}"#,
        );
        tracker.process_stdout_line(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "sessionId": "g-1",
                    "configOptions": [
                        {"id": "mode", "name": "Mode", "category": "mode", "currentValue": "default", "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]}
                    ]
                }
            })
            .to_string(),
        );

        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"session/set_config_option","params":{"sessionId":"g-1","configId":"mode","value":"plan"}}"#,
        );
        // Agent replies -32601 -> host retries with session/set_mode using same id 2.
        let retry = tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"Method not found"}}"#
                .to_owned(),
        );
        let CanonicalStdoutAction::RetryStdin(fb_req) = retry else {
            panic!("expected RetryStdin");
        };
        let fb_val: Value = serde_json::from_str(&fb_req).expect("json");
        assert_eq!(fb_val["method"], "session/set_mode");
        assert_eq!(fb_val["params"]["modeId"], "plan");

        // Agent replies {} -> host injects updated configOptions for clients!
        let done =
            tracker.process_stdout_line(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#.to_owned());
        let CanonicalStdoutAction::Forward(out) = done else {
            panic!("expected Forward");
        };
        let out_v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(out_v["result"]["configOptions"][0]["currentValue"], "plan");

        // current_mode_update translates into canonical config_option_update!
        let mode_notif = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "g-1", "update": {"sessionUpdate": "current_mode_update", "currentModeId": "default"}}
        })
        .to_string();
        let CanonicalStdoutAction::Forward(translated) = tracker.process_stdout_line(mode_notif)
        else {
            panic!("expected Forward");
        };
        let tv: Value = serde_json::from_str(&translated).expect("json");
        assert_eq!(
            tv["params"]["update"]["sessionUpdate"],
            "config_option_update"
        );
        assert_eq!(
            tv["params"]["update"]["configOptions"][0]["currentValue"],
            "default"
        );
    }
}
