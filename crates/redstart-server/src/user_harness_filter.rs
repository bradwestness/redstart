//! Strips agent-harness `<system-reminder>` and `<system-notice>` blocks injected
//! into ACP `user_message_chunk` replay/live frames (e.g. `omp` MCP instruction
//! diffs, eval kernel notices, and background-job completion notices) without
//! altering normal user prose or unclosed tags.

use serde_json::Value;

use crate::user_attachments::is_attachment_content_block;

const HARNESS_USER_BLOCK_TAGS: &[&str] = &["system-reminder", "system-notice", "session_context"];
const MAX_HARNESS_OPEN_TAG_BYTES: usize = 256;

/// Outcome of sanitizing a `session/update` `user_message_chunk` payload in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserChunkSanitizeOutcome {
    Unchanged,
    Modified,
    DropEmpty,
}

/// Strips leading agent-harness `<system-reminder>` / `<system-notice>` blocks
/// from a user message, returning a borrowed subslice when untouched or stripped.
#[must_use]
pub fn strip_leading_harness_user_blocks(raw: &str) -> &str {
    let mut rest = raw;
    let mut stripped_any = false;
    loop {
        let trimmed = rest.trim_start();
        let Some((close_tag, after_open)) = match_harness_open_tag(trimmed) else {
            let candidate = if stripped_any { trimmed } else { raw };
            return if is_synthetic_function_response_only(candidate) {
                ""
            } else {
                candidate
            };
        };
        let Some(close_idx) = after_open.find(close_tag) else {
            let candidate = if stripped_any { trimmed } else { raw };
            return if is_synthetic_function_response_only(candidate) {
                ""
            } else {
                candidate
            };
        };
        rest = &after_open[close_idx + close_tag.len()..];
        stripped_any = true;
    }
}

/// Matches Gemini CLI's synthetic tool-result replay chunks consisting solely of one or more
/// `[Function Response: <tool_name>]` markers (with no normal user prose).
fn is_synthetic_function_response_only(raw: &str) -> bool {
    let mut rest = raw.trim();
    if rest.is_empty() {
        return false;
    }
    let mut count = 0usize;
    while !rest.is_empty() {
        let Some(after_prefix) = rest.strip_prefix("[Function Response:") else {
            return false;
        };
        let Some(close_idx) = after_prefix.find(']') else {
            return false;
        };
        let inner = &after_prefix[..close_idx];
        if inner.trim().is_empty() || inner.contains('\n') || inner.contains('[') {
            return false;
        }
        count += 1;
        rest = after_prefix[close_idx + 1..].trim_start();
    }
    count > 0
}

fn match_harness_open_tag(s: &str) -> Option<(&'static str, &str)> {
    for &tag in HARNESS_USER_BLOCK_TAGS {
        let Some(after_name) = s.strip_prefix('<').and_then(|t| t.strip_prefix(tag)) else {
            continue;
        };
        let next = after_name.as_bytes().first().copied()?;
        if next != b'>' && !next.is_ascii_whitespace() {
            continue;
        }
        let search_cap = after_name.len().min(MAX_HARNESS_OPEN_TAG_BYTES);
        let gt_idx = after_name.as_bytes()[..search_cap]
            .iter()
            .position(|&b| b == b'>')?;
        if after_name.as_bytes()[..gt_idx].contains(&b'<') {
            return None;
        }
        let close_tag = match tag {
            "system-reminder" => "</system-reminder>",
            "system-notice" => "</system-notice>",
            _ => "</session_context>",
        };
        return Some((close_tag, &after_name[gt_idx + 1..]));
    }
    None
}

/// Sanitizes an ACP `user_message_chunk` `update` object in place, stripping leading
/// harness blocks from leading text content and dropping harness-only text blocks.
pub fn sanitize_user_message_chunk_update(update: &mut Value) -> UserChunkSanitizeOutcome {
    let Some(content) = update.get_mut("content") else {
        return UserChunkSanitizeOutcome::Unchanged;
    };
    match content {
        Value::Object(obj) => sanitize_single_block_object(obj),
        Value::Array(arr) => sanitize_block_array(arr),
        _ => UserChunkSanitizeOutcome::Unchanged,
    }
}

fn sanitize_single_block_object(
    obj: &mut serde_json::Map<String, Value>,
) -> UserChunkSanitizeOutcome {
    if obj
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t != "text")
    {
        return UserChunkSanitizeOutcome::Unchanged;
    }
    let Some(Value::String(text)) = obj.get_mut("text") else {
        return UserChunkSanitizeOutcome::Unchanged;
    };
    let cleaned = strip_leading_harness_user_blocks(text);
    if cleaned.len() == text.len() {
        return UserChunkSanitizeOutcome::Unchanged;
    }
    if cleaned.is_empty() {
        return UserChunkSanitizeOutcome::DropEmpty;
    }
    *text = cleaned.to_owned();
    UserChunkSanitizeOutcome::Modified
}

fn sanitize_block_array(arr: &mut Vec<Value>) -> UserChunkSanitizeOutcome {
    let mut at_leading_edge = true;
    let mut modified = false;
    let mut kept = Vec::with_capacity(arr.len());
    for mut block in std::mem::take(arr) {
        if at_leading_edge
            && !is_attachment_content_block(&block)
            && let Some(Value::String(text)) = block.get_mut("text")
        {
            let cleaned = strip_leading_harness_user_blocks(text);
            if cleaned.len() != text.len() {
                modified = true;
                if cleaned.is_empty() {
                    continue;
                }
                *text = cleaned.to_owned();
            }
            if !text.is_empty() {
                at_leading_edge = false;
            }
        }
        kept.push(block);
    }
    if !modified {
        *arr = kept;
        return UserChunkSanitizeOutcome::Unchanged;
    }
    if kept.is_empty() {
        return UserChunkSanitizeOutcome::DropEmpty;
    }
    *arr = kept;
    UserChunkSanitizeOutcome::Modified
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::agent_canonical::CanonicalSessionTracker;
    use crate::agent_canonical_dispatch::CanonicalStdoutAction;
    use crate::db::PersistedSessionEvent;
    use crate::session_reconcile::persisted_event_to_snapshot_item;
    use crate::session_replay::ReplayAccumulator;
    use crate::user_attachments::{UserChunkContent, extract_user_chunk_contents};

    #[test]
    fn strips_single_and_stacked_leading_harness_blocks() {
        let raw = "<system-reminder>\nToday: 2026-12-10\n</system-reminder><system-notice id=\"mcp-instructions\">\n### redstart-server\nUse `save_schedule`\n</system-notice>can you send the dev build?";
        assert_eq!(
            strip_leading_harness_user_blocks(raw),
            "can you send the dev build?"
        );

        let notice_only =
            "<system-notice>\nBackground job cargo-build completed.\n</system-notice>\n";
        assert_eq!(strip_leading_harness_user_blocks(notice_only), "");
    }

    #[test]
    fn preserves_normal_prose_unclosed_tags_and_similar_tag_names() {
        let prose = "Please strip <system-reminder>foo</system-reminder> from replay.";
        assert_eq!(strip_leading_harness_user_blocks(prose), prose);

        let unclosed = "<system-reminder>never closed";
        assert_eq!(strip_leading_harness_user_blocks(unclosed), unclosed);

        let similar = "<system-notice-custom>keep me</system-notice-custom>";
        assert_eq!(strip_leading_harness_user_blocks(similar), similar);

        // Multi-byte UTF-8 inside an oversized open tag must never panic.
        let wide_attr = format!(
            "<system-notice id=\"{}\">x</system-notice>hi",
            "é".repeat(200)
        );
        assert_eq!(strip_leading_harness_user_blocks(&wide_attr), wide_attr);
    }

    #[test]
    fn canonical_dispatch_drops_notice_only_and_rewrites_prefixed_user_chunks() {
        let tracker = CanonicalSessionTracker::new("omp --acp", None);
        let notice_only = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "<system-notice>\nDone\n</system-notice>" }
                }
            }
        });
        assert_eq!(
            tracker.process_stdout_line(notice_only.to_string(), true),
            CanonicalStdoutAction::Drop
        );

        let prefixed = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-1",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": [
                        { "type": "image", "mimeType": "image/png", "data": "AAAA" },
                        { "type": "text", "text": "<system-reminder>state</system-reminder>check screenshot" }
                    ]
                }
            }
        });
        match tracker.process_stdout_line(prefixed.to_string(), true) {
            CanonicalStdoutAction::Forward(rewritten) => {
                let v: Value = serde_json::from_str(&rewritten).unwrap();
                assert_eq!(
                    v["params"]["update"]["content"][1]["text"].as_str(),
                    Some("check screenshot")
                );
                assert_eq!(
                    v["params"]["update"]["content"][0]["type"].as_str(),
                    Some("image")
                );
            }
            other => panic!("expected rewritten Forward, got {other:?}"),
        }
    }

    #[test]
    fn replay_and_persisted_snapshot_drop_notice_only_without_clearing_plan() {
        let mut acc = ReplayAccumulator::default();
        acc.observe_update(
            "s-1",
            &json!({
                "method": "session/update",
                "params": {
                    "sessionId": "s-1",
                    "update": {
                        "sessionUpdate": "plan",
                        "entries": [{ "content": "Ship fix", "status": "in_progress" }]
                    }
                }
            }),
        );
        acc.observe_update(
            "s-1",
            &json!({
                "method": "session/update",
                "params": {
                    "sessionId": "s-1",
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "content": { "type": "text", "text": "<system-reminder>5 todos open</system-reminder>" }
                    }
                }
            }),
        );
        assert_eq!(acc.plan.len(), 1);
        assert_eq!(acc.into_items().len(), 0);

        let chunks = extract_user_chunk_contents(&json!({
            "content": [
                { "type": "text", "text": "<system-notice>bg done</system-notice>" },
                { "type": "text", "text": "actual prompt" }
            ]
        }));
        assert!(matches!(chunks.as_slice(), [UserChunkContent::Text(t)] if t == "actual prompt"));

        let persisted_notice = PersistedSessionEvent {
            item_key: "u1".to_owned(),
            kind: "user".to_owned(),
            thought: String::new(),
            body: "<system-notice>\nBackground job completed.\n</system-notice>".to_owned(),
            tool_call_id: None,
            title: None,
            tool_kind: None,
            status: None,
            raw_json: None,
            updated_at: 0,
        };
        assert!(persisted_event_to_snapshot_item(&persisted_notice).is_none());

        let persisted_prefixed = PersistedSessionEvent {
            body: "<system-reminder>ctx</system-reminder>fix parser".to_owned(),
            ..persisted_notice
        };
        let item = persisted_event_to_snapshot_item(&persisted_prefixed).unwrap();
        assert_eq!(item.body, "fix parser");
    }

    #[test]
    fn strips_gemini_session_context_and_drops_synthetic_function_response_chunks() {
        let ctx = "<session_context>\nThis is the Gemini CLI.\n</session_context>\n";
        assert_eq!(strip_leading_harness_user_blocks(ctx), "");

        let ctx_plus_prompt = "<session_context>\nEnv info\n</session_context>\nFix the bug";
        assert_eq!(
            strip_leading_harness_user_blocks(ctx_plus_prompt),
            "Fix the bug"
        );

        assert_eq!(
            strip_leading_harness_user_blocks(
                "[Function Response: update_topic][Function Response: read_file]"
            ),
            ""
        );
        assert_eq!(
            strip_leading_harness_user_blocks("  [Function Response: run_shell_command]  "),
            ""
        );

        // Real user prose mentioning `[Function Response: ...]` must never be stripped.
        let prose = "Why did Gemini emit [Function Response: read_file] here?";
        assert_eq!(strip_leading_harness_user_blocks(prose), prose);
        let trailing = "[Function Response: read_file] please explain this";
        assert_eq!(strip_leading_harness_user_blocks(trailing), trailing);
    }
}
