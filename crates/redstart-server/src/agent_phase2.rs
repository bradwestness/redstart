use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Map, Value, json};

const MAX_PENDING_PHASE2: usize = 32;
const MAX_CACHED_SYSTEM_PROMPTS: usize = 64;
const MAX_CACHED_COMMANDS: usize = 200;
const MAX_SYSTEM_PROMPT_CHARS: usize = 16_384;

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
    first_prompt_order: VecDeque<String>,
    pending_compact_reqs: Vec<(Value, String)>,
    native_compacted_sessions: HashSet<String>,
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
        if commands.is_empty() {
            return;
        }
        self.cached_commands = commands
            .iter()
            .take(MAX_CACHED_COMMANDS)
            .filter_map(|c| {
                let name: String = c
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?
                    .chars()
                    .take(128)
                    .collect();
                let desc: String = c
                    .get("description")
                    .and_then(Value::as_str)
                    .map_or("", str::trim)
                    .chars()
                    .take(256)
                    .collect();
                Some(json!({ "name": name, "description": desc }))
            })
            .collect();
    }

    pub(crate) fn observe_native_compaction(&mut self, sid: &str) {
        if self.pending_compact_reqs.iter().any(|(_, s)| s == sid) {
            self.native_compacted_sessions.insert(sid.to_owned());
        }
    }

    #[must_use]
    pub(crate) fn cached_commands(&self) -> Vec<Value> {
        self.cached_commands.clone()
    }

    /// Rewrites inbound `session/new` (`systemPromptAppend`), `session/compact` (`/compact`
    /// fallback), and first-turn `session/prompt` (for `PromptFallback` agents).
    ///
    /// Parses `method` once whenever any trigger substring matches so a prompt whose body mentions
    /// `"session/compact"` never bypasses `apply_first_prompt_prefix`.
    #[must_use]
    pub(crate) fn rewrite_inbound_line(&mut self, line: String) -> String {
        let maybe_compact = line.contains("\"session/compact\"");
        let maybe_new = line.contains("\"session/new\"") && line.contains("\"systemPromptAppend\"");
        let maybe_prompt =
            !self.pending_first_prompt_by_session.is_empty() && line.contains("\"session/prompt\"");
        if !maybe_compact && !maybe_new && !maybe_prompt {
            return line;
        }
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            return line;
        };
        match val.get("method").and_then(Value::as_str) {
            Some("session/compact") => self.rewrite_compact_request(line, val),
            Some("session/new") if maybe_new => self.rewrite_new_session_system_prompt(line, val),
            Some("session/prompt") if maybe_prompt => self.apply_first_prompt_prefix(line, val),
            _ => line,
        }
    }

    /// Attaches a fallback `systemPromptAppend` recorded on `session/new` to the newly created `sid`.
    pub(crate) fn bind_new_session_id(&mut self, req_id: &Value, sid: &str) {
        if let Some(pos) = self
            .pending_new_prompts
            .iter()
            .position(|(id, _)| id == req_id)
        {
            let (_, prompt) = self.pending_new_prompts.remove(pos);
            if !self.pending_first_prompt_by_session.contains_key(sid) {
                while self.pending_first_prompt_by_session.len() >= MAX_CACHED_SYSTEM_PROMPTS {
                    if let Some(evicted) = self.first_prompt_order.pop_front() {
                        self.pending_first_prompt_by_session.remove(&evicted);
                    } else {
                        break;
                    }
                }
                self.first_prompt_order.push_back(sid.to_owned());
            }
            self.pending_first_prompt_by_session
                .insert(sid.to_owned(), prompt);
        }
    }

    /// Discards any pending `systemPromptAppend` when `session/new` fails so `req_id` reuse
    /// cannot apply a stale system prompt to a later session.
    pub(crate) fn discard_pending_new_prompt(&mut self, req_id: &Value) {
        self.pending_new_prompts.retain(|(id, _)| id != req_id);
    }

    /// Consumes a pending fallback `systemPromptAppend` once a `session/prompt` succeeds.
    pub(crate) fn mark_session_prompted(&mut self, sid: &str) {
        if self.pending_first_prompt_by_session.remove(sid).is_some() {
            self.first_prompt_order.retain(|s| s != sid);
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
        let saw_native = self.native_compacted_sessions.remove(&sid);
        if value.get("error").is_some_and(|e| !e.is_null()) || saw_native {
            return None;
        }
        let stop_reason = value
            .get("result")
            .and_then(|r| r.get("stopReason"))
            .and_then(Value::as_str);
        if stop_reason.is_some_and(|r| {
            r.eq_ignore_ascii_case("cancelled")
                || r.eq_ignore_ascii_case("canceled")
                || r.eq_ignore_ascii_case("refusal")
        }) {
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
        self.first_prompt_order.clear();
        self.pending_compact_reqs.clear();
        self.native_compacted_sessions.clear();
    }

    fn rewrite_compact_request(&mut self, line: String, mut val: Value) -> String {
        let Some(req_id) = val
            .get("id")
            .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
            .cloned()
        else {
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

    fn rewrite_new_session_system_prompt(&mut self, line: String, mut val: Value) -> String {
        let req_id = val
            .get("id")
            .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
            .cloned();
        let Some(prompt_text): Option<String> = val
            .get("params")
            .and_then(|p| p.get("_meta"))
            .and_then(|m| m.get("redstart"))
            .and_then(|r| r.get("systemPromptAppend"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(MAX_SYSTEM_PROMPT_CHARS).collect())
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

    fn apply_first_prompt_prefix(&mut self, line: String, mut val: Value) -> String {
        let Some(sid) = val
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return line;
        };
        let is_host_retryable = val
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|s| s.starts_with("rs-prompt-") || s.starts_with("qprompt-"));
        let prefix = if is_host_retryable {
            self.pending_first_prompt_by_session.get(&sid).cloned()
        } else {
            let p = self.pending_first_prompt_by_session.remove(&sid);
            if p.is_some() {
                self.first_prompt_order.retain(|s| s != &sid);
            }
            p
        };
        let Some(prefix) = prefix else {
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
                if !prev.starts_with(&instruction) {
                    first_text.insert(
                        "text".to_owned(),
                        Value::String(format!("{instruction}{prev}")),
                    );
                }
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
