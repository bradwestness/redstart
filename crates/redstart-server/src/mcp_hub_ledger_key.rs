//! Pure JSON canonical hashing, idempotency-key extraction, and JSON-RPC replay helpers
//! for the MCP Hub tool-call idempotency ledger.

use std::fmt::Write as _;

use axum::http::HeaderMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::db::truncate_utf8_bytes;
use crate::run_types::validate_run_id;

pub const MAX_LEDGER_KEY_BYTES: usize = 192;
const MAX_STORED_TOOL_NAME_BYTES: usize = 256;

/// Extracted metadata for a proxied MCP `tools/call` invocation.
#[derive(Debug, Clone)]
pub struct ToolCallLedgerKey {
    pub idempotency_key: String,
    pub server_id: String,
    pub tool_name: String,
    pub args_sha256: String,
    pub run_id: Option<String>,
    pub step_index: Option<i64>,
    /// `true` when the caller supplied an explicit idempotency key or run+step key enabling replay.
    pub replay_enabled: bool,
}

/// Computes a deterministic SHA-256 hex digest of a JSON value (canonicalizing object key order).
#[must_use]
pub fn canonical_json_sha256(val: &Value) -> String {
    let mut hasher = Sha256::new();
    hash_canonical_value(&mut hasher, val);
    let mut hex = String::with_capacity(64);
    for b in hasher.finalize() {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn hash_canonical_value(hasher: &mut Sha256, val: &Value) {
    match val {
        Value::Null => hasher.update(b"null"),
        Value::Bool(b) => hasher.update(if *b {
            b"true".as_slice()
        } else {
            b"false".as_slice()
        }),
        Value::Number(n) => hasher.update(n.to_string().as_bytes()),
        Value::String(s) => {
            if let Ok(enc) = serde_json::to_string(s) {
                hasher.update(enc.as_bytes());
            }
        }
        Value::Array(arr) => {
            hasher.update(b"[");
            for (idx, item) in arr.iter().enumerate() {
                if idx > 0 {
                    hasher.update(b",");
                }
                hash_canonical_value(hasher, item);
            }
            hasher.update(b"]");
        }
        Value::Object(map) => {
            hasher.update(b"{");
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (idx, k) in keys.iter().enumerate() {
                if idx > 0 {
                    hasher.update(b",");
                }
                if let Ok(enc) = serde_json::to_string(k) {
                    hasher.update(enc.as_bytes());
                }
                hasher.update(b":");
                if let Some(v) = map.get(*k) {
                    hash_canonical_value(hasher, v);
                }
            }
            hasher.update(b"}");
        }
    }
}

fn scoped_ledger_key(kind: &str, server_id: &str, parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update(b"\0");
    for part in parts {
        let len = u64::try_from(part.len()).unwrap_or(u64::MAX);
        hasher.update(len.to_be_bytes());
        hasher.update(part.as_bytes());
    }
    let mut digest = String::with_capacity(64);
    for b in hasher.finalize() {
        let _ = write!(digest, "{b:02x}");
    }
    let server_tag: String = truncate_utf8_bytes(server_id, 48)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{kind}:{server_tag}:{digest}")
}

/// Extracts tool-call ledger key metadata for `tools/call` payloads; returns `None` for non-tool RPCs.
#[must_use]
pub fn extract_tool_call_ledger_key(
    server_id: &str,
    headers: &HeaderMap,
    payload: &Value,
) -> Option<ToolCallLedgerKey> {
    if payload.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let params = payload.get("params")?;
    let raw_tool_name = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let tool_name = truncate_utf8_bytes(raw_tool_name, MAX_STORED_TOOL_NAME_BYTES).to_owned();
    let args = params.get("arguments").unwrap_or(&Value::Null);
    let args_sha256 = canonical_json_sha256(args);

    let run_id = headers
        .get("x-redstart-run-id")
        .and_then(|v| v.to_str().ok())
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|m| m.get("runId").or_else(|| m.get("run_id")))
                .and_then(Value::as_str)
        })
        .and_then(|s| validate_run_id(s).ok());

    let step_index = headers
        .get("x-redstart-step-index")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|m| m.get("stepIndex").or_else(|| m.get("step_index")))
                .and_then(Value::as_i64)
        });

    let explicit_key = extract_explicit_idempotency_key(headers, params, args);
    let (idempotency_key, replay_enabled) = if let Some(exp) = explicit_key {
        (
            scoped_ledger_key("exp", server_id, &[server_id, raw_tool_name, exp]),
            true,
        )
    } else if let (Some(rid), Some(step)) = (run_id.as_deref(), step_index) {
        let step_s = step.to_string();
        (
            scoped_ledger_key(
                "run",
                server_id,
                &[server_id, rid, &step_s, raw_tool_name, &args_sha256],
            ),
            true,
        )
    } else {
        let unique = crate::host_identity::generate_host_id();
        (
            scoped_ledger_key("audit", server_id, &[server_id, raw_tool_name, &unique]),
            false,
        )
    };

    Some(ToolCallLedgerKey {
        idempotency_key,
        server_id: server_id.to_owned(),
        tool_name,
        args_sha256,
        run_id,
        step_index,
        replay_enabled,
    })
}

fn extract_explicit_idempotency_key<'a>(
    headers: &'a HeaderMap,
    params: &'a Value,
    args: &'a Value,
) -> Option<&'a str> {
    headers
        .get("x-idempotency-key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|m| m.get("idempotencyKey").or_else(|| m.get("idempotency_key")))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            args.get("idempotency_key")
                .or_else(|| args.get("idempotencyKey"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        })
}

fn is_sse_content_type(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/event-stream"))
}

fn iter_sse_data_payloads(text: &str) -> Vec<String> {
    let mut payloads = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            if !cur.is_empty() {
                payloads.push(cur.join("\n"));
                cur.clear();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            cur.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if !cur.is_empty() {
        payloads.push(cur.join("\n"));
    }
    payloads
}

fn is_jsonrpc_tool_response_ok(parsed: &Value) -> Option<bool> {
    if !parsed.is_object() {
        return Some(false);
    }
    if parsed.get("error").is_some_and(|v| !v.is_null()) {
        return Some(false);
    }
    if let Some(result) = parsed.get("result") {
        let is_err = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return Some(!is_err);
    }
    None
}

fn flush_sse_event(
    out: &mut String,
    other_lines: &mut Vec<String>,
    data_lines: &mut Vec<String>,
    req_id: &Value,
) {
    for line in other_lines.drain(..) {
        out.push_str(&line);
        out.push('\n');
    }
    if data_lines.is_empty() {
        return;
    }
    let joined = data_lines.join("\n");
    if let Ok(mut parsed) = serde_json::from_str::<Value>(joined.trim())
        && let Some(obj) = parsed.as_object_mut()
        && obj.contains_key("jsonrpc")
        && (obj.contains_key("id") || obj.contains_key("result") || obj.contains_key("error"))
        && let Ok(encoded) = {
            obj.insert("id".to_owned(), req_id.clone());
            serde_json::to_string(&parsed)
        }
    {
        out.push_str("data: ");
        out.push_str(&encoded);
        out.push('\n');
    } else {
        for line in data_lines.iter() {
            out.push_str("data: ");
            out.push_str(line);
            out.push('\n');
        }
    }
    data_lines.clear();
}

fn rewrite_sse_jsonrpc_id(req_id: &Value, cached_body: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(cached_body) else {
        return cached_body.to_vec();
    };
    let mut out = String::with_capacity(text.len() + 32);
    let mut other_lines: Vec<String> = Vec::new();
    let mut data_lines: Vec<String> = Vec::new();
    let trailing_newline = text.ends_with('\n');
    let lines: Vec<&str> = text.split('\n').collect();
    let count = if trailing_newline {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };
    for raw_line in &lines[..count] {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            flush_sse_event(&mut out, &mut other_lines, &mut data_lines, req_id);
            out.push('\n');
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_owned());
        } else {
            other_lines.push(line.to_owned());
        }
    }
    flush_sse_event(&mut out, &mut other_lines, &mut data_lines, req_id);
    out.into_bytes()
}

/// Rewrites the JSON-RPC `"id"` field of a cached JSON or SSE response to match the retrying request's ID.
#[must_use]
pub fn rewrite_replayed_jsonrpc_id(
    request_payload: &Value,
    content_type: &str,
    cached_body: &[u8],
) -> Vec<u8> {
    let Some(req_id) = request_payload.get("id") else {
        return cached_body.to_vec();
    };
    if is_sse_content_type(content_type) {
        return rewrite_sse_jsonrpc_id(req_id, cached_body);
    }
    let Ok(mut parsed) = serde_json::from_slice::<Value>(cached_body) else {
        return cached_body.to_vec();
    };
    if let Some(obj) = parsed.as_object_mut()
        && obj.contains_key("jsonrpc")
    {
        obj.insert("id".to_owned(), req_id.clone());
        if let Ok(bytes) = serde_json::to_vec(&parsed) {
            return bytes;
        }
    }
    cached_body.to_vec()
}

/// Returns `true` when an upstream MCP `tools/call` response represents a successful call
/// eligible for idempotent replay (HTTP 2xx, valid JSON-RPC or SSE JSON-RPC result with no
/// JSON-RPC `error` and `result.isError != true`).
#[must_use]
pub fn is_successful_mcp_tool_response(http_status: u16, content_type: &str, body: &[u8]) -> bool {
    if !(200..300).contains(&http_status) {
        return false;
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return matches!(http_status, 202 | 204);
    }
    if is_sse_content_type(content_type) {
        let Ok(text) = std::str::from_utf8(body) else {
            return false;
        };
        let mut saw_success = false;
        for payload in iter_sse_data_payloads(text) {
            let trimmed = payload.trim();
            if trimmed.is_empty() || trimmed == "[DONE]" {
                continue;
            }
            let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
                return false;
            };
            match is_jsonrpc_tool_response_ok(&parsed) {
                Some(false) => return false,
                Some(true) => saw_success = true,
                None => {}
            }
        }
        return saw_success;
    }
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    is_jsonrpc_tool_response_ok(&parsed) == Some(true)
}

/// Builds a JSON-RPC 2.0 tool-error payload for ledger conflicts (in-flight or args mismatch).
#[must_use]
pub fn ledger_conflict_jsonrpc_body(request_payload: &Value, message: &str) -> Value {
    let id = request_payload.get("id").cloned().unwrap_or(Value::Null);
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": message }],
            "isError": true
        }
    })
}
