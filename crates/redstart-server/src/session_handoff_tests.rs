use super::*;

#[test]
fn handoff_seed_prompt_keeps_newest_turns_in_order_and_bounds_user_note() {
    let mut events = Vec::new();
    for i in 0..40 {
        let body = format!("turn-{i:02}-{}", "x".repeat(1500));
        events.push(PersistedSessionEvent {
            item_key: format!("k-{i}"),
            kind: if i % 2 == 0 {
                "user".to_owned()
            } else {
                "agent".to_owned()
            },
            tool_call_id: None,
            title: None,
            tool_kind: None,
            status: None,
            thought: String::new(),
            body,
            raw_json: None,
            updated_at: i,
        });
    }
    let huge_note = "N".repeat(MAX_HANDOFF_NOTE_BYTES * 3);
    let prompt = build_handoff_seed_prompt(
        "sess-src",
        "claude",
        "Big Session",
        "/tmp/repo",
        &events,
        30,
        "## main",
        Some(&huge_note),
    );
    assert!(
        prompt.len() <= MAX_HANDOFF_PROMPT_BYTES,
        "prompt length {} exceeded MAX_HANDOFF_PROMPT_BYTES ({MAX_HANDOFF_PROMPT_BYTES})",
        prompt.len()
    );
    assert!(prompt.contains("turn-39-"), "newest turn must be preserved");
    assert!(
        prompt.contains("turn-38-"),
        "second newest turn must be preserved"
    );
    assert!(
        !prompt.contains("turn-00-"),
        "oldest turns must be trimmed first"
    );
    let pos_38 = prompt.find("turn-38-").expect("turn-38 present");
    let pos_39 = prompt.find("turn-39-").expect("turn-39 present");
    assert!(
        pos_38 < pos_39,
        "retained turns must stay in chronological order"
    );
}
