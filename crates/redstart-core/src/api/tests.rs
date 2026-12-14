//! Unit and local loopback HTTP integration tests for the typed `api/` clients & parsers.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::routing::{delete, get, post};
use axum::{Json, Router, http::StatusCode};
use serde_json::json;

use super::*;
use crate::types::{PromptAudioAttachment, PromptImageAttachment, PromptResourceAttachment};

#[test]
fn sanitizes_pua_session_titles_and_parses_session_catalog_and_snapshot() {
    assert_eq!(
        core_sanitize_session_title(Some("\u{E0B0} \u{F012} Fix auth".to_owned())).as_deref(),
        Some("Fix auth")
    );
    assert_eq!(
        core_sanitize_session_title(Some("\u{E0B0}".to_owned())).as_deref(),
        Some("\u{E0B0}")
    );
    assert_eq!(core_sanitize_session_title(Some("   ".to_owned())), None);

    let catalog_raw = json!({
        "agent_id": "claude",
        "catalog_rev": 42,
        "sessions": [{
            "session_id": "s-1",
            "title": "\u{E0A0} Main task",
            "cwd": "/repo",
            "pinned": true,
            "archived": false,
            "updated_at": 1_700_000_000,
            "session_role": "primary",
            "live_state": "live_local",
            "message_count": 4,
            "revision_count": 2,
            "active_turn": { "agent_id": "claude", "label": "Thinking…", "started_at": 100 }
        }],
        "active_turns": [
            { "agent_id": "claude", "session_id": "s-2", "label": "Running tests…", "started_at": 200 }
        ]
    })
    .to_string();
    let cat = core_parse_session_catalog(&catalog_raw).expect("catalog");
    assert_eq!(cat.agent_id, "claude");
    assert_eq!(cat.catalog_rev, 42);
    assert_eq!(cat.sessions.len(), 1);
    assert_eq!(cat.sessions[0].title.as_deref(), Some("Main task"));
    assert!(cat.sessions[0].pinned);
    assert_eq!(cat.sessions[0].message_count, Some(4));
    assert_eq!(cat.sessions[0].revision_count, Some(2));
    assert_eq!(cat.active_turns.len(), 1);
    assert_eq!(cat.active_turns[0].session_id, "s-2");

    let snap_raw = json!({
        "session_id": "s-1",
        "cwd": "/repo",
        "loaded_from_agent": true,
        "short_circuited": false,
        "replay_seq": 9,
        "catalog_rev": 43,
        "items": [
            { "kind": "user", "id": "u-1", "body": "Hi", "attachments": [{"kind": "image", "name": "a.png"}] },
            { "kind": "agent", "id": "a-1", "body": "Hello", "thought": "thinking" },
            { "kind": "tool", "id": "t-1", "tool_call_id": "tc-1", "title": "Bash", "status": "completed", "detail": "ok" }
        ],
        "pending_permissions": [{ "id": 7, "params": { "toolCall": { "title": "Run" } } }],
        "plan": [{ "content": "Step 1", "status": "in_progress" }],
        "config_options": [{
            "id": "model",
            "name": "Model",
            "currentValue": "sonnet",
            "options": [{ "value": "sonnet", "name": "Sonnet" }]
        }],
        "available_commands": [{ "name": "compact", "description": "Compact context" }],
        "usage": { "used": 1000, "size": 200_000 }
    })
    .to_string();
    let snap = core_parse_session_snapshot(&snap_raw, "fallback").expect("snapshot");
    assert_eq!(snap.session_id, "s-1");
    assert_eq!(snap.catalog_rev, 43);
    assert_eq!(snap.replay_seq, 9);
    assert_eq!(snap.items.len(), 3);
    assert!(snap.items[0].attachments_json.is_some());
    assert_eq!(snap.items[1].thought, "thinking");
    assert_eq!(snap.items[2].tool_call_id.as_deref(), Some("tc-1"));
    assert_eq!(snap.pending_permissions_json.len(), 1);
    assert_eq!(snap.plan.len(), 1);
    assert_eq!(snap.config_options.len(), 1);
    assert_eq!(snap.available_commands[0].name, "/compact");
    assert_eq!(snap.usage.expect("usage").used_tokens, Some(1000));
}

#[test]
fn parses_fleet_menu_manifest_and_filters_unsafe_tailnet_peers() {
    let fleet_raw = json!({
        "self_host_id": "h1",
        "self_host_name": "bazzite",
        "catalog_rev": 11,
        "hosts": [{ "host_id": "h1", "host_name": "bazzite", "is_self": true, "reachable": true }],
        "agents": [{ "id": "claude", "label": "Claude Code" }],
        "sessions": [{
            "host_id": "h1", "host_name": "bazzite", "is_self": true,
            "agent_id": "claude", "session_id": "s-1", "title": "Work", "pinned": true,
            "active_turn": { "label": "Responding…" }
        }],
        "errors": [{ "host_id": "h2", "host_name": "gpu-box", "error": "timeout" }]
    })
    .to_string();
    let fleet = core_parse_fleet_sessions(&fleet_raw).expect("fleet");
    assert_eq!(fleet.catalog_rev, 11);
    assert!(!fleet.has_multiple_hosts);
    assert_eq!(
        fleet.sessions[0].active_turn_label.as_deref(),
        Some("Responding…")
    );
    assert_eq!(fleet.errors.len(), 1);

    let manifest_raw = json!({
        "host_id": "h1",
        "host_name": "bazzite",
        "role": "workstation",
        "tailscale_auth_mode": "tailscale",
        "tailscale_auth_active": true,
        "tailscale_tags": ["tag:dev", " "],
        "caller": {
            "auth_kind": "tailscale_owner",
            "login": "brad@example.com",
            "node_name": "null",
            "capabilities": ["sessions", "fleet_exec"]
        }
    })
    .to_string();
    let manifest = core_parse_host_manifest(&manifest_raw).expect("manifest");
    assert_eq!(manifest.tailscale_tags, vec!["tag:dev"]);
    assert_eq!(manifest.caller_login.as_deref(), Some("brad@example.com"));
    assert_eq!(manifest.caller_node_name, None);

    let hosts_raw = json!({
        "self_host": { "host_id": "h1", "host_name": "bazzite" },
        "tailscale_available": true,
        "discovered_peers": [
            { "ws_url": "wss://gpu.ts.net/acp", "host_name": "", "tags": ["tag:gpu"], "relay": "null" },
            { "ws_url": "https://evil.example/acp", "host_name": "bad-scheme" },
            { "ws_url": "wss://user:pass@evil.ts.net/acp", "host_name": "userinfo" }
        ]
    })
    .to_string();
    let hosts = core_parse_tailnet_hosts(&hosts_raw).expect("hosts");
    assert_eq!(hosts.discovered_peers.len(), 1);
    assert_eq!(hosts.discovered_peers[0].host_name, "gpu.ts.net");
    assert_eq!(hosts.discovered_peers[0].relay, None);
}

#[test]
fn parses_queue_blocks_telemetry_bounds_and_worktrees() {
    let blocks_json = core_build_queue_prompt_blocks_json(CoreEnqueuePromptRequest {
        session_id: "s-1".to_owned(),
        agent_id: Some("claude".to_owned()),
        cwd: "/repo".to_owned(),
        text: "Next step".to_owned(),
        images: vec![PromptImageAttachment {
            mime_type: "image/png".to_owned(),
            data_base64: "AQID".to_owned(),
        }],
        resources: vec![PromptResourceAttachment {
            uri: "file:///a.rs".to_owned(),
            name: Some("a.rs".to_owned()),
            mime_type: Some("text/plain".to_owned()),
            text: None,
        }],
        audio_clip: Some(PromptAudioAttachment {
            mime_type: "audio/ogg".to_owned(),
            data_base64: "BAU=".to_owned(),
        }),
    });
    let taken_raw = json!({ "text": "", "blocks_json": blocks_json }).to_string();
    let taken = core_parse_taken_queued_prompt(&taken_raw).expect("taken");
    assert_eq!(taken.text, "Next step");
    assert_eq!(taken.images.len(), 1);
    assert_eq!(taken.images[0].label, "Image 1");
    assert_eq!(taken.resources.len(), 1);
    assert_eq!(taken.resources[0].uri, "file:///a.rs");

    let telem_raw = json!({
        "turns": [
            { "session_id": "s-1", "duration_ms": -5, "output_tokens": 10 },
            { "session_id": "s-1", "duration_ms": 0, "output_tokens": 50, "cost_amount": 0.02, "sparkline_tps_x10": [-1, 120, 240] }
        ]
    })
    .to_string();
    let turns = core_parse_turn_telemetry(&telem_raw).expect("telemetry");
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].duration_ms, 1);
    assert_eq!(turns[0].sparkline_tps_x10, vec![120, 240]);
}

#[test]
fn loopback_http_take_queue_and_checked_post_errors_work_end_to_end() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let addr = rt.block_on(async {
        let app = Router::new()
            .route(
                "/api/queue/q-ok",
                delete(|| async {
                    Json(json!({
                        "text": "hello",
                        "blocks": [{ "type": "image", "mimeType": "image/jpeg", "data": "AA==" }]
                    }))
                }),
            )
            .route(
                "/api/queue/q-miss",
                delete(|| async { (StatusCode::NOT_FOUND, Json(json!({ "error": "missing" }))) }),
            )
            .route(
                "/api/fleet/sessions/meta",
                post(|| async {
                    (
                        StatusCode::CONFLICT,
                        Json(json!({ "error": "remote peer offline" })),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    });
    let ws_url = format!("ws://127.0.0.1:{}/acp", addr.port());

    let taken = core_take_queued_prompt(&ws_url, None, "q-ok");
    match taken {
        CoreTakeQueuedPromptOutcome::Taken { prompt } => {
            assert_eq!(prompt.text, "hello");
            assert_eq!(prompt.images.len(), 1);
        }
        other => panic!("expected Taken, got {other:?}"),
    }
    assert_eq!(
        core_take_queued_prompt(&ws_url, None, "q-miss"),
        CoreTakeQueuedPromptOutcome::NotFound
    );
    let err = core_update_remote_session_meta(&ws_url, None, "peer-1", "s-1", Some(true), None)
        .expect_err("409 conflict must propagate server error message");
    assert!(
        err.to_string().contains("remote peer offline"),
        "unexpected error: {err}"
    );
}

fn spawn_test_ws_url(rt: &tokio::runtime::Runtime, app: Router) -> String {
    let addr = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    });
    format!("ws://127.0.0.1:{}/acp", addr.port())
}

#[test]
fn queue_delete_and_large_payloads_regression() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let enqueue_hits = Arc::new(AtomicUsize::new(0));
    let enqueue_hits_srv = Arc::clone(&enqueue_hits);
    let large_b64 = "A".repeat(4_500_000);
    let large_b64_take = large_b64.clone();
    let large_b64_del = "B".repeat(12_000);
    let app = Router::new()
        .route(
            "/api/queue",
            post(move || {
                let hits = Arc::clone(&enqueue_hits_srv);
                let blob = large_b64.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "id": "q-big",
                        "text": "attached",
                        "blocks_json": json!([{ "type": "image", "mimeType": "image/png", "data": blob }]).to_string(),
                    }))
                }
            }),
        )
        .route(
            "/api/queue/q-big",
            delete(move || {
                let blob = large_b64_take.clone();
                async move {
                    Json(json!({
                        "id": "q-big",
                        "text": "attached",
                        "blocks_json": json!([{ "type": "image", "mimeType": "image/png", "data": blob }]).to_string(),
                    }))
                }
            }),
        )
        .route(
            "/api/queue/q-del",
            delete(move || {
                let blob = large_b64_del.clone();
                async move { Json(json!({ "id": "q-del", "blob": blob })) }
            }),
        );
    let ws_url = spawn_test_ws_url(&rt, app);

    let id = core_enqueue_prompt(
        &ws_url,
        None,
        CoreEnqueuePromptRequest {
            session_id: "s-1".to_owned(),
            agent_id: None,
            cwd: "/repo".to_owned(),
            text: "attached".to_owned(),
            images: vec![],
            resources: vec![],
            audio_clip: None,
        },
    );
    assert_eq!(id.as_deref(), Some("q-big"));
    assert_eq!(
        enqueue_hits.load(Ordering::SeqCst),
        1,
        "must never double-POST"
    );
    assert!(
        core_delete_queued_prompt(&ws_url, None, "q-del"),
        "delete must succeed even when 200 OK echoes a >8 KiB record"
    );
    match core_take_queued_prompt(&ws_url, None, "q-big") {
        CoreTakeQueuedPromptOutcome::Taken { prompt } => {
            assert_eq!(prompt.images.len(), 1);
            assert_eq!(prompt.images[0].data_base64.len(), 4_500_000);
        }
        other => panic!("expected Taken for >4 MiB queued prompt, got {other:?}"),
    }
}

#[test]
fn fail_fast_5xx_and_non_object_worktrees_regression() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let app = Router::new()
        .route(
            "/acp/api/queue/q-503",
            delete(|| async { (StatusCode::SERVICE_UNAVAILABLE, "overloaded") }),
        )
        .route(
            "/api/queue/q-503",
            delete(|| async { (StatusCode::NOT_FOUND, "not found") }),
        )
        .route(
            "/acp/api/fleet/sessions/meta",
            post(|| async {
                (
                    StatusCode::BAD_GATEWAY,
                    "<html><body><h1>502 Bad Gateway</h1></body></html>",
                )
            }),
        )
        .route(
            "/api/fleet/sessions/meta",
            post(|| async { (StatusCode::NOT_FOUND, "not found") }),
        )
        .route("/api/worktrees", get(|| async { Json(json!([])) }));
    let ws_url = spawn_test_ws_url(&rt, app);

    assert_eq!(
        core_take_queued_prompt(&ws_url, None, "q-503"),
        CoreTakeQueuedPromptOutcome::Failed,
        "503 on primary must fail immediately instead of falling through to 404 -> NotFound"
    );
    let err = core_update_remote_session_meta(&ws_url, None, "p1", "s1", Some(true), None)
        .expect_err("502 on primary must not be clobbered by fallback 404");
    let msg = err.to_string();
    assert!(
        msg.contains("HTTP 502"),
        "expected sanitized HTTP 502, got {msg}"
    );
    assert!(
        !msg.contains("<html>"),
        "HTML error page must be sanitized: {msg}"
    );
    assert!(
        core_fetch_all_worktrees(&ws_url, None, None).is_none(),
        "non-object JSON array must return None instead of empty list"
    );
}

#[test]
fn html_200_rejected_for_remote_meta_and_snapshot_bounds_malicious_items() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let addr = rt.block_on(async {
        let app = Router::new().route(
            "/api/fleet/sessions/meta",
            post(|| async { (StatusCode::OK, "<html><body>Sign in</body></html>") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    });
    let ws_url = format!("ws://127.0.0.1:{}/acp", addr.port());
    assert!(
        core_update_remote_session_meta(&ws_url, None, "p1", "s1", Some(true), None).is_err(),
        "HTML 200 OK body must fail instead of reporting false success"
    );

    // 10_000 invalid items must be bounded cleanly without OOM or panicking.
    let mut raw = String::from(r#"{"session_id":"s-1","items":["#);
    for i in 0..10_000 {
        if i > 0 {
            raw.push(',');
        }
        raw.push('0');
    }
    raw.push_str("]}");
    let snap = core_parse_session_snapshot(&raw, "s-1").expect("bounded snapshot");
    assert_eq!(snap.items.len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_http_helper_does_not_panic_inside_tokio_runtime() {
    let app = Router::new().route(
        "/api/sessions",
        get(|| async {
            Json(json!({
                "agent_id": "claude",
                "catalog_rev": 7,
                "sessions": []
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let ws_url = format!("ws://127.0.0.1:{}/acp", addr.port());

    let catalog = core_fetch_session_catalog(&ws_url, None, None).expect("catalog inside tokio");
    assert_eq!(catalog.agent_id, "claude");
    assert_eq!(catalog.catalog_rev, 7);
}
