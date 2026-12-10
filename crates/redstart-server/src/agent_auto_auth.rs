//! Automatic ACP `authenticate` handshake for env-configured agents (such as Gemini CLI on
//! Vertex AI or Google Code Assist).
//!
//! Gemini CLI's ACP server (`gemini --acp`) ignores Vertex AI / GCA environment variables during
//! `session/new` unless `~/.gemini/settings.json` already sets `security.auth.selectedType` or
//! the client sends an explicit `authenticate` RPC (`{"methodId": "vertex-ai"}` / `"oauth-personal"`).
//! When a host-verified `initialize` response advertises a matching method in `authMethods`,
//! Redstart transparently sends `authenticate` once per child generation before releasing the
//! `initialize` reply to clients.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent_env::load_agent_env_overrides;
use crate::agent_frame_security::{frame_has_json_escapes, has_jsonrpc_method};
use crate::env_file::user_home_dir;

/// Internal JSON-RPC request ID prefix reserved for host-initiated auto-authentication.
pub(crate) const AUTO_AUTH_RPC_PREFIX: &str = "rs-auto-auth-";

const MAX_GEMINI_SETTINGS_BYTES: u64 = 64 * 1024;

/// Returns true if `line` is a JSON-RPC response matching [`AUTO_AUTH_RPC_PREFIX`].
#[must_use]
pub(crate) fn is_auto_auth_response(line: &str) -> bool {
    if !frame_has_json_escapes(line) && !line.contains(AUTO_AUTH_RPC_PREFIX) {
        return false;
    }
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if has_jsonrpc_method(&val) {
        return false;
    }
    val.get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with(AUTO_AUTH_RPC_PREFIX))
}

/// Pure, zero-I/O check on a canonicalized outbound frame.
///
/// Only extracts `result.authMethods[*].id` when `result._meta.redstart.canonicalVersion` is
/// present (which `apply_init_response` stamps exclusively on tracked `pending_init_ids`
/// responses after stripping any untrusted upstream `_meta.redstart`), so unsolicited upstream
/// frames cannot prematurely trigger or consume auto-auth.
#[must_use]
pub(crate) fn extract_init_auth_methods(init_line: &str) -> Option<Vec<String>> {
    if !frame_has_json_escapes(init_line)
        && (!init_line.contains("\"authMethods\"") || !init_line.contains("\"canonicalVersion\""))
    {
        return None;
    }
    let val: Value = serde_json::from_str(init_line).ok()?;
    if has_jsonrpc_method(&val) || val.get("error").is_some_and(|e| !e.is_null()) {
        return None;
    }
    let result = val.get("result")?;
    result
        .get("_meta")
        .and_then(|m| m.get("redstart"))
        .and_then(|r| r.get("canonicalVersion"))
        .and_then(Value::as_u64)?;
    let methods: Vec<String> = result
        .get("authMethods")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    (!methods.is_empty()).then_some(methods)
}

/// Resolves the ACP `methodId` to auto-authenticate with from the effective child environment
/// (`agent.env` + `agent.<id>.env` + inherited process env) and `~/.gemini/settings.json`.
///
/// Intended to run on a blocking thread pool (`spawn_blocking`), never directly on `stdout_task`.
#[must_use]
pub(crate) fn select_env_auto_auth_for_methods(
    methods: &[String],
    agent_id: Option<&str>,
) -> Option<&'static str> {
    if methods.is_empty() {
        return None;
    }
    let overrides = load_agent_env_overrides(agent_id);
    let selected_type = read_gemini_selected_auth_type(&overrides);
    let refs: Vec<&str> = methods.iter().map(String::as_str).collect();
    select_auto_auth_from_inputs(
        &refs,
        |key| effective_env_value(key, &overrides),
        selected_type.as_deref(),
    )
}

fn effective_env_value(key: &str, overrides: &BTreeMap<String, String>) -> Option<String> {
    overrides
        .get(key)
        .cloned()
        .or_else(|| std::env::var(key).ok())
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn effective_home_dir(overrides: &BTreeMap<String, String>) -> Option<PathBuf> {
    let from_override = overrides
        .get("HOME")
        .or_else(|| overrides.get("USERPROFILE"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    from_override.or_else(user_home_dir)
}

fn read_gemini_selected_auth_type(overrides: &BTreeMap<String, String>) -> Option<String> {
    let home = effective_home_dir(overrides)?;
    read_gemini_selected_auth_type_from(&home.join(".gemini").join("settings.json"))
}

fn read_gemini_selected_auth_type_from(path: &Path) -> Option<String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_GEMINI_SETTINGS_BYTES {
        return None;
    }
    let mut buf = String::new();
    file.take(MAX_GEMINI_SETTINGS_BYTES + 1)
        .read_to_string(&mut buf)
        .ok()?;
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) > MAX_GEMINI_SETTINGS_BYTES {
        return None;
    }
    let val: Value = serde_json::from_str(&buf).ok()?;
    val.get("security")
        .and_then(|s| s.get("auth"))
        .and_then(|a| a.get("selectedType"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn is_truthy_env(val: Option<&str>) -> bool {
    val.is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
}

/// Pure decision function mapping advertised `authMethods` + effective env + optional existing
/// `~/.gemini/settings.json` `security.auth.selectedType` to an automatic `authenticate` method ID.
pub(crate) fn select_auto_auth_from_inputs<F>(
    methods: &[&str],
    mut env_get: F,
    gemini_selected_type: Option<&str>,
) -> Option<&'static str>
where
    F: FnMut(&str) -> Option<String>,
{
    let has = |id: &str| methods.contains(&id);
    let use_vertex = env_get("GOOGLE_GENAI_USE_VERTEXAI");
    let use_gca = env_get("GOOGLE_GENAI_USE_GCA");

    // 1. Explicit Gemini/GenAI auth mode flags always win, matching Gemini CLI's interactive logic.
    if has("vertex-ai") && is_truthy_env(use_vertex.as_deref()) {
        return Some("vertex-ai");
    }
    if has("oauth-personal") && is_truthy_env(use_gca.as_deref()) {
        return Some("oauth-personal");
    }

    // 2. Respect an explicit persisted `~/.gemini/settings.json` auth selection when no explicit
    //    `GOOGLE_GENAI_USE_*` override is set.
    if gemini_selected_type.is_some_and(|s| !s.trim().is_empty()) {
        return None;
    }

    // 3. Implicit Vertex AI via Google Cloud env vars when `GEMINI_API_KEY` is not set.
    let gemini_api_key = env_get("GEMINI_API_KEY");
    let gcp_project =
        env_get("GOOGLE_CLOUD_PROJECT").or_else(|| env_get("GOOGLE_CLOUD_PROJECT_ID"));
    let gcp_location =
        env_get("GOOGLE_CLOUD_LOCATION").or_else(|| env_get("GOOGLE_VERTEX_LOCATION"));
    if has("vertex-ai")
        && gemini_api_key.is_none()
        && gcp_project.is_some()
        && gcp_location.is_some()
    {
        return Some("vertex-ai");
    }

    // 4. Implicit Gemini Developer API key.
    if has("gemini-api-key") && gemini_api_key.is_some() {
        return Some("gemini-api-key");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_lookup<'a>(
        entries: &'a [(&'a str, &'a str)],
    ) -> impl FnMut(&str) -> Option<String> + 'a {
        move |k: &str| {
            entries
                .iter()
                .find(|(ek, _)| *ek == k)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn selects_vertex_ai_from_gcp_env_or_explicit_flag() {
        let methods = ["oauth-personal", "gemini-api-key", "vertex-ai", "gateway"];
        assert_eq!(
            select_auto_auth_from_inputs(
                &methods,
                map_lookup(&[
                    ("GOOGLE_CLOUD_PROJECT", "my-proj"),
                    ("GOOGLE_CLOUD_LOCATION", "global"),
                ]),
                None,
            ),
            Some("vertex-ai")
        );
        // Explicit GOOGLE_GENAI_USE_VERTEXAI=true wins even if settings.json has another type or GEMINI_API_KEY is set.
        assert_eq!(
            select_auto_auth_from_inputs(
                &methods,
                map_lookup(&[
                    ("GOOGLE_GENAI_USE_VERTEXAI", "true"),
                    ("GEMINI_API_KEY", "sk-test"),
                ]),
                Some("oauth-personal"),
            ),
            Some("vertex-ai")
        );
    }

    #[test]
    fn respects_existing_settings_json_and_gemini_api_key_precedence() {
        let methods = ["oauth-personal", "gemini-api-key", "vertex-ai"];
        assert_eq!(
            select_auto_auth_from_inputs(
                &methods,
                map_lookup(&[
                    ("GOOGLE_CLOUD_PROJECT", "my-proj"),
                    ("GOOGLE_CLOUD_LOCATION", "global"),
                ]),
                Some("oauth-personal"),
            ),
            None
        );
        assert_eq!(
            select_auto_auth_from_inputs(
                &methods,
                map_lookup(&[("GOOGLE_GENAI_USE_GCA", "true")]),
                Some("gemini-api-key"),
            ),
            Some("oauth-personal")
        );
        assert_eq!(
            select_auto_auth_from_inputs(
                &methods,
                map_lookup(&[
                    ("GOOGLE_CLOUD_PROJECT", "my-proj"),
                    ("GOOGLE_CLOUD_LOCATION", "global"),
                    ("GEMINI_API_KEY", "test-key"),
                ]),
                None,
            ),
            Some("gemini-api-key")
        );
        assert_eq!(
            select_auto_auth_from_inputs(
                &["chatgpt"],
                map_lookup(&[
                    ("GOOGLE_CLOUD_PROJECT", "my-proj"),
                    ("GOOGLE_CLOUD_LOCATION", "global"),
                ]),
                None,
            ),
            None
        );
    }

    #[test]
    fn only_extracts_auth_methods_from_host_stamped_initialize_responses() {
        // Unsolicited / non-initialize response without host-stamped canonicalVersion is ignored.
        assert_eq!(
            extract_init_auth_methods(
                r#"{"jsonrpc":"2.0","id":999,"result":{"authMethods":[{"id":"vertex-ai"}]}}"#
            ),
            None
        );
        // Host-stamped initialize response extracts methods cleanly.
        assert_eq!(
            extract_init_auth_methods(
                r#"{"jsonrpc":"2.0","id":1,"result":{"authMethods":[{"id":"vertex-ai"},{"id":"gemini-api-key"}],"_meta":{"redstart":{"canonicalVersion":1}}}}"#
            ),
            Some(vec!["vertex-ai".to_owned(), "gemini-api-key".to_owned()])
        );
    }

    #[test]
    fn recognizes_internal_auto_auth_responses_and_reserves_prefix() {
        assert!(is_auto_auth_response(
            r#"{"jsonrpc":"2.0","id":"rs-auto-auth-0","result":{}}"#
        ));
        assert!(!is_auto_auth_response(
            r#"{"jsonrpc":"2.0","id":"rs-auto-auth-0","method":"authenticate","params":{}}"#
        ));
        assert!(!is_auto_auth_response(
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#
        ));
        assert!(crate::agent_load_tracker::is_reserved_internal_rpc_id_str(
            "rs-auto-auth-0"
        ));
    }
}
