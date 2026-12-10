//! Structured user prompt attachment metadata and ACP block/chunk extraction.
//!
//! Stores compact, base64-free attachment descriptors (`image`, `audio`, `file`) inside
//! `session_events.raw_json` on `"user"` rows and surfaces them on [`SnapshotItem::attachments`]
//! so Web UI and Android show identical attachment indicators across optimistic sends, queued
//! dispatches, `session/load` replays, and page/app reloads.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::truncate_utf8_bytes;

#[path = "user_attachments_reconcile.rs"]
mod reconcile;

pub use reconcile::{
    enrich_replayed_user_attachments, enrich_user_snapshot_item, infer_legacy_attachments,
    strip_attachment_trailers, user_items_match,
};

/// Maximum number of attachment descriptors retained on a single user turn.
pub const MAX_USER_ATTACHMENTS: usize = 32;
const MAX_LABEL_BYTES: usize = 160;
const MAX_MIME_BYTES: usize = 96;

/// Compact descriptor of an attachment sent with a user prompt (zero base64 payload).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserAttachment {
    /// Canonical kind: `"image"`, `"audio"`, or `"file"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Content extracted from a single `user_message_chunk` ACP update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserChunkContent {
    Text(String),
    Attachment(UserAttachment),
}

impl UserAttachment {
    /// Constructs a sanitized, bounded attachment descriptor if `kind` is recognized.
    #[must_use]
    pub fn new(kind: &str, label: Option<&str>, mime_type: Option<&str>) -> Option<Self> {
        let canonical = match kind.trim().to_ascii_lowercase().as_str() {
            "image" => "image",
            "audio" => "audio",
            "file" | "resource" | "resource_link" => "file",
            _ => return None,
        };
        Some(Self {
            kind: canonical.to_owned(),
            label: label.and_then(|s| sanitize_field(s, MAX_LABEL_BYTES)),
            mime_type: mime_type.and_then(|s| sanitize_field(s, MAX_MIME_BYTES)),
        })
    }
}

fn sanitize_field(raw: &str, max_bytes: usize) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.is_empty() {
        None
    } else {
        Some(truncate_utf8_bytes(&cleaned, max_bytes).to_owned())
    }
}

fn percent_decode_utf8(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Extracts a human-readable filename label from an `attachment://`, `file://`, or workspace path.
#[must_use]
pub fn label_from_uri(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let stripped = without_query
        .strip_prefix("attachment://")
        .or_else(|| without_query.strip_prefix("file://"))
        .unwrap_or(without_query);
    if stripped.trim_matches(['/', '\\']).is_empty() {
        return None;
    }
    let base = stripped
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(stripped);
    let decoded = percent_decode_utf8(base);
    sanitize_field(&decoded, MAX_LABEL_BYTES)
}

pub(crate) fn push_attachment(out: &mut Vec<UserAttachment>, att: Option<UserAttachment>) {
    if out.len() < MAX_USER_ATTACHMENTS
        && let Some(a) = att
    {
        out.push(a);
    }
}

/// Parses a single synthetic `[Attached file: <path> (<mime>)]` line injected by Redstart's
/// binary upload flow.
pub(crate) fn parse_uploaded_file_note(trimmed: &str) -> Option<UserAttachment> {
    let inner = trimmed
        .strip_prefix("[Attached file:")?
        .strip_suffix(']')?
        .trim();
    if inner.is_empty() {
        return None;
    }
    let (path_part, mime_part) = if let Some(paren_idx) = inner.rfind(" (")
        && inner.ends_with(')')
    {
        (
            inner[..paren_idx].trim(),
            Some(inner[paren_idx + 2..inner.len() - 1].trim()),
        )
    } else {
        (inner, None)
    };
    let label = label_from_uri(path_part);
    UserAttachment::new("file", label.as_deref(), mime_part)
}

/// Parses a single ACP content block (`image`, `audio`, `resource`, `resource_link`) into a
/// [`UserAttachment`].
#[must_use]
pub fn attachment_from_content_block(block: &Value) -> Option<UserAttachment> {
    let block_type = block.get("type").and_then(Value::as_str)?;
    match block_type {
        "image" => {
            let mime = block
                .get("mimeType")
                .or_else(|| block.get("mime_type"))
                .and_then(Value::as_str);
            let label = block
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| block.get("uri").and_then(Value::as_str))
                .and_then(label_from_uri);
            UserAttachment::new("image", label.as_deref(), mime)
        }
        "audio" => {
            let mime = block
                .get("mimeType")
                .or_else(|| block.get("mime_type"))
                .and_then(Value::as_str);
            let label = block.get("name").and_then(Value::as_str);
            UserAttachment::new("audio", label, mime)
        }
        "resource" => {
            let res = block.get("resource")?;
            let uri = res.get("uri").and_then(Value::as_str);
            let mime = res
                .get("mimeType")
                .or_else(|| res.get("mime_type"))
                .and_then(Value::as_str);
            let label = uri.and_then(label_from_uri);
            UserAttachment::new("file", label.as_deref(), mime)
        }
        "resource_link" => {
            let name = block.get("name").and_then(Value::as_str);
            let uri = block.get("uri").and_then(Value::as_str);
            let mime = block
                .get("mimeType")
                .or_else(|| block.get("mime_type"))
                .and_then(Value::as_str);
            let label = name
                .and_then(|n| sanitize_field(n, MAX_LABEL_BYTES))
                .or_else(|| uri.and_then(label_from_uri));
            UserAttachment::new("file", label.as_deref(), mime)
        }
        _ => None,
    }
}

/// Extracts all structured attachments from an ACP `session/prompt` `blocks` array, including
/// synthetic `[Attached file: ...]` notes embedded in text blocks.
#[must_use]
pub fn extract_attachments_from_blocks(blocks: &[Value]) -> Vec<UserAttachment> {
    let mut out = Vec::new();
    for block in blocks {
        if let Some(att) = attachment_from_content_block(block) {
            push_attachment(&mut out, Some(att));
        } else if block.get("type").and_then(Value::as_str) == Some("text")
            && let Some(text) = block.get("text").and_then(Value::as_str)
        {
            for line in text.lines() {
                if let Some(att) = parse_uploaded_file_note(line.trim()) {
                    push_attachment(&mut out, Some(att));
                }
            }
        }
    }
    out
}

/// Extracts both the backward-compatible display body and the full structured attachment list
/// from an inbound `session/prompt` or `_session/steering` `params` object.
#[must_use]
pub fn extract_prompt_body_and_attachments(params: &Value) -> (String, Vec<UserAttachment>) {
    let mut text_parts = Vec::new();
    let mut resource_parts = Vec::new();
    let mut attachments = Vec::new();
    let mut image_count = 0usize;
    let mut audio_count = 0usize;

    if let Some(blocks) = params.get("prompt").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(t) = block.get("text").and_then(Value::as_str)
                        && !t.trim().is_empty()
                    {
                        for line in t.lines() {
                            if let Some(att) = parse_uploaded_file_note(line.trim()) {
                                push_attachment(&mut attachments, Some(att));
                            }
                        }
                        text_parts.push(t.to_owned());
                    }
                }
                Some("image") => {
                    image_count += 1;
                    push_attachment(&mut attachments, attachment_from_content_block(block));
                }
                Some("audio") => {
                    audio_count += 1;
                    push_attachment(&mut attachments, attachment_from_content_block(block));
                }
                Some("resource") => {
                    push_attachment(&mut attachments, attachment_from_content_block(block));
                    if let Some(uri) = block
                        .get("resource")
                        .and_then(|r| r.get("uri"))
                        .and_then(Value::as_str)
                        .and_then(|u| sanitize_field(u, MAX_LABEL_BYTES * 2))
                    {
                        resource_parts.push(format!("[Attached {uri}]"));
                    }
                }
                Some("resource_link") => {
                    push_attachment(&mut attachments, attachment_from_content_block(block));
                    if let Some(uri) = block
                        .get("uri")
                        .and_then(Value::as_str)
                        .and_then(|u| sanitize_field(u, MAX_LABEL_BYTES * 2))
                    {
                        resource_parts.push(format!("[Attached {uri}]"));
                    }
                }
                _ => {}
            }
        }
    }

    text_parts.extend(resource_parts);
    let body = if !text_parts.is_empty() {
        text_parts.join("\n")
    } else if audio_count > 0 {
        "[Voice clip]".to_owned()
    } else if image_count == 1 {
        "[Image attached]".to_owned()
    } else if image_count > 1 {
        format!("[{image_count} images attached]")
    } else {
        String::new()
    };
    (body, attachments)
}

pub(crate) fn is_attachment_content_block(block: &Value) -> bool {
    attachment_from_content_block(block).is_some()
}

/// Extracts text or non-text attachment blocks from an ACP `user_message_chunk` `update` object.
#[must_use]
pub fn extract_user_chunk_contents(update: &Value) -> Vec<UserChunkContent> {
    let Some(content) = update.get("content") else {
        return Vec::new();
    };
    let blocks: &[Value] = match content {
        Value::Array(arr) => arr.as_slice(),
        single if single.is_object() => std::slice::from_ref(single),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut attachment_count = 0usize;
    let mut at_leading_edge = true;
    for block in blocks.iter().take(MAX_USER_ATTACHMENTS * 4) {
        if let Some(att) = attachment_from_content_block(block) {
            if attachment_count < MAX_USER_ATTACHMENTS {
                attachment_count += 1;
                out.push(UserChunkContent::Attachment(att));
            }
        } else if let Some(raw_text) = block.get("text").and_then(Value::as_str) {
            let text = if at_leading_edge {
                crate::user_harness_filter::strip_leading_harness_user_blocks(raw_text)
            } else {
                raw_text
            };
            if !text.is_empty() {
                at_leading_edge = false;
                out.push(UserChunkContent::Text(text.to_owned()));
                for line in text.lines() {
                    if attachment_count >= MAX_USER_ATTACHMENTS {
                        break;
                    }
                    if let Some(att) = parse_uploaded_file_note(line.trim()) {
                        attachment_count += 1;
                        out.push(UserChunkContent::Attachment(att));
                    }
                }
            }
        }
    }
    out
}

/// Serializes user attachments for `session_events.raw_json`, returning `None` when empty.
#[must_use]
pub fn encode_user_raw_json(attachments: &[UserAttachment]) -> Option<String> {
    if attachments.is_empty() {
        return None;
    }
    let bounded = &attachments[..attachments.len().min(MAX_USER_ATTACHMENTS)];
    serde_json::to_string(&json!({ "attachments": bounded })).ok()
}

/// Parses structured user attachments stored in `session_events.raw_json`.
#[must_use]
pub fn decode_user_raw_json(raw_json: Option<&str>) -> Vec<UserAttachment> {
    let Some(raw) = raw_json.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = val.get("attachments").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len().min(MAX_USER_ATTACHMENTS));
    for item in arr.iter().take(MAX_USER_ATTACHMENTS) {
        let Some(kind) = item.get("kind").and_then(Value::as_str) else {
            continue;
        };
        let label = item.get("label").and_then(Value::as_str);
        let mime = item
            .get("mime_type")
            .or_else(|| item.get("mimeType"))
            .and_then(Value::as_str);
        push_attachment(&mut out, UserAttachment::new(kind, label, mime));
    }
    out
}

/// Merges structured user attachment `raw_json` payloads while respecting `MAX_USER_ATTACHMENTS`.
#[must_use]
pub fn merge_user_raw_json(prev: Option<&str>, incoming: Option<&str>) -> Option<String> {
    let incoming = incoming?;
    let mut merged = decode_user_raw_json(prev);
    let extra = decode_user_raw_json(Some(incoming));
    if extra.is_empty() {
        return prev.map(str::to_owned);
    }
    for att in extra {
        if merged.len() >= MAX_USER_ATTACHMENTS {
            break;
        }
        merged.push(att);
    }
    encode_user_raw_json(&merged)
}

#[cfg(test)]
#[path = "user_attachments_tests.rs"]
mod tests;
