use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::oneshot;

use super::*;
use crate::{PendingRpcKind, PendingState, PermissionIdState};

#[test]
fn unmatched_string_id_responses_emit_turn_finished_and_no_protocol_error() {
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let perm_ids: PermissionIdMap = Arc::new(StdMutex::new(PermissionIdState::new()));

    // Host-queued prompt completion with string id and sessionId emits TurnFinished cleanly.
    let frame = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","id":"qprompt-1-0","result":{"stopReason":"end_turn","sessionId":"s-1"}}"#,
        &pending,
        &perm_ids,
    );
    assert_eq!(frame.events.len(), 1);
    assert!(matches!(
        &frame.events[0],
        RedstartEvent::TurnFinished { session_id, stop_reason }
            if session_id == "s-1" && stop_reason.as_deref() == Some("end_turn")
    ));

    // Host-queued or background string-id JSON-RPC error MUST NOT emit spurious ProtocolError.
    let err_frame = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","id":"qprompt-1-1","error":{"code":-32000,"message":"busy"}}"#,
        &pending,
        &perm_ids,
    );
    assert_eq!(err_frame.events, Vec::<RedstartEvent>::new());
}

#[test]
fn unmatched_responses_without_session_id_are_ignored() {
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let perm_ids: PermissionIdMap = Arc::new(StdMutex::new(PermissionIdState::new()));

    let frame = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","id":999,"result":{"stopReason":"end_turn","usage":{"inputTokens":200,"totalTokens":300}}}"#,
        &pending,
        &perm_ids,
    );
    assert!(
        frame.events.is_empty(),
        "expected no events for unscoped unmatched response, got {:?}",
        frame.events
    );

    let blank_frame = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","id":1000,"result":{"stopReason":"end_turn","sessionId":"   "}}"#,
        &pending,
        &perm_ids,
    );
    assert_eq!(blank_frame.events, Vec::<RedstartEvent>::new());
}

#[test]
fn string_id_permission_request_maps_and_resolves_via_interactive_resolved() {
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let perm_ids: PermissionIdMap = Arc::new(StdMutex::new(PermissionIdState::new()));
    let req_frame = r#"{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"title":"Run command"},"options":[{"optionId":"allow_once","name":"Allow"}]}}"#;

    let evs1 = handle_inbound_frame(req_frame, &pending, &perm_ids).events;
    let evs2 = handle_inbound_frame(req_frame, &pending, &perm_ids).events;
    let RedstartEvent::PermissionRequest {
        request_id: id1,
        request_id_json: raw1,
        ..
    } = &evs1[0]
    else {
        panic!("expected PermissionRequest, got {evs1:?}");
    };
    let RedstartEvent::PermissionRequest {
        request_id: id2,
        request_id_json: raw2,
        ..
    } = &evs2[0]
    else {
        panic!("expected PermissionRequest, got {evs2:?}");
    };
    assert_eq!(id1, id2, "replayed string id should map to same handle");
    assert_eq!(raw1, "\"perm-1\"");
    assert_eq!(raw2, "\"perm-1\"");
    assert_eq!(
        perm_ids
            .lock()
            .expect("lock")
            .lookup_raw_id(*id1)
            .as_deref(),
        Some("\"perm-1\"")
    );

    // Remote resolution via `_redstart_interactive_resolved` maps back to synthetic handle and removes it.
    let resolved_frame = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_interactive_resolved","kind":"permission","requestId":"perm-1","elicitationId":null}}}"#;
    let resolved = handle_inbound_frame(resolved_frame, &pending, &perm_ids).events;
    assert_eq!(
        resolved,
        vec![RedstartEvent::InteractiveResolved {
            session_id: "s-1".to_owned(),
            kind: "permission".to_owned(),
            request_id: Some(*id1),
            request_id_json: "\"perm-1\"".to_owned(),
            elicitation_id: None,
        }]
    );
    assert!(
        perm_ids.lock().expect("lock").lookup_raw_id(*id1).is_none(),
        "resolved permission handle must be removed from PermissionIdState"
    );

    // Elicitation resolution preserves elicitationId and does not fabricate a permission request_id.
    let elic_resolved = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"_redstart_interactive_resolved","kind":"elicitation","requestId":"el-9","elicitationId":"eid-9"}}}"#,
        &pending,
        &perm_ids,
    )
    .events;
    assert_eq!(
        elic_resolved,
        vec![RedstartEvent::InteractiveResolved {
            session_id: "s-1".to_owned(),
            kind: "elicitation".to_owned(),
            request_id: None,
            request_id_json: "\"el-9\"".to_owned(),
            elicitation_id: Some("eid-9".to_owned()),
        }]
    );
}

#[test]
fn user_message_chunk_array_and_non_text_never_leak_to_raw_notification() {
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let perm_ids: PermissionIdMap = Arc::new(StdMutex::new(PermissionIdState::new()));

    let big_b64 = "Z".repeat(20_000);
    let img_frame = format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-1","update":{{"sessionUpdate":"user_message_chunk","content":{{"type":"image","mimeType":"image/png","data":"{big_b64}"}}}}}}}}"#
    );
    let evs = handle_inbound_frame(&img_frame, &pending, &perm_ids).events;
    assert_eq!(
        evs,
        vec![RedstartEvent::UserTextDelta {
            session_id: "s-1".to_owned(),
            text: "[Image attached]".to_owned(),
        }]
    );

    // Empty/unknown user_message_chunk is swallowed cleanly (no RawNotification).
    let unknown_frame = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"user_message_chunk","content":{"type":"binary_blob","data":"SECRET_BASE64"}}}}"#;
    let empty_evs = handle_inbound_frame(unknown_frame, &pending, &perm_ids).events;
    assert!(
        empty_evs.is_empty(),
        "unknown user_message_chunk must not fall through to RawNotification: {empty_evs:?}"
    );
}

#[test]
fn matched_prompt_response_emits_scoped_usage_and_turn_finished_synchronously() {
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let perm_ids: PermissionIdMap = Arc::new(StdMutex::new(PermissionIdState::new()));
    let (tx, _rx) = oneshot::channel();
    pending
        .lock()
        .expect("lock")
        .insert(
            77,
            tx,
            PendingRpcKind::Prompt {
                session_id: "s-prompt".to_owned(),
            },
        )
        .expect("insert");

    let frame = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","id":77,"result":{"stopReason":"end_turn","usage":{"inputTokens":120,"outputTokens":30,"totalTokens":150}}}"#,
        &pending,
        &perm_ids,
    );
    assert!(frame.reply.is_some());
    assert_eq!(frame.events.len(), 2);
    assert!(matches!(
        &frame.events[0],
        RedstartEvent::UsageUpdated {
            session_id: Some(sid),
            used_tokens: 150,
            ..
        } if sid == "s-prompt"
    ));
    assert!(matches!(
        &frame.events[1],
        RedstartEvent::TurnFinished {
            session_id,
            stop_reason: Some(reason),
        } if session_id == "s-prompt" && reason == "end_turn"
    ));
}

#[test]
fn usage_and_config_notifications_carry_session_id_except_account_rate_limits() {
    let pending: PendingMap = Arc::new(StdMutex::new(PendingState::new()));
    let perm_ids: PermissionIdMap = Arc::new(StdMutex::new(PermissionIdState::new()));

    let sess_usage = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-a","update":{"sessionUpdate":"usage_update","used":500,"size":10000}}}"#,
        &pending,
        &perm_ids,
    )
    .events;
    assert!(matches!(
        &sess_usage[..],
        [RedstartEvent::UsageUpdated { session_id: Some(sid), used_tokens: 500, .. }] if sid == "s-a"
    ));

    let acct_usage = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":1,"status":"allowed"}}}}"#,
        &pending,
        &perm_ids,
    )
    .events;
    assert!(matches!(
        &acct_usage[..],
        [RedstartEvent::UsageUpdated { session_id: None, rate_limit_utilization: Some(u), .. }]
            if (*u - 0.01).abs() < 1e-9
    ));

    let cfg = handle_inbound_frame(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-b","update":{"sessionUpdate":"config_option_update","configOptions":[{"id":"mode","name":"Mode","currentValue":"code","options":[{"value":"code","name":"Code"}]}]}}}"#,
        &pending,
        &perm_ids,
    )
    .events;
    assert!(matches!(
        &cfg[..],
        [RedstartEvent::ConfigOptionsUpdated { session_id: Some(sid), options }]
            if sid == "s-b" && options.len() == 1
    ));
}
