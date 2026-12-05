use std::collections::HashMap;

use redstart_protocol::{AuthCapabilities, is_auth_required_error, parse_auth_capabilities};
use serde_json::{Map, Value, json};

const MAX_TRACKED_SUBAGENTS: usize = 64;

#[derive(Debug, Clone)]
struct TrackedSubagent {
    session_id: String,
    subagent_id: String,
    role: String,
    agent_type: Option<String>,
    model: Option<String>,
    status: String,
    summary: Option<String>,
    tool_count: u32,
}

/// Host-side Phase 3 state (`subagents` + `auth_lifecycle`).
#[derive(Default)]
pub(crate) struct Phase3State {
    auth_caps: AuthCapabilities,
    subagents: HashMap<String, TrackedSubagent>,
}

impl Phase3State {
    /// Captures upstream `authMethods` & `agentCapabilities.auth.logout` from `initialize`
    /// and stamps canonical `result._meta.redstart.auth`.
    pub(crate) fn observe_and_stamp_init_auth(&mut self, init_result: &mut Value) {
        let synthetic = json!({ "result": init_result });
        self.auth_caps = parse_auth_capabilities(&synthetic);
        if !self.auth_caps.supports_logout && self.auth_caps.methods.is_empty() {
            return;
        }
        let methods_json: Vec<Value> = self
            .auth_caps
            .methods
            .iter()
            .map(|m| {
                let mut obj = Map::new();
                obj.insert("id".to_owned(), Value::String(m.id.clone()));
                obj.insert("name".to_owned(), Value::String(m.name.clone()));
                if let Some(ref desc) = m.description {
                    obj.insert("description".to_owned(), Value::String(desc.clone()));
                }
                if let Some(ref auth_type) = m.auth_type {
                    obj.insert("authType".to_owned(), Value::String(auth_type.clone()));
                }
                Value::Object(obj)
            })
            .collect();
        if let Some(rs_obj) = init_result
            .get_mut("_meta")
            .and_then(|m| m.get_mut("redstart"))
            .and_then(Value::as_object_mut)
        {
            rs_obj.insert(
                "auth".to_owned(),
                json!({
                    "supportsLogout": self.auth_caps.supports_logout,
                    "methods": methods_json,
                }),
            );
        }
    }

    /// Inspects an outbound `session/update` frame for either:
    /// - v1 subagent tool calls (`invoke_subagent`, `Agent`, `Task`, `subagent`) -> emits canonical `_redstart_subagent_update`
    /// - nested child tool calls (`_meta.parentToolUseId`) -> increments parent subagent's live step count
    /// - native ACP v2 `subagent_update` -> stamps `_meta.redstart.extension = "subagents"`
    #[must_use]
    pub(crate) fn observe_session_update(
        &mut self,
        sid: &str,
        kind: &str,
        value: &mut Value,
    ) -> Option<String> {
        if kind == "subagent_update" {
            if let Some(upd) = value
                .get_mut("params")
                .and_then(|p| p.get_mut("update"))
                .and_then(Value::as_object_mut)
            {
                let meta = upd
                    .entry("_meta".to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(m) = meta.as_object_mut() {
                    m.insert("redstart".to_owned(), json!({ "extension": "subagents" }));
                }
            }
            return None;
        }
        if kind != "tool_call" && kind != "tool_call_update" {
            return None;
        }
        let upd = value.get("params")?.get("update")?;
        let tool_call_id = upd.get("toolCallId").and_then(Value::as_str).unwrap_or("");
        if tool_call_id.is_empty() {
            return None;
        }

        // 1. Child tool call attributed to a tracked parent subagent (`_meta.parentToolUseId`).
        if let Some(parent_id) = upd
            .get("_meta")
            .and_then(|m| {
                m.get("parentToolUseId")
                    .or_else(|| m.get("parent_tool_use_id"))
            })
            .and_then(Value::as_str)
            && let Some(parent) = self.subagents.get_mut(parent_id)
        {
            if kind == "tool_call" {
                parent.tool_count = parent.tool_count.saturating_add(1);
                return Some(build_subagent_update_frame(parent));
            }
            return None;
        }

        // 2. Updates to an already-tracked subagent tool call.
        if let Some(existing) = self.subagents.get_mut(tool_call_id) {
            let mut changed = false;
            if let Some(raw_status) = upd.get("status").and_then(Value::as_str) {
                let norm = normalize_subagent_status(raw_status);
                if existing.status != norm {
                    existing.status = norm;
                    changed = true;
                }
            }
            if let Some(extra_summary) = extract_subagent_summary_from_update(upd)
                && existing.summary.as_deref() != Some(extra_summary.as_str())
            {
                existing.summary = Some(extra_summary);
                changed = true;
            }
            return changed.then(|| build_subagent_update_frame(existing));
        }

        // 3. Newly launched v1 vendor subagent tool call.
        self.track_new_v1_subagent(sid, tool_call_id, upd)
    }

    fn track_new_v1_subagent(
        &mut self,
        sid: &str,
        tool_call_id: &str,
        upd: &Value,
    ) -> Option<String> {
        let title = upd.get("title").and_then(Value::as_str).unwrap_or("");
        if !is_subagent_tool_title(title) {
            return None;
        }
        let raw_in = upd.get("rawInput").and_then(Value::as_object);
        let role = raw_in
            .and_then(|m| {
                m.get("Role")
                    .or_else(|| m.get("role"))
                    .or_else(|| m.get("description"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Subagent")
            .to_owned();
        let agent_type = raw_in
            .and_then(|m| {
                m.get("TypeName")
                    .or_else(|| m.get("typeName"))
                    .or_else(|| m.get("subagent_type"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let model = raw_in
            .and_then(|m| {
                m.get("Model")
                    .or_else(|| m.get("model"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let summary = raw_in
            .and_then(|m| {
                m.get("Prompt")
                    .or_else(|| m.get("prompt"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(280).collect::<String>());
        let status = normalize_subagent_status(
            upd.get("status")
                .and_then(Value::as_str)
                .unwrap_or("in_progress"),
        );
        if self.subagents.len() >= MAX_TRACKED_SUBAGENTS {
            self.subagents.clear();
        }
        let entry = TrackedSubagent {
            session_id: sid.to_owned(),
            subagent_id: tool_call_id.to_owned(),
            role,
            agent_type,
            model,
            status,
            summary,
            tool_count: 0,
        };
        let frame = build_subagent_update_frame(&entry);
        self.subagents.insert(tool_call_id.to_owned(), entry);
        Some(frame)
    }

    /// Inspects an outbound JSON-RPC error response and, if it indicates missing/expired
    /// authentication, returns a canonical `_redstart_auth_required` sidecar frame.
    #[must_use]
    pub(crate) fn maybe_build_auth_required_sidecar(&self, value: &Value) -> Option<String> {
        let err = value.get("error").filter(|e| !e.is_null())?;
        if !is_auth_required_error(err) {
            return None;
        }
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Authentication required");
        let methods: Vec<Value> = self
            .auth_caps
            .methods
            .iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "name": m.name,
                    "description": m.description,
                    "authType": m.auth_type,
                })
            })
            .collect();
        Some(
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "",
                    "update": {
                        "sessionUpdate": "_redstart_auth_required",
                        "message": message,
                        "methods": methods,
                        "_meta": {
                            "redstart": { "extension": "auth_lifecycle" }
                        }
                    }
                }
            })
            .to_string(),
        )
    }

    pub(crate) fn reset(&mut self) {
        self.auth_caps = AuthCapabilities::default();
        self.subagents.clear();
    }
}

fn is_subagent_tool_title(title: &str) -> bool {
    let low = title.trim().to_ascii_lowercase();
    low.contains("invoke_subagent")
        || low.contains("subagent")
        || low == "run agent"
        || low == "run task"
        || low == "agent"
        || low == "task"
}

fn normalize_subagent_status(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "completed" | "done" | "success" => "completed".to_owned(),
        "failed" | "error" => "failed".to_owned(),
        "cancelled" | "canceled" => "cancelled".to_owned(),
        _ => "running".to_owned(),
    }
}

fn extract_subagent_summary_from_update(upd: &Value) -> Option<String> {
    upd.get("rawOutput")
        .and_then(|o| {
            o.as_str()
                .or_else(|| o.get("summary").and_then(Value::as_str))
                .or_else(|| o.get("result").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(280).collect())
}

fn build_subagent_update_frame(sa: &TrackedSubagent) -> String {
    let mut update = json!({
        "sessionUpdate": "_redstart_subagent_update",
        "subagentId": sa.subagent_id,
        "role": sa.role,
        "status": sa.status,
        "toolCount": sa.tool_count,
        "_meta": {
            "redstart": { "extension": "subagents" }
        }
    });
    if let Some(obj) = update.as_object_mut() {
        if let Some(ref t) = sa.agent_type {
            obj.insert("agentType".to_owned(), Value::String(t.clone()));
        }
        if let Some(ref m) = sa.model {
            obj.insert("model".to_owned(), Value::String(m.clone()));
        }
        if let Some(ref s) = sa.summary {
            obj.insert("summary".to_owned(), Value::String(s.clone()));
        }
    }
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sa.session_id,
            "update": update
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_v1_subagent_and_child_tool_counts() {
        let mut st = Phase3State::default();
        let mut launch = json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "tool_call", "toolCallId": "tc-sa",
                    "title": "invoke_subagent", "status": "in_progress",
                    "rawInput": { "Role": "Security Auditor", "TypeName": "research", "Prompt": "Audit auth" }
                }
            }
        });
        let f1 = st
            .observe_session_update("s-1", "tool_call", &mut launch)
            .expect("launch sidecar");
        let v1: Value = serde_json::from_str(&f1).expect("json");
        assert_eq!(v1["params"]["update"]["role"], "Security Auditor");
        assert_eq!(v1["params"]["update"]["toolCount"], 0);

        let mut child = json!({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "tool_call", "toolCallId": "tc-child-1",
                    "title": "read_file", "_meta": { "parentToolUseId": "tc-sa" }
                }
            }
        });
        let f2 = st
            .observe_session_update("s-1", "tool_call", &mut child)
            .expect("child increment");
        let v2: Value = serde_json::from_str(&f2).expect("json");
        assert_eq!(v2["params"]["update"]["toolCount"], 1);
    }

    #[test]
    fn stamps_auth_caps_and_emits_auth_required_sidecar() {
        let mut st = Phase3State::default();
        let mut res = json!({
            "agentCapabilities": { "auth": { "logout": {} } },
            "authMethods": [{ "id": "oauth-personal", "name": "Google" }],
            "_meta": { "redstart": { "canonicalVersion": 1 } }
        });
        st.observe_and_stamp_init_auth(&mut res);
        assert_eq!(res["_meta"]["redstart"]["auth"]["supportsLogout"], true);
        assert_eq!(
            res["_meta"]["redstart"]["auth"]["methods"][0]["id"],
            "oauth-personal"
        );

        let sidecar = st
            .maybe_build_auth_required_sidecar(&json!({
                "jsonrpc": "2.0", "id": 5,
                "error": { "code": -32000, "message": "Authentication required" }
            }))
            .expect("auth required sidecar");
        assert!(sidecar.contains("_redstart_auth_required"));
        assert!(sidecar.contains("oauth-personal"));
    }
}
