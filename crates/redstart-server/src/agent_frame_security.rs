use serde_json::{Map, Value};

/// Maximum exact integer magnitude representable in IEEE-754 f64 (and JS `Number`).
const MAX_SAFE_INT_F64: f64 = 9_007_199_254_740_991.0;

/// Converts an integral finite JSON float (e.g. `42.0` or `42e0`) to a canonical
/// integer `Value::Number` so upstream ACP agents cannot bypass integer JSON-RPC ID
/// tracking in Rust while still matching `JSON.parse()` numeric IDs in JavaScript.
#[must_use]
pub(crate) fn canonicalize_id_value(id: &Value) -> Option<Value> {
    let Value::Number(num) = id else {
        return None;
    };
    if num.is_u64() || num.is_i64() {
        return None;
    }
    let f = num.as_f64()?;
    if !f.is_finite() || f.fract() != 0.0 || f.abs() > MAX_SAFE_INT_F64 {
        return None;
    }
    let formatted = format!("{f:.0}");
    if f >= 0.0 {
        formatted.parse::<u64>().ok().map(Value::from)
    } else {
        formatted.parse::<i64>().ok().map(Value::from)
    }
}

/// Normalizes a top-level JSON-RPC `id` field in place when it is an integral float.
/// Returns `true` if `value["id"]` was rewritten.
pub(crate) fn canonicalize_jsonrpc_id(value: &mut Value) -> bool {
    let Some(obj) = value.as_object_mut() else {
        return false;
    };
    let Some(canonical) = obj.get("id").and_then(canonicalize_id_value) else {
        return false;
    };
    obj.insert("id".to_owned(), canonical);
    true
}

/// Compares two JSON-RPC `id` values while treating integral floats (e.g. `42.0`) as
/// equal to their canonical integer counterparts (`42`).
#[must_use]
pub(crate) fn rpc_ids_equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    match (canonicalize_id_value(a), canonicalize_id_value(b)) {
        (Some(ca), Some(cb)) => ca == cb,
        (Some(ca), None) => &ca == b,
        (None, Some(cb)) => a == &cb,
        (None, None) => false,
    }
}

/// Outcome of sanitizing the JSON-RPC `"method"` field on an outbound upstream agent frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MethodSanitizeResult {
    Unchanged,
    Modified,
    Drop,
}

/// Returns `true` when a raw JSON line contains RFC 8259 string escapes (`\uXXXX` or `\/`)
/// that can obfuscate JSON-RPC keys, method names, or reserved IDs from raw substring checks.
#[must_use]
pub(crate) fn frame_has_json_escapes(line: &str) -> bool {
    line.contains("\\u") || line.contains("\\/")
}

/// Returns `true` when `method` belongs to Redstart's host-only notification/RPC namespace.
#[must_use]
pub(crate) fn is_reserved_host_method(method: &str) -> bool {
    method.starts_with("redstart/") || method.starts_with("_redstart/")
}

/// Returns `true` when `sessionUpdate` belongs to Redstart's host-only synthetic update namespace.
#[must_use]
pub(crate) fn is_reserved_host_session_update(kind: &str) -> bool {
    kind.starts_with("_redstart_")
}

/// Returns `true` when a JSON-RPC frame carries a valid non-empty string `"method"` member.
#[must_use]
pub(crate) fn has_jsonrpc_method(value: &Value) -> bool {
    value
        .get("method")
        .and_then(Value::as_str)
        .is_some_and(|m| !m.trim().is_empty())
}

/// Sanitizes `"method"` on an outbound upstream ACP frame:
/// - Drops frames targeting host-reserved `redstart/*` / `_redstart/*` methods.
/// - Drops malformed hybrid frames carrying both a valid string `"method"` and `"result"`/`"error"`.
/// - Removes non-string or empty `"method"` fields (`null`, `""`, `false`, `0`, etc.) so server
///   response trackers and clients agree on whether a frame is a JSON-RPC response.
#[must_use]
pub(crate) fn sanitize_outbound_method(value: &mut Value) -> MethodSanitizeResult {
    let Some(obj) = value.as_object_mut() else {
        return MethodSanitizeResult::Unchanged;
    };
    let Some(method_val) = obj.get("method") else {
        return MethodSanitizeResult::Unchanged;
    };
    if let Some(method_str) = method_val.as_str().filter(|m| !m.trim().is_empty()) {
        if is_reserved_host_method(method_str)
            || obj.contains_key("result")
            || obj.contains_key("error")
        {
            return MethodSanitizeResult::Drop;
        }
        return MethodSanitizeResult::Unchanged;
    }
    obj.remove("method");
    MethodSanitizeResult::Modified
}

/// Strips any untrusted upstream `_meta.redstart` object from a JSON object container.
/// Returns `true` if a `redstart` key was removed.
pub(crate) fn strip_untrusted_redstart_meta_map(container: &mut Map<String, Value>) -> bool {
    let Some(meta) = container.get_mut("_meta").and_then(Value::as_object_mut) else {
        return false;
    };
    let removed = meta.remove("redstart").is_some();
    if removed && meta.is_empty() {
        container.remove("_meta");
    }
    removed
}

/// Strips any untrusted upstream `_meta.redstart` object from a `Value` if it is an object.
pub(crate) fn strip_untrusted_redstart_meta(value: &mut Value) -> bool {
    value
        .as_object_mut()
        .is_some_and(strip_untrusted_redstart_meta_map)
}

#[cfg(test)]
#[path = "agent_frame_security_tests.rs"]
mod tests;
