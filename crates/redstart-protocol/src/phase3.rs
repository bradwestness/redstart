use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Canonical live subagent activity snapshot (`subagent_update` / `_redstart_subagent_update`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentActivity {
    pub session_id: String,
    pub subagent_id: String,
    pub role: String,
    pub agent_type: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub summary: Option<String>,
    pub tool_count: u32,
}

/// Canonical authentication method advertised by an ACP agent during `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub auth_type: Option<String>,
}

/// Canonical authentication lifecycle capabilities extracted from `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthCapabilities {
    pub supports_logout: bool,
    pub methods: Vec<AuthMethod>,
}

/// Builds a standard ACP `authenticate` JSON-RPC request for `method_id`.
#[must_use]
pub fn build_authenticate_request(id: u64, method_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "authenticate",
        "params": {
            "methodId": method_id
        }
    })
    .to_string()
}

/// Builds a stabilized ACP `auth/logout` JSON-RPC request.
#[must_use]
pub fn build_logout_request(id: u64) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "auth/logout",
        "params": {}
    })
    .to_string()
}

/// Parses canonical `AuthCapabilities` from an ACP `initialize` response (preferring
/// `result._meta.redstart.auth` and falling back to raw `authMethods` + `agentCapabilities.auth`).
#[must_use]
pub fn parse_auth_capabilities(init_response: &Value) -> AuthCapabilities {
    let Some(res) = init_response.get("result") else {
        return AuthCapabilities::default();
    };
    if let Some(rs_auth) = res
        .get("_meta")
        .and_then(|m| m.get("redstart"))
        .and_then(|r| r.get("auth"))
    {
        let supports_logout = rs_auth
            .get("supportsLogout")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let methods = parse_auth_methods_array(rs_auth.get("methods"));
        return AuthCapabilities {
            supports_logout,
            methods,
        };
    }
    let supports_logout = res
        .get("agentCapabilities")
        .and_then(|c| c.get("auth"))
        .and_then(|a| a.get("logout"))
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
    let methods = parse_auth_methods_array(res.get("authMethods"));
    AuthCapabilities {
        supports_logout,
        methods,
    }
}

/// Parses a list of ACP `authMethods` entries.
#[must_use]
pub fn parse_auth_methods_array(val: Option<&Value>) -> Vec<AuthMethod> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_owned();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| id.clone(), ToOwned::to_owned);
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let auth_type = item
                .get("authType")
                .or_else(|| item.get("_meta").and_then(|m| m.get("type")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            Some(AuthMethod {
                id,
                name,
                description,
                auth_type,
            })
        })
        .collect()
}

/// Parses a canonical subagent activity update (`subagent_update` or `_redstart_subagent_update`).
#[must_use]
pub fn parse_subagent_update(notification: &Value) -> Option<SubagentActivity> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let update = params.get("update")?;
    let kind = update.get("sessionUpdate")?.as_str()?;
    if kind != "subagent_update" && kind != "_redstart_subagent_update" {
        return None;
    }
    let subagent_id = update
        .get("subagentId")
        .or_else(|| update.get("childSessionId"))
        .or_else(|| update.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let role = update
        .get("role")
        .or_else(|| update.get("title"))
        .or_else(|| update.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Subagent")
        .to_owned();
    let agent_type = update
        .get("agentType")
        .or_else(|| update.get("typeName"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let model = update
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let status = update
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("running")
        .to_owned();
    let summary = update
        .get("summary")
        .or_else(|| update.get("prompt"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let tool_count = update
        .get("toolCount")
        .or_else(|| update.get("stepCount"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    Some(SubagentActivity {
        session_id,
        subagent_id,
        role,
        agent_type,
        model,
        status,
        summary,
        tool_count,
    })
}

/// Parses a `_redstart_auth_required` `session/update` notification into `(message, methods)`.
#[must_use]
pub fn parse_auth_required_update(notification: &Value) -> Option<(String, Vec<AuthMethod>)> {
    if notification.get("method")?.as_str()? != "session/update" {
        return None;
    }
    let update = notification.get("params")?.get("update")?;
    if update.get("sessionUpdate")?.as_str()? != "_redstart_auth_required" {
        return None;
    }
    let message = update
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Authentication required")
        .to_owned();
    let methods = parse_auth_methods_array(update.get("methods"));
    Some((message, methods))
}

/// Detects whether a JSON-RPC error object signals expired or missing authentication.
#[must_use]
pub fn is_auth_required_error(error: &Value) -> bool {
    let code = error.get("code").and_then(Value::as_i64);
    if code == Some(-32000) {
        let msg = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if msg.contains("auth")
            || msg.contains("login")
            || msg.contains("credential")
            || msg.contains("token")
        {
            return true;
        }
    }
    let combined = format!(
        "{} {}",
        error.get("message").and_then(Value::as_str).unwrap_or(""),
        error
            .get("data")
            .and_then(|d| d
                .as_str()
                .or_else(|| d.get("details").and_then(Value::as_str)))
            .unwrap_or("")
    )
    .to_ascii_lowercase();
    combined.contains("authentication required")
        || combined.contains("not authenticated")
        || combined.contains("unauthenticated")
        || combined.contains("oauth token expired")
        || combined.contains("please log in")
        || combined.contains("re-authenticate")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_auth_capabilities_and_builders() {
        let init = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "agentCapabilities": { "auth": { "logout": {} } },
                "authMethods": [
                    { "id": "oauth-personal", "name": "Log in with Google", "description": "Personal account" },
                    { "id": "openai", "name": "OpenAI API key", "_meta": { "type": "terminal" } }
                ]
            }
        });
        let caps = parse_auth_capabilities(&init);
        assert!(caps.supports_logout);
        assert_eq!(caps.methods.len(), 2);
        assert_eq!(caps.methods[1].auth_type.as_deref(), Some("terminal"));

        let auth_req: Value =
            serde_json::from_str(&build_authenticate_request(2, "oauth-personal")).expect("json");
        assert_eq!(auth_req["method"], "authenticate");
        assert_eq!(auth_req["params"]["methodId"], "oauth-personal");

        let logout_req: Value = serde_json::from_str(&build_logout_request(3)).expect("json");
        assert_eq!(logout_req["method"], "auth/logout");
    }

    #[test]
    fn parses_subagent_and_auth_required_updates() {
        let sa = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "_redstart_subagent_update",
                    "subagentId": "sa-1",
                    "role": "Codebase Researcher",
                    "agentType": "research",
                    "model": "pro",
                    "status": "running",
                    "summary": "Auditing ACP dialect files",
                    "toolCount": 4
                }
            }
        });
        let parsed = parse_subagent_update(&sa).expect("subagent");
        assert_eq!(parsed.role, "Codebase Researcher");
        assert_eq!(parsed.tool_count, 4);

        assert!(is_auth_required_error(
            &json!({"code": -32000, "message": "Authentication required"})
        ));
        assert!(!is_auth_required_error(
            &json!({"code": -32601, "message": "Method not found"})
        ));
    }
}
