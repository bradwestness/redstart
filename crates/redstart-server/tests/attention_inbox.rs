use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use redstart_server::agent::AgentHandle;
use redstart_server::db::{ServerDb, UpsertScheduledTask};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::web::render_web_ui;
use scraper::{Html, Selector};
use serde_json::{Value, json};
use tower::ServiceExt;

fn sel(css: &str) -> Selector {
    Selector::parse(css).expect("valid CSS selector")
}

/// Spawns a tiny mock ACP agent (`sh`) that emits `initial_stdout_lines` on startup and logs
/// any stdin lines it receives to `stdin_log_path` so tests can verify exact forwarded JSON-RPC.
fn spawn_mock_acp_agent(
    dir: &std::path::Path,
    name: &str,
    initial_stdout_lines: &[String],
) -> (AgentSpec, std::path::PathBuf) {
    let script_path = dir.join(format!("mock-{name}.sh"));
    let log_path = dir.join(format!("stdin-{name}.log"));
    let mut script = String::from("#!/bin/sh\n");
    for line in initial_stdout_lines {
        let escaped = line.replace('\'', "'\\''");
        let _ = writeln!(script, "printf '%s\\n' '{escaped}'");
    }
    let _ = writeln!(
        script,
        "while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done",
        log_path.display()
    );
    std::fs::write(&script_path, script).expect("write mock agent script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }
    (
        AgentSpec {
            id: name.to_owned(),
            label: format!("Agent {}", name.to_uppercase()),
            command: "/bin/sh".to_owned(),
            args: vec![script_path.to_string_lossy().into_owned()],
            cwd: Some(dir.to_path_buf()),
        },
        log_path,
    )
}

async fn poll_until<F, Fut>(timeout: Duration, mut pred: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if pred().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    false
}

#[test]
fn web_ui_shell_renders_attention_inbox_controls_and_hosts() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    let doc = Html::parse_document(&html);

    assert!(doc.select(&sel("#rs-inbox-btn")).next().is_some());
    assert!(doc.select(&sel("#rs-inbox-badge")).next().is_some());
    assert!(doc.select(&sel("#rs-attention-popover")).next().is_some());
    assert!(
        doc.select(&sel("#rs-attention-popover-body"))
            .next()
            .is_some()
    );
    let attention_host = doc
        .select(&sel("#rs-attention-host"))
        .next()
        .expect("#rs-attention-host");
    assert_eq!(
        attention_host.value().attr("hx-sync"),
        Some("this:queue all"),
        "#rs-attention-host must never use queue last (which wipes queued POSTs) or replace"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn unified_attention_inbox_aggregates_cross_agent_and_resolves_inline() {
    let tmp = std::env::temp_dir().join(format!(
        "redstart-attention-e2e-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();

    let elic_frame = json!({
        "jsonrpc": "2.0",
        "id": "elic-42",
        "method": "elicitation/create",
        "params": {
            "sessionId": "sess-agy",
            "mode": "form",
            "elicitationId": "el-42",
            "message": "Provide deploy environment",
            "requestedSchema": {
                "type": "object",
                "properties": { "env": { "type": "string" } },
                "required": ["env"]
            }
        }
    })
    .to_string();

    let perm_frame = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "session/request_permission",
        "params": {
            "sessionId": "sess-qwen",
            "toolCall": { "title": "Run cargo test" },
            "options": [
                { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "reject_once", "name": "Deny", "kind": "reject_once" }
            ]
        }
    })
    .to_string();

    let (agy_spec, agy_log) = spawn_mock_acp_agent(&tmp, "agy", &[elic_frame]);
    let (qwen_spec, qwen_log) = spawn_mock_acp_agent(&tmp, "qwen", &[perm_frame]);

    let registry = AgentRegistry::from_specs(vec![agy_spec, qwen_spec], false, Some(tmp.clone()));
    // Eagerly spawn the secondary agent so its startup permission frame is ingested.
    let qwen_handle: AgentHandle = registry.get_or_spawn("qwen").expect("spawn qwen");

    let db = ServerDb::open_in_memory().await.expect("open db");
    db.upsert_meta(
        "sess-qwen",
        None,
        None,
        Some("Refactor parser"),
        Some("/repo/a"),
    )
    .await
    .unwrap();
    db.upsert_meta(
        "sess-agy",
        None,
        None,
        Some("Deploy helper"),
        Some("/repo/b"),
    )
    .await
    .unwrap();
    db.upsert_meta(
        "sess-sched",
        None,
        None,
        Some("Morning CI check"),
        Some("/repo/c"),
    )
    .await
    .unwrap();
    db.upsert_scheduled_task(&UpsertScheduledTask {
        id: "sched-1".to_owned(),
        name: "Morning CI check".to_owned(),
        prompt: "Check CI".to_owned(),
        cron_expr: "0 8 * * *".to_owned(),
        agent_id: Some("agy".to_owned()),
        cwd: "/repo/c".to_owned(),
        reuse_session: false,
        enabled: true,
        next_run_at: None,
    })
    .await
    .unwrap();
    db.record_schedule_result(
        "sched-1",
        "ok",
        None,
        Some("sess-sched"),
        Some("All 14 checks passed"),
        None,
    )
    .await
    .unwrap();
    db.record_turn_completed(
        "sess-sched",
        Some("agy"),
        "ok",
        Some("All 14 checks passed"),
        1_796_600_000_000,
    )
    .await
    .unwrap();

    let app = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: Some(Arc::new("secret-tok".to_owned())),
            connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );

    // Wait deterministically for both mock agents' stdout interactive frames to be observed.
    let observed = poll_until(Duration::from_secs(3), || {
        let app = app.clone();
        async move {
            let req = Request::builder()
                .uri("/api/attention")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .body(Body::empty())
                .unwrap();
            let resp = app.oneshot(req).await.unwrap();
            if resp.status() != StatusCode::OK {
                return false;
            }
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let json: Value = serde_json::from_slice(&bytes).unwrap();
            json["counts"]["permissions"].as_u64() == Some(1)
                && json["counts"]["elicitations"].as_u64() == Some(1)
                && json["counts"]["unread_turns"].as_u64() == Some(1)
        }
    })
    .await;
    assert!(
        observed,
        "expected live permission, elicitation, and unread turn"
    );

    // 1. Auth guard blocks unauthenticated requests.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/attention")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Verify exact priority ordering: permission (1) -> elicitation (2) -> unread_turn (3).
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/attention")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["counts"]["total"], 3);
    assert_eq!(body["items"][0]["kind"], "permission");
    assert_eq!(body["items"][0]["agent_id"], "qwen");
    assert_eq!(body["items"][0]["session_title"], "Refactor parser");
    assert_eq!(body["items"][1]["kind"], "elicitation");
    assert_eq!(body["items"][1]["agent_id"], "agy");
    assert_eq!(body["items"][2]["kind"], "unread_turn");
    assert_eq!(body["items"][2]["schedule_name"], "Morning CI check");

    // 3. HTMX partial renders OOB badge, OOB popover body, attention strip, and inline forms.
    let partial_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/acp/partials/attention?active_session=sess-agy")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(partial_resp.status(), StatusCode::OK);
    assert!(
        partial_resp
            .headers()
            .contains_key("content-security-policy"),
        "HTMX attention partial must include security headers"
    );
    let partial_html = String::from_utf8(
        partial_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    let doc = Html::parse_fragment(&partial_html);
    let badge = doc.select(&sel("#rs-inbox-badge")).next().expect("badge");
    assert_eq!(badge.value().attr("hx-swap-oob"), Some("outerHTML"));
    assert_eq!(badge.text().collect::<String>().trim(), "3");
    assert!(doc.select(&sel(".rs-attention-strip")).next().is_some());
    assert!(
        doc.select(&sel(
            r#"form[hx-post="/acp/partials/attention/permission"]"#
        ))
        .next()
        .is_some()
    );
    // Every HTMX attention mutation form must use single `hx-sync="#rs-attention-host:queue all"`
    // (no duplicate `hx-sync` attributes and no `:replace` that would abort sibling POSTs).
    assert!(
        !partial_html.contains("hx-sync=\"#rs-attention-host:replace\""),
        "attention forms must not use :replace"
    );
    for form in doc.select(&sel(r#"form[hx-post^="/acp/partials/attention"]"#)) {
        assert_eq!(
            form.value().attr("hx-sync"),
            Some("#rs-attention-host:queue all")
        );
        assert_eq!(form.value().attr("data-attention-form"), Some("1"));
    }
    let summary_el = doc
        .select(&sel("#rs-attention-summary"))
        .next()
        .expect("#rs-attention-summary");
    assert_eq!(summary_el.value().attr("data-feedback"), None);
    assert!(
        doc.select(&sel(r#"[data-attention-jump="1"][data-agent-id="qwen"]"#))
            .next()
            .is_some()
    );

    // 4. Forged option_id is rejected with 400 Bad Request.
    let forged = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attention/permission")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "agent_id": "qwen",
                        "session_id": "sess-qwen",
                        "request_id_json": "99",
                        "option_id": "forged_option",
                        "cancelled": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forged.status(), StatusCode::BAD_REQUEST);

    // 5. Valid inline permission approval succeeds, forwards JSON-RPC to qwen stdin, broadcasts
    // `_redstart_interactive_resolved`, and returns 409 on duplicate resolve.
    let mut qwen_rx = qwen_handle.subscribe();
    let approve = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attention/permission")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "agent_id": "qwen",
                        "session_id": "sess-qwen",
                        "request_id_json": "99",
                        "option_id": "allow_once",
                        "cancelled": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approve.status(), StatusCode::OK);

    let resolved_frame = tokio::time::timeout(Duration::from_secs(2), qwen_rx.recv())
        .await
        .expect("resolved frame timeout")
        .expect("resolved frame recv");
    assert!(
        resolved_frame
            .line
            .contains("_redstart_interactive_resolved")
    );
    assert!(resolved_frame.line.contains("sess-qwen"));

    let stdin_written = poll_until(Duration::from_secs(2), || async {
        std::fs::read_to_string(&qwen_log)
            .is_ok_and(|s| s.contains("\"allow_once\"") && s.contains("\"id\":99"))
    })
    .await;
    assert!(
        stdin_written,
        "expected JSON-RPC permission reply on qwen stdin"
    );

    let dup = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attention/permission")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "agent_id": "qwen",
                        "session_id": "sess-qwen",
                        "request_id_json": "99",
                        "option_id": "allow_once",
                        "cancelled": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dup.status(), StatusCode::CONFLICT);

    // 5b. Duplicate resolve via HTMX partial endpoint surfaces feedback both in popover body and
    // on `#rs-attention-summary[data-feedback]` so closed-popover Strip actions show a notice.
    let dup_partial = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/acp/partials/attention/permission")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(
                    "agent_id=qwen&session_id=sess-qwen&request_id_json=99&option_id=allow_once&active_session=sess-agy",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dup_partial.status(), StatusCode::OK);
    let dup_partial_html = String::from_utf8(
        dup_partial
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    let dup_doc = Html::parse_fragment(&dup_partial_html);
    let dup_summary = dup_doc
        .select(&sel("#rs-attention-summary"))
        .next()
        .expect("dup #rs-attention-summary");
    assert_eq!(
        dup_summary.value().attr("data-feedback"),
        Some("Already resolved on another device.")
    );
    assert!(dup_partial_html.contains("Already resolved on another device."));

    // 6. Form elicitation with required field rejects empty `accept`, accepts `decline`.
    let bad_accept = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attention/elicitation")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "agent_id": "agy",
                        "session_id": "sess-agy",
                        "request_id_json": "\"elic-42\"",
                        "action": "accept"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_accept.status(), StatusCode::BAD_REQUEST);

    let decline = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attention/elicitation")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "agent_id": "agy",
                        "session_id": "sess-agy",
                        "request_id_json": "\"elic-42\"",
                        "action": "decline"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(decline.status(), StatusCode::OK);

    let agy_written = poll_until(Duration::from_secs(2), || async {
        std::fs::read_to_string(&agy_log)
            .is_ok_and(|s| s.contains("\"decline\"") && s.contains("\"elic-42\""))
    })
    .await;
    assert!(
        agy_written,
        "expected JSON-RPC elicitation decline on agy stdin"
    );

    // 7. Marking session read clears the unread scheduled turn and empties the inbox.
    let read_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/attention/sess-sched/read")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read_resp.status(), StatusCode::OK);

    let final_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/attention")
                .header(header::AUTHORIZATION, "Bearer secret-tok")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let final_json: Value =
        serde_json::from_slice(&final_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(final_json["counts"]["total"], 0);
    assert_eq!(final_json["items"].as_array().unwrap().len(), 0);

    registry.shutdown_all();
    let _ = std::fs::remove_dir_all(&tmp);
}
