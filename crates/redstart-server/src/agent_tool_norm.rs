//! Stateless vendor-specific ACP `tool_call` / `tool_call_update` and `agent_message_chunk`
//! normalization into canonical ACP v1.
//!
//! Materializes Claude Code `Edit` diffs, `omp` edit diffs & tool outputs (stripping bulky
//! `details.trace`/`details.meta`), and Goose `kind` + `edit` diffs while bounding synthesized
//! payloads and removing duplicated vendor source blobs.

use serde_json::{Map, Value, json};

const MAX_HOISTED_CONTENT_ITEMS: usize = 16;
pub(crate) const MAX_SYNTHESIZED_TEXT_BYTES: usize = 16 * 1024;
const MAX_SYNTHESIZED_DIFF_TEXT_BYTES: usize = 64 * 1024;
const MAX_SYNTHESIZED_DIFF_PATH_BYTES: usize = 1024;

/// Returns `true` when `update._meta` holds streamed terminal/live-output metadata that stateful
/// `ToolOutputAccumulator` should process rather than `normalize_outbound_frame` dropping early.
#[must_use]
pub(crate) fn has_streamable_tool_meta(update: &Map<String, Value>) -> bool {
    let Some(meta) = update.get("_meta").and_then(Value::as_object) else {
        return false;
    };
    meta.get("terminal_output_delta")
        .is_some_and(Value::is_object)
        || meta.get("terminal_exit").is_some_and(Value::is_object)
        || meta
            .get("toolNotification")
            .and_then(|n| n.get("type"))
            .and_then(Value::as_str)
            == Some("live_output")
}

/// Applies stateless vendor-specific `tool_call` / `tool_call_update` normalizations in place.
///
/// Must run **before** `is_metadata_only_tool_update` so frames whose only meaningful payload
/// lives in `_meta` (Claude `_meta.claudeCode.toolResponse`) are materialized instead of dropped.
pub(crate) fn normalize_vendor_tool_update(
    update: &mut Map<String, Value>,
    is_initial: bool,
) -> bool {
    let mut modified = false;
    if is_initial {
        modified |= infer_goose_tool_kind(update);
        modified |= infer_remote_ws_tool_kind(update);
    }
    modified |= materialize_claude_edit_diff(update);
    modified |= materialize_omp_raw_output(update);
    modified |= materialize_goose_edit_diff(update);
    modified |= materialize_remote_ws_edit_diff(update);
    modified
}

/// Drops synthetic Codex `session/load` hook-clamping warning bubbles emitted without a
/// non-empty `messageId` (supporting Unix/Windows `hooks.json` paths and multi-line batches).
#[must_use]
pub(crate) fn is_codex_hook_warning_chunk(update: &Map<String, Value>) -> bool {
    let has_message_id = update
        .get("messageId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_message_id {
        return false;
    }
    let Some(text) = update
        .get("content")
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let mut matched_any = false;
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_hook_warn = trimmed.starts_with("Warning: clamping ")
            && trimmed.contains("hook timeout")
            && (trimmed.contains("/hooks.json") || trimmed.contains("\\hooks.json"));
        if !is_hook_warn {
            return false;
        }
        matched_any = true;
    }
    matched_any
}

pub(crate) fn has_text_or_diff_content(update: &Map<String, Value>) -> bool {
    update
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|item| {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                kind == "diff"
                    || item
                        .get("content")
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                        .is_some_and(|t| !t.is_empty())
                    || item
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|t| !t.is_empty())
            })
        })
}

pub(crate) fn push_content_item(update: &mut Map<String, Value>, item: Value) {
    let entry = update
        .entry("content".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !entry.is_array() {
        *entry = Value::Array(Vec::new());
    }
    if let Some(arr) = entry.as_array_mut() {
        arr.push(item);
    }
}

pub(crate) fn make_text_content_item(text: &str) -> Value {
    json!({
        "type": "content",
        "content": {
            "type": "text",
            "text": text
        }
    })
}

pub(crate) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_owned();
    out.push_str("\n… (truncated)");
    out
}

fn has_diff_content(update: &Map<String, Value>) -> bool {
    update
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|item| item.get("type").and_then(Value::as_str) == Some("diff"))
        })
}

fn insert_content_item_front(update: &mut Map<String, Value>, item: Value) {
    let entry = update
        .entry("content".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !entry.is_array() {
        *entry = Value::Array(Vec::new());
    }
    if let Some(arr) = entry.as_array_mut() {
        arr.insert(0, item);
    }
}

fn make_bounded_diff_item(path: &str, old_text: &str, new_text: &str) -> Value {
    json!({
        "type": "diff",
        "path": truncate_utf8_bytes(path, MAX_SYNTHESIZED_DIFF_PATH_BYTES),
        "oldText": truncate_utf8_bytes(old_text, MAX_SYNTHESIZED_DIFF_TEXT_BYTES),
        "newText": truncate_utf8_bytes(new_text, MAX_SYNTHESIZED_DIFF_TEXT_BYTES)
    })
}

fn materialize_claude_edit_diff(update: &mut Map<String, Value>) -> bool {
    if has_diff_content(update) {
        return false;
    }
    let diff_spec = update
        .get("_meta")
        .and_then(|m| m.get("claudeCode"))
        .and_then(|cc| cc.get("toolResponse"))
        .and_then(Value::as_object)
        .and_then(|resp| {
            let path = resp
                .get("filePath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let old_opt = resp.get("oldString").and_then(Value::as_str);
            let new_opt = resp.get("newString").and_then(Value::as_str);
            if old_opt.is_none() && new_opt.is_none() {
                return None;
            }
            Some((
                path.to_owned(),
                old_opt.unwrap_or("").to_owned(),
                new_opt.unwrap_or("").to_owned(),
            ))
        });
    let Some((path, old_text, new_text)) = diff_spec else {
        return false;
    };
    insert_content_item_front(update, make_bounded_diff_item(&path, &old_text, &new_text));
    if let Some(resp) = update
        .get_mut("_meta")
        .and_then(|m| m.get_mut("claudeCode"))
        .and_then(|cc| cc.get_mut("toolResponse"))
        .and_then(Value::as_object_mut)
    {
        resp.remove("oldString");
        resp.remove("newString");
        resp.remove("originalFile");
        resp.remove("structuredPatch");
    }
    true
}

fn materialize_omp_raw_output(update: &mut Map<String, Value>) -> bool {
    let mut modified = false;
    let diff_spec = if has_diff_content(update) {
        None
    } else {
        update
            .get("rawOutput")
            .and_then(|ro| ro.get("details"))
            .and_then(Value::as_object)
            .and_then(|details| {
                let path = details
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                let new_text = details.get("newText").and_then(Value::as_str)?;
                let old_text = details.get("oldText").and_then(Value::as_str).unwrap_or("");
                Some((path.to_owned(), old_text.to_owned(), new_text.to_owned()))
            })
    };

    if let Some((path, old_text, new_text)) = diff_spec {
        insert_content_item_front(update, make_bounded_diff_item(&path, &old_text, &new_text));
        if let Some(details) = update
            .get_mut("rawOutput")
            .and_then(|ro| ro.get_mut("details"))
            .and_then(Value::as_object_mut)
        {
            details.remove("oldText");
            details.remove("newText");
            details.remove("diff");
        }
        modified = true;
    } else if !has_text_or_diff_content(update) {
        let hoisted: Vec<String> = update
            .get("rawOutput")
            .and_then(Value::as_object)
            .filter(|ro| ro.contains_key("details"))
            .and_then(|ro| ro.get("content"))
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .take(MAX_HOISTED_CONTENT_ITEMS)
                    .filter_map(|item| {
                        let kind = item.get("type").and_then(Value::as_str).unwrap_or("text");
                        (kind == "text")
                            .then(|| item.get("text").and_then(Value::as_str))
                            .flatten()
                            .filter(|t| !t.trim().is_empty())
                            .map(|t| truncate_utf8_bytes(t, MAX_SYNTHESIZED_TEXT_BYTES))
                    })
                    .collect()
            });
        for text in hoisted {
            push_content_item(update, make_text_content_item(&text));
            modified = true;
        }
    }

    if let Some(details) = update
        .get_mut("rawOutput")
        .and_then(|ro| ro.get_mut("details"))
        .and_then(Value::as_object_mut)
    {
        if details.remove("trace").is_some() {
            modified = true;
        }
        if details.remove("meta").is_some() {
            modified = true;
        }
    }

    modified
}

fn infer_goose_tool_kind(update: &mut Map<String, Value>) -> bool {
    let has_kind = update
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_kind {
        return false;
    }
    let Some(tool_name) = update
        .get("_meta")
        .and_then(|m| m.get("goose"))
        .and_then(|g| g.get("toolCall"))
        .and_then(|tc| tc.get("toolName"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let inferred = match tool_name.to_ascii_lowercase().as_str() {
        "shell" | "bash" | "terminal" | "execute" | "run_command" => "execute",
        "edit" | "write" | "str_replace" | "text_editor" | "patch" => "edit",
        "read" | "view" | "read_file" => "read",
        "search" | "grep" | "glob" | "find" | "analyze" => "search",
        "delete" | "remove" => "delete",
        "fetch" | "web_fetch" | "web_search" => "fetch",
        _ => return false,
    };
    update.insert("kind".to_owned(), Value::String(inferred.to_owned()));
    true
}

fn materialize_goose_edit_diff(update: &mut Map<String, Value>) -> bool {
    if has_diff_content(update) {
        return false;
    }
    let is_goose = update
        .get("_meta")
        .and_then(|m| m.get("goose"))
        .is_some_and(Value::is_object);
    if !is_goose {
        return false;
    }
    let diff_spec = update
        .get("rawInput")
        .and_then(Value::as_object)
        .and_then(|raw_in| {
            let path = raw_in
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let before = raw_in.get("before").and_then(Value::as_str)?;
            let after = raw_in.get("after").and_then(Value::as_str)?;
            Some((path.to_owned(), before.to_owned(), after.to_owned()))
        });
    let Some((path, before, after)) = diff_spec else {
        return false;
    };
    insert_content_item_front(update, make_bounded_diff_item(&path, &before, &after));
    if let Some(raw_in) = update.get_mut("rawInput").and_then(Value::as_object_mut) {
        raw_in.remove("before");
        raw_in.remove("after");
    }
    true
}

fn infer_remote_ws_tool_kind(update: &mut Map<String, Value>) -> bool {
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let inferred = if title.contains("ws_read") {
        Some("read")
    } else if title.contains("ws_edit") || title.contains("ws_write") {
        Some("edit")
    } else if title.contains("ws_grep") || title.contains("ws_glob") {
        Some("search")
    } else if title.contains("ws_exec") || title.contains("ws_git_") {
        Some("execute")
    } else {
        None
    };
    let Some(kind) = inferred else { return false };
    if update.get("kind").and_then(Value::as_str) == Some(kind) {
        return false;
    }
    update.insert("kind".to_owned(), Value::String(kind.to_owned()));
    true
}

fn materialize_remote_ws_edit_diff(update: &mut Map<String, Value>) -> bool {
    if has_diff_content(update) {
        return false;
    }
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if !title.contains("ws_edit") && !title.contains("ws_write") {
        return false;
    }
    let diff_spec = update
        .get("rawInput")
        .and_then(Value::as_object)
        .and_then(|raw_in| {
            let path = raw_in
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let old_text = raw_in.get("old_text").and_then(Value::as_str).unwrap_or("");
            let new_text = raw_in
                .get("new_text")
                .or_else(|| raw_in.get("content"))
                .and_then(Value::as_str)?;
            Some((path.to_owned(), old_text.to_owned(), new_text.to_owned()))
        });
    let Some((path, old_text, new_text)) = diff_spec else {
        return false;
    };
    insert_content_item_front(update, make_bounded_diff_item(&path, &old_text, &new_text));
    true
}

/// Strips Qwen's known `(<authType>)` suffix (e.g. `"llama-fast(openai)"` -> `"llama-fast"`)
/// without stripping legitimate model suffixes like `(preview)` or `(v2)`.
#[must_use]
pub(crate) fn qwen_base_model_id(raw: &str) -> &str {
    const QWEN_AUTH_SUFFIXES: &[&str] = &[
        "openai",
        "anthropic",
        "gemini",
        "vertex-ai",
        "qwen-oauth",
        "dashscope",
        "coding-plan",
        "compatible",
        "ollama",
        "openrouter",
    ];
    let trimmed = raw.trim();
    if let Some(prefix) = trimmed.strip_suffix(')')
        && let Some((base, auth)) = prefix.rsplit_once('(')
        && !base.is_empty()
        && QWEN_AUTH_SUFFIXES
            .iter()
            .any(|k| auth.eq_ignore_ascii_case(k))
    {
        return base.trim();
    }
    trimmed
}
