use serde_json::Value;

const MAX_ATTACHMENT_LABEL_CHARS: usize = 256;

fn sanitize_marker_label(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != ']')
        .take(MAX_ATTACHMENT_LABEL_CHARS)
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Returns `true` if `notification` is an ACP `session/update` with
/// `sessionUpdate == "user_message_chunk"`.
#[must_use]
pub fn is_user_message_chunk(notification: &Value) -> bool {
    notification.get("method").and_then(Value::as_str) == Some("session/update")
        && notification
            .get("params")
            .and_then(|p| p.get("update"))
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str)
            == Some("user_message_chunk")
}

/// Extracts user prompt text (and compact non-text attachment markers, never raw base64)
/// from a `user_message_chunk` notification supporting both single-object and array `content`.
#[must_use]
pub fn parse_user_text_delta(notification: &Value) -> Option<(String, String)> {
    if !is_user_message_chunk(notification) {
        return None;
    }
    let params = notification.get("params")?;
    let session_id = params.get("sessionId")?.as_str()?.to_owned();
    let content = params.get("update")?.get("content")?;

    let blocks: &[Value] = match content {
        Value::Array(arr) => arr.as_slice(),
        single if single.is_object() => std::slice::from_ref(single),
        _ => return None,
    };

    let mut text_buf = String::new();
    let mut image_count = 0usize;
    let mut audio_count = 0usize;
    let mut resource_markers = Vec::new();

    for block in blocks {
        let block_type = block.get("type").and_then(Value::as_str);
        if matches!(block_type, None | Some("text"))
            && let Some(t) = block.get("text").and_then(Value::as_str)
        {
            text_buf.push_str(t);
            continue;
        }
        match block_type {
            Some("image") => image_count += 1,
            Some("audio") => audio_count += 1,
            Some("resource") => {
                if let Some(uri) = block
                    .get("resource")
                    .and_then(|r| r.get("uri"))
                    .and_then(Value::as_str)
                    .and_then(sanitize_marker_label)
                {
                    resource_markers.push(format!("[Attached {uri}]"));
                }
            }
            Some("resource_link") => {
                let label = block
                    .get("uri")
                    .and_then(Value::as_str)
                    .and_then(sanitize_marker_label)
                    .or_else(|| {
                        block
                            .get("name")
                            .and_then(Value::as_str)
                            .and_then(sanitize_marker_label)
                    });
                if let Some(label) = label {
                    resource_markers.push(format!("[Attached {label}]"));
                }
            }
            _ => {}
        }
    }

    let mut attachment_markers = Vec::new();
    if image_count == 1 {
        attachment_markers.push("[Image attached]".to_owned());
    } else if image_count > 1 {
        attachment_markers.push(format!("[{image_count} images attached]"));
    }
    if audio_count > 0 {
        attachment_markers.push("[Voice clip]".to_owned());
    }
    attachment_markers.extend(resource_markers);

    let combined = match (!text_buf.is_empty(), !attachment_markers.is_empty()) {
        (true, false) => text_buf,
        (true, true) => format!("{text_buf}\n{}", attachment_markers.join("\n")),
        (false, true) => attachment_markers.join("\n"),
        (false, false) => return None,
    };

    Some((session_id, combined))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_single_object_array_and_non_text_user_message_chunks() {
        // Single text object
        let single = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "Hello" }
                }
            }
        });
        assert_eq!(
            parse_user_text_delta(&single),
            Some(("s-1".to_owned(), "Hello".to_owned()))
        );

        // Array with multiple text blocks + large base64 image
        let big_b64 = "A".repeat(10_000);
        let arr = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": [
                        { "type": "text", "text": "Check " },
                        { "type": "text", "text": "this" },
                        { "type": "image", "mimeType": "image/png", "data": big_b64 }
                    ]
                }
            }
        });
        let (sid, body) = parse_user_text_delta(&arr).expect("array user chunk");
        assert_eq!(sid, "s-1");
        assert_eq!(body, "Check this\n[Image attached]");
        assert!(!body.contains("AAAA"));

        // Non-text image-only single object emits compact marker without base64
        let img_only = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-2",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "image", "mimeType": "image/jpeg", "data": "BBBB" }
                }
            }
        });
        assert_eq!(
            parse_user_text_delta(&img_only),
            Some(("s-2".to_owned(), "[Image attached]".to_owned()))
        );

        // Audio + resource_link array
        let multi = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-3",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": [
                        { "type": "audio", "mimeType": "audio/webm", "data": "CCCC" },
                        { "type": "resource_link", "uri": "file:///src/main.rs", "name": "main.rs" }
                    ]
                }
            }
        });
        assert_eq!(
            parse_user_text_delta(&multi),
            Some((
                "s-3".to_owned(),
                "[Voice clip]\n[Attached file:///src/main.rs]".to_owned()
            ))
        );

        // Unknown / empty content still identified by is_user_message_chunk
        let empty_chunk = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-4",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": []
                }
            }
        });
        assert!(is_user_message_chunk(&empty_chunk));
        assert_eq!(parse_user_text_delta(&empty_chunk), None);
    }
}
