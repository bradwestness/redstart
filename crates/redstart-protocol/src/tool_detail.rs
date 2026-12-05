use serde_json::Value;

pub(crate) fn extract_tool_detail(update: &Value) -> Option<String> {
    const MAX_CONTENT_ITEMS: usize = 16;
    const MAX_DIFF_LINE_CHARS: usize = 240;
    const MAX_TOTAL_DETAIL_CHARS: usize = 4096;

    let mut sections = Vec::new();
    let mut total_chars = 0usize;

    if let Some(content_arr) = update.get("content").and_then(Value::as_array) {
        for item in content_arr.iter().take(MAX_CONTENT_ITEMS) {
            if total_chars >= MAX_TOTAL_DETAIL_CHARS {
                break;
            }
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type == "diff" {
                let path = item.get("path").and_then(Value::as_str).unwrap_or("file");
                let old_text = item.get("oldText").and_then(Value::as_str).unwrap_or("");
                let new_text = item.get("newText").and_then(Value::as_str).unwrap_or("");
                let mut diff = format!("--- {path}\n+++ {path}\n");
                for line in old_text.lines().take(20) {
                    diff.push('-');
                    diff.push_str(&truncate_inline(line, MAX_DIFF_LINE_CHARS));
                    diff.push('\n');
                }
                for line in new_text.lines().take(20) {
                    diff.push('+');
                    diff.push_str(&truncate_inline(line, MAX_DIFF_LINE_CHARS));
                    diff.push('\n');
                }
                let clipped = truncate_detail(&diff, 2000);
                total_chars += clipped.chars().count();
                sections.push(clipped);
            } else if let Some(text) = item
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .or_else(|| item.get("text").and_then(Value::as_str))
                && !text.trim().is_empty()
            {
                let clipped = truncate_detail(text, 1200);
                total_chars += clipped.chars().count();
                sections.push(clipped);
            } else if item_type == "image"
                || item
                    .get("content")
                    .and_then(|c| c.get("type"))
                    .and_then(Value::as_str)
                    == Some("image")
            {
                let mime = item
                    .get("content")
                    .and_then(|c| c.get("mimeType"))
                    .and_then(Value::as_str)
                    .or_else(|| item.get("mimeType").and_then(Value::as_str))
                    .unwrap_or("image/png");
                let summary = format!("Showing binary file of type {mime}");
                total_chars += summary.chars().count();
                sections.push(summary);
            }
        }
    }

    if sections.is_empty()
        && let Some(raw_output) = update.get("rawOutput")
        && !is_empty_tool_value(raw_output)
    {
        let text = format_tool_value(raw_output);
        if !text.trim().is_empty() {
            sections.push(truncate_detail(&text, 1600));
        }
    }

    if sections.is_empty()
        && let Some(raw_input) = update.get("rawInput")
        && !is_empty_tool_value(raw_input)
    {
        let text = format_tool_value(raw_input);
        if !text.trim().is_empty() {
            sections.push(truncate_detail(&text, 1200));
        }
    }

    if sections.is_empty() {
        None
    } else {
        Some(truncate_detail(
            &sections.join("\n"),
            MAX_TOTAL_DETAIL_CHARS,
        ))
    }
}

fn is_empty_tool_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => arr.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn format_tool_value(value: &Value) -> String {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('['))
                && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
                && matches!(parsed, Value::Object(_) | Value::Array(_))
            {
                let mut out = String::new();
                write_kv_value(&parsed, 0, &mut out);
                return out.trim_end().to_owned();
            }
            s.clone()
        }
        Value::Object(_) | Value::Array(_) => {
            let mut out = String::new();
            write_kv_value(value, 0, &mut out);
            out.trim_end().to_owned()
        }
        other => other.to_string(),
    }
}

fn write_kv_entry(prefix: &str, key: &str, value: &Value, child_indent: usize, out: &mut String) {
    match value {
        Value::Object(sub) if !sub.is_empty() => {
            out.push_str(prefix);
            out.push_str(key);
            out.push_str(":\n");
            write_kv_value(value, child_indent, out);
        }
        Value::Array(sub) if !sub.is_empty() => {
            out.push_str(prefix);
            out.push_str(key);
            out.push_str(":\n");
            write_kv_value(value, child_indent, out);
        }
        _ => {
            out.push_str(prefix);
            out.push_str(key);
            out.push_str(": ");
            write_kv_scalar(value, child_indent, out);
            out.push('\n');
        }
    }
}

fn write_kv_value(value: &Value, indent: usize, out: &mut String) {
    if out.len() >= 4096 || indent > 6 {
        return;
    }
    let pad = "  ".repeat(indent);
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str(&pad);
                out.push_str("{}\n");
                return;
            }
            for (k, v) in map {
                if out.len() >= 4096 {
                    break;
                }
                write_kv_entry(&pad, k, v, indent + 1, out);
            }
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                out.push_str(&pad);
                out.push_str("[]\n");
                return;
            }
            for item in arr.iter().take(24) {
                if out.len() >= 4096 {
                    break;
                }
                match item {
                    Value::Object(map) if !map.is_empty() => {
                        let first_prefix = format!("{pad}- ");
                        let next_prefix = format!("{pad}  ");
                        for (idx, (k, v)) in map.iter().enumerate() {
                            if out.len() >= 4096 {
                                break;
                            }
                            let prefix = if idx == 0 {
                                first_prefix.as_str()
                            } else {
                                next_prefix.as_str()
                            };
                            write_kv_entry(prefix, k, v, indent + 2, out);
                        }
                    }
                    Value::Array(_) => {
                        out.push_str(&pad);
                        out.push_str("-\n");
                        write_kv_value(item, indent + 1, out);
                    }
                    _ => {
                        out.push_str(&pad);
                        out.push_str("- ");
                        write_kv_scalar(item, indent + 1, out);
                        out.push('\n');
                    }
                }
            }
        }
        other => {
            out.push_str(&pad);
            write_kv_scalar(other, indent, out);
            out.push('\n');
        }
    }
}

fn write_kv_scalar(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => {
            if s.contains('\n') {
                let sub_pad = "  ".repeat(indent);
                out.push('\n');
                for line in s.lines().take(20) {
                    out.push_str(&sub_pad);
                    out.push_str(&truncate_inline(line, 240));
                    out.push('\n');
                }
                if out.ends_with('\n') {
                    out.pop();
                }
            } else {
                out.push_str(&truncate_inline(s, 400));
            }
        }
        Value::Object(_) => out.push_str("{}"),
        Value::Array(_) => out.push_str("[]"),
    }
}

fn truncate_inline(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn truncate_detail(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push_str("\n… (truncated)");
        out
    }
}
