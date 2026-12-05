use std::collections::HashMap;

use serde_json::{Map, Value, json};

const MAX_PENDING_PHASE2: usize = 32;
const MAX_CACHED_SYSTEM_PROMPTS: usize = 64;

/// How the upstream ACP agent accepts client-provided system prompt appends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SystemPromptMode {
    Native,
    AntigravityAppend,
    #[default]
    PromptFallback,
}

/// Host-side Phase 2 extension state (`session_compact`, `system_prompt`, `inline_commands`).
#[derive(Default)]
pub(crate) struct Phase2State {
    pub supports_native_compact: bool,
    pub system_prompt_mode: SystemPromptMode,
    pub cached_commands: Vec<Value>,
    pending_new_prompts: Vec<(Value, String)>,
    pending_first_prompt_by_session: HashMap<String, String>,
    pending_compact_reqs: Vec<(Value, String)>,
}

impl Phase2State {
    pub(crate) fn observe_init_result(&mut self, result: &Value) {
        let caps = result.get("agentCapabilities");
        let is_v2 = result
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .is_some_and(|v| v >= 2);
        let has_compact_cap = caps
            .and_then(|c| c.get("sessionCapabilities"))
            .and_then(|sc| sc.get("compact"))
            .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
        self.supports_native_compact = is_v2 || has_compact_cap;

        let has_native_sp = caps
            .and_then(|c| {
                c.get("systemPrompt").or_else(|| {
                    c.get("sessionCapabilities")
                        .and_then(|sc| sc.get("systemPrompt"))
                })
            })
            .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
        let has_agy_append = caps
            .and_then(|c| c.get("_meta"))
            .and_then(|m| m.get("antigravity"))
            .and_then(|a| a.get("systemPrompt"))
            .and_then(|sp| sp.get("append"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.system_prompt_mode = if has_native_sp {
            SystemPromptMode::Native
        } else if has_agy_append {
            SystemPromptMode::AntigravityAppend
        } else {
            SystemPromptMode::PromptFallback
        };
    }

    pub(crate) fn observe_available_commands(&mut self, commands: &[Value]) {
        if !commands.is_empty() {
            self.cached_commands = commands.to_vec();
        }
    }

    #[must_use]
    pub(crate) fn cached_commands(&self) -> Vec<Value> {
        self.cached_commands.clone()
    }

    /// Rewrites inbound `session/new` (`systemPromptAppend`), `session/compact` (`/compact`
    /// fallback), and first-turn `session/prompt` (for `PromptFallback` agents).
    #[must_use]
    pub(crate) fn rewrite_inbound_line(&mut self, line: String) -> String {
        if line.contains("\"session/compact\"") {
            return self.rewrite_compact_request(line);
        }
        if line.contains("\"session/new\"") && line.contains("\"systemPromptAppend\"") {
            return self.rewrite_new_session_system_prompt(line);
        }
        if !self.pending_first_prompt_by_session.is_empty() && line.contains("\"session/prompt\"") {
            return self.apply_first_prompt_prefix(line);
        }
        line
    }

    /// Attaches a fallback `systemPromptAppend` recorded on `session/new` to the newly created `sid`.
    pub(crate) fn bind_new_session_id(&mut self, req_id: &Value, sid: &str) {
        if let Some(pos) = self
            .pending_new_prompts
            .iter()
            .position(|(id, _)| id == req_id)
        {
            let (_, prompt) = self.pending_new_prompts.remove(pos);
            if self.pending_first_prompt_by_session.len() >= MAX_CACHED_SYSTEM_PROMPTS {
                self.pending_first_prompt_by_session.clear();
            }
            self.pending_first_prompt_by_session
                .insert(sid.to_owned(), prompt);
        }
    }

    /// Augments `session/new`, `session/load`, or `session/resume` responses with inline
    /// `availableCommands` and (when `mark_replay_complete`) `_meta.redstart.replayComplete = true`.
    #[must_use]
    pub(crate) fn augment_session_response(
        &self,
        value: &mut Value,
        mark_replay_complete: bool,
    ) -> bool {
        let Some(res) = value.get_mut("result").and_then(Value::as_object_mut) else {
            return false;
        };
        let mut modified = false;
        let has_cmds = res
            .get("availableCommands")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if !has_cmds && !self.cached_commands.is_empty() {
            res.insert(
                "availableCommands".to_owned(),
                Value::Array(self.cached_commands.clone()),
            );
            modified = true;
        }
        if mark_replay_complete {
            let meta = res
                .entry("_meta".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !meta.is_object() {
                *meta = Value::Object(Map::new());
            }
            if let Some(meta_obj) = meta.as_object_mut() {
                let rs = meta_obj
                    .entry("redstart".to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !rs.is_object() {
                    *rs = Value::Object(Map::new());
                }
                if let Some(rs_obj) = rs.as_object_mut() {
                    rs_obj.insert("replayComplete".to_owned(), Value::Bool(true));
                    modified = true;
                }
            }
        }
        modified
    }

    /// Checks whether a completed response corresponds to a `session/compact` request and, if so,
    /// returns the canonical `_redstart_compaction_update` notification frame to emit.
    #[must_use]
    pub(crate) fn take_completed_compact_notification(
        &mut self,
        resp_id: &Value,
        value: &Value,
    ) -> Option<String> {
        let pos = self
            .pending_compact_reqs
            .iter()
            .position(|(id, _)| id == resp_id)?;
        let (_, sid) = self.pending_compact_reqs.remove(pos);
        if value.get("error").is_some_and(|e| !e.is_null()) {
            return None;
        }
        let freed = value.get("result").and_then(|r| {
            r.get("freedTokens")
                .or_else(|| r.get("tokensFreed"))
                .and_then(Value::as_u64)
        });
        Some(build_compaction_update_frame(
            &sid,
            "Context compacted",
            freed,
        ))
    }

    pub(crate) fn reset(&mut self) {
        self.supports_native_compact = false;
        self.system_prompt_mode = SystemPromptMode::PromptFallback;
        self.cached_commands.clear();
        self.pending_new_prompts.clear();
        self.pending_first_prompt_by_session.clear();
        self.pending_compact_reqs.clear();
    }

    fn rewrite_compact_request(&mut self, line: String) -> String {
        let Ok(mut val) = serde_json::from_str::<Value>(&line) else {
            return line;
        };
        if val.get("method").and_then(Value::as_str) != Some("session/compact") {
            return line;
        }
        let Some(req_id) = val.get("id").filter(|v| !v.is_null()).cloned() else {
            return line;
        };
        let Some(sid) = val
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            return line;
        };
        if self.pending_compact_reqs.len() >= MAX_PENDING_PHASE2 {
            self.pending_compact_reqs.remove(0);
        }
        self.pending_compact_reqs.push((req_id, sid.clone()));
        if self.supports_native_compact {
            return line;
        }
        if let Some(obj) = val.as_object_mut() {
            obj.insert(
                "method".to_owned(),
                Value::String("session/prompt".to_owned()),
            );
            obj.insert(
                "params".to_owned(),
                json!({
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": "/compact" }]
                }),
            );
            if let Ok(rewritten) = serde_json::to_string(&val) {
                return rewritten;
            }
        }
        line
    }

    fn rewrite_new_session_system_prompt(&mut self, line: String) -> String {
        let Ok(mut val) = serde_json::from_str::<Value>(&line) else {
            return line;
        };
        if val.get("method").and_then(Value::as_str) != Some("session/new") {
            return line;
        }
        let req_id = val.get("id").filter(|v| !v.is_null()).cloned();
        let Some(prompt_text) = val
            .get("params")
            .and_then(|p| p.get("_meta"))
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("systemPromptAppend"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            return line;
        };
        match self.system_prompt_mode {
            SystemPromptMode::Native => {
                if let Some(params) = val.get_mut("params").and_then(Value::as_object_mut) {
                    params.insert(
                        "systemPrompt".to_owned(),
                        json!({ "mode": "append", "content": prompt_text }),
                    );
                    if let Ok(rewritten) = serde_json::to_string(&val) {
                        return rewritten;
                    }
                }
            }
            SystemPromptMode::AntigravityAppend => {
                if let Some(params) = val.get_mut("params").and_then(Value::as_object_mut) {
                    let meta = params
                        .entry("_meta".to_owned())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(meta_obj) = meta.as_object_mut() {
                        meta_obj.insert(
                            "antigravity".to_owned(),
                            json!({ "systemPrompt": { "append": prompt_text } }),
                        );
                    }
                    if let Ok(rewritten) = serde_json::to_string(&val) {
                        return rewritten;
                    }
                }
            }
            SystemPromptMode::PromptFallback => {
                if let Some(id) = req_id {
                    if self.pending_new_prompts.len() >= MAX_PENDING_PHASE2 {
                        self.pending_new_prompts.remove(0);
                    }
                    self.pending_new_prompts.push((id, prompt_text));
                }
            }
        }
        line
    }

    fn apply_first_prompt_prefix(&mut self, line: String) -> String {
        let Ok(mut val) = serde_json::from_str::<Value>(&line) else {
            return line;
        };
        if val.get("method").and_then(Value::as_str) != Some("session/prompt") {
            return line;
        }
        let Some(sid) = val
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return line;
        };
        let Some(prefix) = self.pending_first_prompt_by_session.remove(&sid) else {
            return line;
        };
        if let Some(blocks) = val
            .get_mut("params")
            .and_then(|p| p.get_mut("prompt"))
            .and_then(Value::as_array_mut)
        {
            let instruction = format!("[System instruction: {prefix}]\n\n");
            if let Some(first_text) = blocks
                .iter_mut()
                .find(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .and_then(Value::as_object_mut)
            {
                let prev = first_text.get("text").and_then(Value::as_str).unwrap_or("");
                first_text.insert(
                    "text".to_owned(),
                    Value::String(format!("{instruction}{prev}")),
                );
            } else {
                blocks.insert(0, json!({ "type": "text", "text": instruction }));
            }
            if let Ok(rewritten) = serde_json::to_string(&val) {
                return rewritten;
            }
        }
        line
    }
}

/// Builds a canonical ACP `session/update` compaction divider frame under `_redstart_compaction_update`.
#[must_use]
pub(crate) fn build_compaction_update_frame(
    session_id: &str,
    summary: &str,
    freed_tokens: Option<u64>,
) -> String {
    let mut update = json!({
        "sessionUpdate": "_redstart_compaction_update",
        "summary": summary,
        "_meta": {
            "redstart": {
                "extension": "session_compact"
            }
        }
    });
    if let Some(freed) = freed_tokens
        && let Some(obj) = update.as_object_mut()
    {
        obj.insert("freedTokens".to_owned(), Value::from(freed));
    }
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": session_id,
            "update": update
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_compact_and_system_prompt_across_modes() {
        let mut st = Phase2State::default();
        st.observe_init_result(&json!({
            "protocolVersion": 1,
            "agentCapabilities": { "_meta": { "antigravity": { "systemPrompt": { "append": true } } } }
        }));
        assert_eq!(st.system_prompt_mode, SystemPromptMode::AntigravityAppend);
        assert!(!st.supports_native_compact);

        let new_req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "session/new",
            "params": { "cwd": "/repo", "_meta": { "redstart": { "systemPromptAppend": "Be concise." } } }
        })
        .to_string();
        let rewritten_new: Value =
            serde_json::from_str(&st.rewrite_inbound_line(new_req)).expect("json");
        assert_eq!(
            rewritten_new["params"]["_meta"]["antigravity"]["systemPrompt"]["append"],
            "Be concise."
        );

        let compact_req = json!({
            "jsonrpc": "2.0", "id": 2, "method": "session/compact",
            "params": { "sessionId": "s-1" }
        })
        .to_string();
        let rewritten_compact: Value =
            serde_json::from_str(&st.rewrite_inbound_line(compact_req)).expect("json");
        assert_eq!(rewritten_compact["method"], "session/prompt");
        assert_eq!(rewritten_compact["params"]["prompt"][0]["text"], "/compact");

        let notif = st
            .take_completed_compact_notification(
                &json!(2),
                &json!({"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}}),
            )
            .expect("compaction notif");
        assert!(notif.contains("_redstart_compaction_update"));
    }

    #[test]
    fn injects_inline_commands_and_replay_complete() {
        let mut st = Phase2State::default();
        st.observe_available_commands(&[json!({"name": "compact", "description": "Compact"})]);
        let mut load_resp = json!({ "jsonrpc": "2.0", "id": 3, "result": {} });
        assert!(st.augment_session_response(&mut load_resp, true));
        assert_eq!(
            load_resp["result"]["availableCommands"][0]["name"],
            "compact"
        );
        assert_eq!(
            load_resp["result"]["_meta"]["redstart"]["replayComplete"],
            true
        );
    }

    #[test]
    fn canonical_tracker_handles_config_fallback_and_mode_updates() {
        use crate::agent_canonical::{CanonicalSessionTracker, CanonicalStdoutAction};
        let tracker = CanonicalSessionTracker::new("gemini", None);
        tracker.observe_stdin_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"session/new","params":{"cwd":"/tmp"}}"#,
        );
        tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":1,"result":{"sessionId":"g-1","configOptions":[{"id":"mode","name":"Mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]}]}}"#.to_owned(),
        );
        tracker.observe_stdin_line(r#"{"jsonrpc":"2.0","id":2,"method":"session/set_config_option","params":{"sessionId":"g-1","configId":"mode","value":"plan"}}"#);
        let CanonicalStdoutAction::RetryStdin(fb_req) = tracker.process_stdout_line(
            r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"Method not found"}}"#
                .to_owned(),
        ) else {
            panic!("expected RetryStdin");
        };
        let fb_val: Value = serde_json::from_str(&fb_req).expect("json");
        assert_eq!(
            (&fb_val["method"], &fb_val["params"]["modeId"]),
            (&json!("session/set_mode"), &json!("plan"))
        );
        let CanonicalStdoutAction::Forward(out) =
            tracker.process_stdout_line(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#.to_owned())
        else {
            panic!("expected Forward");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&out).expect("json")["result"]["configOptions"][0]["currentValue"],
            "plan"
        );
        let mode_notif = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"g-1","update":{"sessionUpdate":"current_mode_update","currentModeId":"default"}}}"#.to_owned();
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
