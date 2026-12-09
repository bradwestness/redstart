use serde_json::json;

use super::*;
use crate::db_types::PersistedSessionEvent;
use crate::session_reconcile::{SnapshotItem, reconcile_timeline_items, user_item};

fn persisted_user(key: &str, body: &str, raw_json: Option<String>) -> PersistedSessionEvent {
    PersistedSessionEvent {
        item_key: key.to_owned(),
        kind: "user".to_owned(),
        tool_call_id: None,
        title: None,
        tool_kind: None,
        status: None,
        thought: String::new(),
        body: body.to_owned(),
        raw_json,
        updated_at: 100,
    }
}

#[test]
fn extracts_images_audio_resources_and_uploaded_file_notes_alongside_text() {
    let params = json!({
        "sessionId": "s-1",
        "prompt": [
            { "type": "image", "mimeType": "image/png", "data": "AAAA" },
            { "type": "audio", "mimeType": "audio/webm", "data": "BBBB" },
            {
                "type": "resource",
                "resource": {
                    "uri": "attachment://my%20notes.md",
                    "mimeType": "text/markdown",
                    "text": "# hi"
                }
            },
            {
                "type": "text",
                "text": "Check this screenshot\n[Attached file: .redstart/uploads/report.pdf (application/pdf)]"
            }
        ]
    });
    let (body, atts) = extract_prompt_body_and_attachments(&params);
    assert!(body.starts_with("Check this screenshot"));
    assert!(body.contains("[Attached attachment://my%20notes.md]"));
    assert_eq!(atts.len(), 4);
    assert_eq!(atts[0].kind, "image");
    assert_eq!(atts[0].mime_type.as_deref(), Some("image/png"));
    assert_eq!(atts[1].kind, "audio");
    assert_eq!(atts[2].kind, "file");
    assert_eq!(atts[2].label.as_deref(), Some("my notes.md"));
    assert_eq!(atts[3].kind, "file");
    assert_eq!(atts[3].label.as_deref(), Some("report.pdf"));
    assert_eq!(atts[3].mime_type.as_deref(), Some("application/pdf"));
}

#[test]
fn raw_json_roundtrip_and_merge_respect_bounds() {
    let first = vec![
        UserAttachment::new("image", None, Some("image/png")).unwrap(),
        UserAttachment::new("file", Some("a.rs\n\t"), Some("text/plain")).unwrap(),
    ];
    let encoded = encode_user_raw_json(&first).expect("encoded");
    let decoded = decode_user_raw_json(Some(&encoded));
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[1].label.as_deref(), Some("a.rs"));

    let extra: Vec<UserAttachment> = (0..40)
        .filter_map(|i| UserAttachment::new("image", Some(&format!("p{i}.png")), None))
        .collect();
    let extra_json = encode_user_raw_json(&extra).expect("extra");
    let merged = merge_user_raw_json(Some(&encoded), Some(&extra_json)).expect("merged");
    assert_eq!(
        decode_user_raw_json(Some(&merged)).len(),
        MAX_USER_ATTACHMENTS
    );
}

#[test]
fn infer_legacy_attachments_handles_old_rows_and_inline_suffix() {
    let img_only = infer_legacy_attachments("[Image attached]");
    assert_eq!(img_only.len(), 1);
    assert_eq!(img_only[0].kind, "image");

    let multi = infer_legacy_attachments("[3 images attached]");
    assert_eq!(multi.len(), 3);

    let inline = infer_legacy_attachments("Does Android support dots?[Image attached]");
    assert_eq!(inline.len(), 1);
    assert_eq!(inline[0].kind, "image");
    assert_eq!(
        strip_attachment_trailers("Does Android support dots?[Image attached]"),
        "Does Android support dots?"
    );

    let voice = infer_legacy_attachments("[Voice clip · 5s]");
    assert_eq!(voice.len(), 1);
    assert_eq!(voice[0].kind, "audio");

    let files = infer_legacy_attachments(
        "Review these\n[Attached file:///home/user/main.rs]\n[Attached file: .redstart/uploads/spec.pdf (application/pdf)]",
    );
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].label.as_deref(), Some("main.rs"));
    assert_eq!(files[1].label.as_deref(), Some("spec.pdf"));
    assert_eq!(
        strip_attachment_trailers(
            "Review these\n[Attached file:///home/user/main.rs]\n[Attached file: .redstart/uploads/spec.pdf (application/pdf)]"
        ),
        "Review these"
    );
}

#[test]
fn reconcile_enriches_earlier_user_turns_beyond_tail_anchor_window() {
    // 10 turns (> 6-item tail window): turn 1 had a screenshot that ACP replay omitted.
    let mut replayed: Vec<SnapshotItem> = Vec::new();
    let mut persisted: Vec<PersistedSessionEvent> = Vec::new();
    for i in 0..8 {
        let prompt = format!("Prompt number {i}");
        let reply = format!("Reply number {i}");
        replayed.push(user_item(format!("rep-u-{i}"), prompt.clone()));
        replayed.push(SnapshotItem {
            id: format!("rep-a-{i}"),
            kind: "agent".to_owned(),
            body: reply.clone(),
            ..Default::default()
        });
        let raw = if i == 0 || i == 3 {
            encode_user_raw_json(&[UserAttachment::new("image", None, Some("image/png")).unwrap()])
        } else {
            None
        };
        persisted.push(persisted_user(&format!("u-{i}"), &prompt, raw));
        persisted.push(PersistedSessionEvent {
            item_key: format!("a-{i}"),
            kind: "agent".to_owned(),
            tool_call_id: None,
            title: None,
            tool_kind: None,
            status: None,
            thought: String::new(),
            body: reply,
            raw_json: None,
            updated_at: 100,
        });
    }

    let merged = reconcile_timeline_items(&replayed, &persisted, false);
    let users: Vec<&SnapshotItem> = merged.iter().filter(|i| i.kind == "user").collect();
    assert_eq!(users.len(), 8);
    assert_eq!(users[0].attachments.len(), 1);
    assert_eq!(users[0].attachments[0].kind, "image");
    assert_eq!(users[1].attachments.len(), 0);
    assert_eq!(users[3].attachments.len(), 1);
    assert_eq!(users[7].attachments.len(), 0);
}

#[test]
fn windowed_replay_beyond_lookahead_and_sanitization_edge_cases() {
    // Persisted has 30 turns; replay only starts at turn 22 (> USER_RECONCILE_LOOKAHEAD = 16).
    let mut persisted: Vec<PersistedSessionEvent> = Vec::new();
    let mut replayed: Vec<SnapshotItem> = Vec::new();
    for i in 0..30 {
        let prompt = format!("Turn prompt #{i}");
        let raw = if i == 22 || i == 27 {
            encode_user_raw_json(&[UserAttachment::new("image", None, Some("image/png")).unwrap()])
        } else {
            None
        };
        persisted.push(persisted_user(&format!("u-{i}"), &prompt, raw));
        if i >= 22 {
            replayed.push(user_item(format!("rep-u-{i}"), prompt));
        }
    }
    let merged = reconcile_timeline_items(&replayed, &persisted, false);
    assert_eq!(merged.len(), 8);
    assert_eq!(merged[0].attachments.len(), 1);
    assert_eq!(merged[5].attachments.len(), 1);
    assert_eq!(merged[1].attachments.len(), 0);

    // Root-only URIs, blank [Attached   ], and generic queue markers.
    assert_eq!(label_from_uri("/"), None);
    assert_eq!(label_from_uri("file:///"), None);
    assert_eq!(infer_legacy_attachments("[Attached   ]").len(), 0);
    assert_eq!(strip_attachment_trailers("[1 attachment]"), "");
    assert_eq!(strip_attachment_trailers("[3 attachments]"), "");

    // Attachment-only turns of different kinds must not match each other.
    let mut img_only = user_item("u-img".to_owned(), String::new());
    img_only
        .attachments
        .push(UserAttachment::new("image", None, None).unwrap());
    let mut file_only = user_item("u-file".to_owned(), String::new());
    file_only
        .attachments
        .push(UserAttachment::new("file", Some("a.rs"), None).unwrap());
    assert!(!user_items_match(&img_only, &file_only));

    // extract_user_chunk_contents bounds huge untrusted arrays.
    let huge: Vec<serde_json::Value> = (0..100)
        .map(|_| json!({ "type": "image", "mimeType": "image/png" }))
        .collect();
    let chunks = extract_user_chunk_contents(&json!({ "content": huge }));
    assert_eq!(chunks.len(), MAX_USER_ATTACHMENTS);
}

#[test]
fn mixed_image_and_uploaded_file_user_chunk_preserves_uploaded_file() {
    let update = json!({
        "content": [
            { "type": "image", "mimeType": "image/png", "data": "AAAA" },
            {
                "type": "text",
                "text": "Review this\n[Attached file: .redstart/uploads/report.pdf (application/pdf)]"
            }
        ]
    });
    let chunks = extract_user_chunk_contents(&update);
    let atts: Vec<&UserAttachment> = chunks
        .iter()
        .filter_map(|c| match c {
            UserChunkContent::Attachment(a) => Some(a),
            UserChunkContent::Text(_) => None,
        })
        .collect();
    assert_eq!(atts.len(), 2);
    assert_eq!(atts[0].kind, "image");
    assert_eq!(atts[1].kind, "file");
    assert_eq!(atts[1].label.as_deref(), Some("report.pdf"));
    assert_eq!(atts[1].mime_type.as_deref(), Some("application/pdf"));
}

#[test]
fn replay_exceeding_sqlite_window_does_not_steal_attachments_from_later_turns() {
    // Replay has 60 turns (0..60); SQLite window only holds the latest 50 turns (10..60).
    // Turn 0 and Turn 58 share the common prompt "continue", while Turn 58 and Turn 20 carry attachments.
    let mut replayed: Vec<SnapshotItem> = Vec::new();
    let mut persisted: Vec<PersistedSessionEvent> = Vec::new();
    for i in 0..60 {
        let prompt = if i == 0 || i == 58 {
            "continue".to_owned()
        } else {
            format!("Turn prompt #{i}")
        };
        replayed.push(user_item(format!("rep-u-{i}"), prompt.clone()));
        replayed.push(SnapshotItem {
            id: format!("rep-a-{i}"),
            kind: "agent".to_owned(),
            body: format!("Reply #{i}"),
            ..Default::default()
        });
        if i >= 10 {
            let raw = if i == 20 || i == 58 {
                encode_user_raw_json(&[UserAttachment::new(
                    "file",
                    Some(&format!("turn-{i}.pdf")),
                    Some("application/pdf"),
                )
                .unwrap()])
            } else {
                None
            };
            persisted.push(persisted_user(&format!("u-{i}"), &prompt, raw));
            persisted.push(PersistedSessionEvent {
                item_key: format!("a-{i}"),
                kind: "agent".to_owned(),
                tool_call_id: None,
                title: None,
                tool_kind: None,
                status: None,
                thought: String::new(),
                body: format!("Reply #{i}"),
                raw_json: None,
                updated_at: 100,
            });
        }
    }

    let merged = reconcile_timeline_items(&replayed, &persisted, false);
    let users: Vec<&SnapshotItem> = merged.iter().filter(|i| i.kind == "user").collect();
    assert_eq!(users.len(), 60);
    // Turn 0 is outside SQLite's 50-turn window and must NOT steal Turn 58's attachment.
    assert_eq!(users[0].attachments.len(), 0);
    // Turns 20 and 58 inside SQLite's window must retain their exact attachments.
    assert_eq!(users[20].attachments.len(), 1);
    assert_eq!(
        users[20].attachments[0].label.as_deref(),
        Some("turn-20.pdf")
    );
    assert_eq!(users[58].attachments.len(), 1);
    assert_eq!(
        users[58].attachments[0].label.as_deref(),
        Some("turn-58.pdf")
    );
}
