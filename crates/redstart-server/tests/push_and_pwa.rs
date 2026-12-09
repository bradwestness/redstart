use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::post;
use axum::{Router, response::IntoResponse};
use redstart_server::db::ServerDb;
use redstart_server::push_dispatch::{
    PushDispatcher, PushEventKind, PushEventPayload, PushPriority, build_deep_link,
};
use redstart_server::push_store::{
    MAX_PUSH_ENDPOINTS, UpsertPushEndpointRequest, delete_push_endpoint, get_push_endpoint,
    has_enabled_push_endpoints, list_push_endpoints, upsert_push_endpoint, validate_push_url,
};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, OnceCell, broadcast};
use tower::ServiceExt;

#[derive(Debug, Clone)]
struct CapturedRequest {
    headers: Vec<(String, String)>,
    body: String,
}

type CapturedRequests = Arc<Mutex<Vec<CapturedRequest>>>;
type MockReceiverState = (CapturedRequests, StatusCode, Option<&'static str>);

async fn spawn_mock_receiver(
    status: StatusCode,
    redirect_location: Option<&'static str>,
) -> (String, CapturedRequests) {
    let captured: CapturedRequests = Arc::new(Mutex::new(Vec::new()));
    let state: MockReceiverState = (Arc::clone(&captured), status, redirect_location);

    let app = Router::new()
        .route(
            "/hook",
            post(
                |State((store, code, location)): State<MockReceiverState>,
                 headers: HeaderMap,
                 body: String| async move {
                    let hdrs: Vec<(String, String)> = headers
                        .iter()
                        .map(|(k, v)| {
                            (
                                k.as_str().to_ascii_lowercase(),
                                v.to_str().unwrap_or_default().to_owned(),
                            )
                        })
                        .collect();
                    store.lock().await.push(CapturedRequest {
                        headers: hdrs,
                        body,
                    });
                    if let Some(loc) = location {
                        (code, [(header::LOCATION, loc)], "redirected").into_response()
                    } else {
                        (code, "ok").into_response()
                    }
                },
            ),
        )
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/hook"), captured)
}

fn test_app_router(db: ServerDb, token: Option<&str>) -> Router {
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "mock".to_owned(),
            label: "Mock".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let state = AppState {
        registry,
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    build_router_with_db(state, db)
}

#[test]
fn push_url_validator_enforces_ssrf_and_plaintext_boundaries() {
    // Allowed HTTPS and private/loopback/Tailscale HTTP.
    assert!(validate_push_url("https://ntfy.example.com/redstart-topic").is_ok());
    assert!(validate_push_url("http://127.0.0.1:2586/redstart").is_ok());
    assert!(validate_push_url("http://100.64.1.5:8080/redstart").is_ok());
    assert!(validate_push_url("http://192.168.1.20:8080/redstart").is_ok());
    assert!(validate_push_url("http://ntfy.my-tailnet.ts.net/redstart").is_ok());
    assert!(validate_push_url("http://ntfy.local/redstart").is_ok());

    // Blocked: public plaintext HTTP, IMDS, link-local, 0.0.0.0, mapped IMDS, credentials, bad schemes.
    for bad in [
        "http://ntfy.sh/redstart",
        "http://1.2.3.4/hook",
        "https://169.254.169.254/latest/meta-data",
        "https://[::ffff:169.254.169.254]/latest",
        "https://[fe80::1]/hook",
        "https://0.0.0.0/hook",
        "https://[::]/hook",
        "https://metadata.google.internal/computeMetadata",
        "https://user:pass@ntfy.example.com/topic",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://ntfy.example.com/a\nb",
    ] {
        assert!(
            validate_push_url(bad).is_err(),
            "expected validate_push_url to reject {bad}"
        );
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn push_store_crud_redaction_device_rotation_and_cap() {
    let db = ServerDb::open_in_memory().await.expect("db");
    assert!(!has_enabled_push_endpoints(db.pool()).await.expect("check"));

    let created = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Phone UnifiedPush".to_owned(),
            kind: "unifiedpush".to_owned(),
            url: "http://127.0.0.1:9999/up/token1".to_owned(),
            auth_token: Some("secret-bearer".to_owned()),
            clear_auth_token: false,
            events: Some(vec!["permission".to_owned(), "turn_completed".to_owned()]),
            enabled: Some(true),
            device_id: Some("android-dev1".to_owned()),
        },
    )
    .await
    .expect("create");
    assert!(
        has_enabled_push_endpoints(db.pool())
            .await
            .expect("enabled")
    );

    // Rotating endpoint URL with same device_id + kind updates in place and preserves token.
    let rotated = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Phone UnifiedPush".to_owned(),
            kind: "unifiedpush".to_owned(),
            url: "http://127.0.0.1:9999/up/token2".to_owned(),
            auth_token: None,
            clear_auth_token: false,
            events: None,
            enabled: None,
            device_id: Some("android-dev1".to_owned()),
        },
    )
    .await
    .expect("rotate");
    assert_eq!(rotated.id, created.id);
    assert_eq!(rotated.url, "http://127.0.0.1:9999/up/token2");
    assert_eq!(rotated.auth_token.as_deref(), Some("secret-bearer"));
    assert_eq!(list_push_endpoints(db.pool()).await.expect("list").len(), 1);

    // Explicit clear_auth_token removes stored bearer token.
    let cleared = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: Some(created.id.clone()),
            label: "Phone UnifiedPush".to_owned(),
            kind: "unifiedpush".to_owned(),
            url: "http://127.0.0.1:9999/up/token2".to_owned(),
            auth_token: None,
            clear_auth_token: true,
            events: None,
            enabled: Some(false),
            device_id: None,
        },
    )
    .await
    .expect("clear");
    assert!(cleared.auth_token.is_none());
    assert!(!cleared.enabled);
    assert!(
        !has_enabled_push_endpoints(db.pool())
            .await
            .expect("disabled")
    );

    // Cap enforcement at MAX_PUSH_ENDPOINTS.
    for i in 1..MAX_PUSH_ENDPOINTS {
        upsert_push_endpoint(
            db.pool(),
            &UpsertPushEndpointRequest {
                id: None,
                label: format!("Target {i}"),
                kind: "webhook".to_owned(),
                url: format!("http://127.0.0.1:9999/w/{i}"),
                auth_token: None,
                clear_auth_token: false,
                events: None,
                enabled: Some(true),
                device_id: None,
            },
        )
        .await
        .expect("within cap");
    }
    let over_cap = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Overflow".to_owned(),
            kind: "webhook".to_owned(),
            url: "http://127.0.0.1:9999/overflow".to_owned(),
            auth_token: None,
            clear_auth_token: false,
            events: None,
            enabled: Some(true),
            device_id: None,
        },
    )
    .await;
    assert!(over_cap.is_err());

    assert!(
        delete_push_endpoint(db.pool(), &created.id)
            .await
            .expect("delete")
    );
    assert!(
        get_push_endpoint(db.pool(), &created.id)
            .await
            .expect("get")
            .is_none()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn push_dispatch_delivers_ntfy_unifiedpush_webhook_and_blocks_redirects() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let (ntfy_url, ntfy_reqs) = spawn_mock_receiver(StatusCode::OK, None).await;
    let (up_url, up_reqs) = spawn_mock_receiver(StatusCode::OK, None).await;
    let (redir_url, redir_reqs) =
        spawn_mock_receiver(StatusCode::FOUND, Some("http://127.0.0.1:1/never")).await;

    let ntfy_ep = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Tailnet ntfy".to_owned(),
            kind: "ntfy".to_owned(),
            url: ntfy_url,
            auth_token: Some("ntfy-secret".to_owned()),
            clear_auth_token: false,
            events: Some(vec!["permission".to_owned(), "schedule".to_owned()]),
            enabled: Some(true),
            device_id: None,
        },
    )
    .await
    .expect("ntfy");

    let _up_ep = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Android UP".to_owned(),
            kind: "unifiedpush".to_owned(),
            url: up_url,
            auth_token: None,
            clear_auth_token: false,
            events: Some(vec!["permission".to_owned(), "schedule".to_owned()]),
            enabled: Some(true),
            device_id: Some("android-test".to_owned()),
        },
    )
    .await
    .expect("up");

    let redir_ep = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Redirect trap".to_owned(),
            kind: "webhook".to_owned(),
            url: redir_url,
            auth_token: None,
            clear_auth_token: false,
            events: Some(vec!["notify".to_owned()]),
            enabled: Some(true),
            device_id: None,
        },
    )
    .await
    .expect("redir");

    // Redirect must NOT be followed and must report failure status 302.
    let redir_outcome = PushDispatcher::send_test_endpoint(&db, &redir_ep.id)
        .await
        .expect("test redir");
    assert!(!redir_outcome.ok);
    assert_eq!(redir_outcome.status_code, Some(302));
    assert_eq!(redir_reqs.lock().await.len(), 1);

    // Live dispatch for a permission prompt + phone_action schedule broadcast.
    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _) = broadcast::channel(16);
    let dispatcher = PushDispatcher::spawn(db_cell, &phone_tx);

    dispatcher.dispatch(PushEventPayload {
        event: PushEventKind::Permission,
        title: "Permission Required".to_owned(),
        body: "Run cargo test".to_owned(),
        agent_id: Some("agy".to_owned()),
        session_id: Some("sess-42".to_owned()),
        priority: Some(PushPriority::High),
    });

    // Poll deterministically up to 3s for both endpoints to receive the permission push.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if !ntfy_reqs.lock().await.is_empty() && !up_reqs.lock().await.is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for push deliveries"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let ntfy_req = ntfy_reqs.lock().await[0].clone();
    assert_eq!(ntfy_req.body, "Run cargo test");
    let hdr = |name: &str| {
        ntfy_req
            .headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(hdr("priority").as_deref(), Some("4"));
    assert_eq!(hdr("authorization").as_deref(), Some("Bearer ntfy-secret"));
    assert_eq!(hdr("x-redstart-event").as_deref(), Some("permission"));
    let click = hdr("click").expect("Click header");
    assert!(click.starts_with("redstart://open?"));
    assert!(click.contains("session_id=sess-42"));
    assert!(click.contains("agent_id=agy"));
    assert!(!click.contains("ntfy-secret"));

    let up_req = up_reqs.lock().await[0].clone();
    assert!(up_req.body.len() <= 3500);
    let up_json: Value = serde_json::from_str(&up_req.body).expect("valid UP json");
    assert_eq!(up_json["v"], 1);
    assert_eq!(up_json["event"], "permission");
    assert_eq!(up_json["session_id"], "sess-42");
    assert_eq!(up_json["agent_id"], "agy");

    // Also verify phone_action_tx `notify` broadcast with `scheduleId` triggers `schedule` push!
    let _ = phone_tx.send(
        json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "notify",
                "title": "Nightly Digest",
                "body": "All checks passed",
                "agentId": "agy",
                "sessionId": "sess-sched-1",
                "scheduleId": "sched-99"
            }
        })
        .to_string(),
    );
    let deadline2 = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if ntfy_reqs.lock().await.len() >= 2 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline2,
            "timed out waiting for schedule push"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let sched_req = ntfy_reqs.lock().await[1].clone();
    assert!(
        sched_req
            .headers
            .iter()
            .any(|(k, v)| k == "x-redstart-event" && v == "schedule")
    );

    // Verify last_status recorded in SQLite.
    let updated = get_push_endpoint(db.pool(), &ntfy_ep.id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(updated.last_status.as_deref(), Some("ok"));
}

#[tokio::test]
async fn push_routes_enforce_auth_and_redact_tokens() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = test_app_router(db, Some("top-secret-token"));

    // Unauthenticated request must fail with 401.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/push/endpoints")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Authenticated POST creates endpoint and redacts token in response.
    let create_body = json!({
        "label": "My ntfy",
        "kind": "ntfy",
        "url": "http://127.0.0.1:2586/redstart",
        "auth_token": "never-echo-me",
        "events": ["permission"]
    })
    .to_string();
    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/push/endpoints")
                .header(header::AUTHORIZATION, "Bearer top-secret-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(create_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(created.into_body(), 64 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("never-echo-me"));
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["endpoint"]["has_auth_token"], true);
    assert_eq!(parsed["has_enabled_endpoints"], true);
}

#[tokio::test]
async fn pwa_manifest_service_worker_and_icons_work_on_root_and_acp() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = test_app_router(db, Some("secret-token"));

    for (prefix, expected_start, expected_scope) in [("", "/ui", "/"), ("/acp", "/acp/ui", "/acp/")]
    {
        let manifest_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("{prefix}/manifest.webmanifest"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(manifest_resp.status(), StatusCode::OK);
        assert!(
            manifest_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.contains("application/manifest+json"))
        );
        let body = axum::body::to_bytes(manifest_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let manifest: Value = serde_json::from_slice(&body).expect("valid manifest JSON");
        assert_eq!(manifest["name"], "Redstart");
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(manifest["start_url"], expected_start);
        assert_eq!(manifest["scope"], expected_scope);
        let icons = manifest["icons"].as_array().expect("icons array");
        assert!(icons.iter().any(|i| i["sizes"] == "192x192"));
        assert!(
            icons
                .iter()
                .any(|i| i["sizes"] == "512x512" && i["purpose"] == "maskable")
        );

        let sw_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("{prefix}/sw.js"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sw_resp.status(), StatusCode::OK);
        assert_eq!(
            sw_resp
                .headers()
                .get("Service-Worker-Allowed")
                .and_then(|v| v.to_str().ok()),
            Some(expected_scope)
        );
        let sw_text = String::from_utf8(
            axum::body::to_bytes(sw_resp.into_body(), 64 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(sw_text.contains(&format!("{prefix}/assets/")));
        assert!(!sw_text.contains("/api/"));

        for icon_path in ["/pwa/icon-192.png", "/pwa/icon-512.png"] {
            let icon_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("{prefix}{icon_path}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(icon_resp.status(), StatusCode::OK);
            let png = axum::body::to_bytes(icon_resp.into_body(), 256 * 1024)
                .await
                .unwrap();
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }

    // Deep-link percent-encoding check.
    let link = build_deep_link("host-1", "My Box & Lab", Some("s/1"), Some("agy"));
    assert!(link.starts_with("redstart://open?"));
    assert!(link.contains("host_id=host-1"));
    assert!(link.contains("session_id=s%2F1"));
    assert!(link.contains("agent_id=agy"));
}

#[tokio::test]
async fn scheduled_turn_emits_only_schedule_push_not_turn_completed() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let (ntfy_url, ntfy_reqs) = spawn_mock_receiver(StatusCode::OK, None).await;
    upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "All events".to_owned(),
            kind: "ntfy".to_owned(),
            url: ntfy_url,
            auth_token: None,
            clear_auth_token: false,
            events: None, // Defaults to ALL_PUSH_EVENTS (includes both turn_completed & schedule).
            enabled: Some(true),
            device_id: None,
        },
    )
    .await
    .expect("create endpoint");

    let db_cell = Arc::new(OnceCell::new_with(Some(db.clone())));
    let (phone_tx, _) = broadcast::channel(32);
    let dispatcher = PushDispatcher::spawn(Arc::clone(&db_cell), &phone_tx);
    let indexer = redstart_server::indexer::spawn_indexer_with_wake_and_push(
        db_cell,
        phone_tx.clone(),
        None,
        Some(dispatcher),
    );

    // Scheduled turn finishes with suppress_push = true, then scheduler emits schedule notify.
    indexer.send(redstart_server::indexer::IndexEvent::TurnFinished {
        session_id: "sess-sched-only".to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: true,
    });
    indexer.flush().await;
    let _ = phone_tx.send(
        json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "notify",
                "title": "Hourly Check",
                "body": "Green",
                "agentId": "agy",
                "sessionId": "sess-sched-only",
                "scheduleId": "sched-42"
            }
        })
        .to_string(),
    );

    // Interactive turn finishes with suppress_push = false and MUST emit turn_completed.
    indexer.send(redstart_server::indexer::IndexEvent::TurnFinished {
        session_id: "sess-interactive".to_owned(),
        stop_reason: "end_turn".to_owned(),
        is_error: false,
        suppress_push: false,
    });
    indexer.flush().await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if ntfy_reqs.lock().await.len() >= 2 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for expected pushes"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let reqs = ntfy_reqs.lock().await.clone();
    assert_eq!(
        reqs.len(),
        2,
        "scheduled turn must NOT emit an extra turn_completed push"
    );
    let events: Vec<String> = reqs
        .iter()
        .filter_map(|r| {
            r.headers
                .iter()
                .find(|(k, _)| k == "x-redstart-event")
                .map(|(_, v)| v.clone())
        })
        .collect();
    assert_eq!(
        events.iter().filter(|e| e.as_str() == "schedule").count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.as_str() == "turn_completed")
            .count(),
        1
    );
}

#[tokio::test]
async fn push_dispatch_delivers_to_all_max_endpoints_and_caps_unifiedpush_bytes() {
    let db = ServerDb::open_in_memory().await.expect("db");
    let (url, reqs) = spawn_mock_receiver(StatusCode::OK, None).await;

    for i in 0..MAX_PUSH_ENDPOINTS {
        upsert_push_endpoint(
            db.pool(),
            &UpsertPushEndpointRequest {
                id: None,
                label: format!("Target {i}"),
                kind: "unifiedpush".to_owned(),
                url: url.clone(),
                auth_token: None,
                clear_auth_token: false,
                events: Some(vec!["permission".to_owned(), "notify".to_owned()]),
                enabled: Some(true),
                device_id: Some(format!("dev-{i}")),
            },
        )
        .await
        .expect("create endpoint");
    }

    let db_cell = Arc::new(OnceCell::new_with(Some(db)));
    let (phone_tx, _) = broadcast::channel(16);
    let dispatcher = PushDispatcher::spawn(db_cell, &phone_tx);

    // Dispatch two concurrent bursts including an adversarial oversized payload; all 32 deliveries
    // across all 16 endpoints must complete without dropping and stay <= MAX_UNIFIEDPUSH_BYTES.
    dispatcher.dispatch(PushEventPayload {
        event: PushEventKind::Permission,
        title: "🚀".repeat(120),
        body: "\"\\🔥".repeat(200),
        agent_id: Some("agy".to_owned()),
        session_id: Some("日本語/세션/🚀".repeat(200)),
        priority: Some(PushPriority::High),
    });
    dispatcher.dispatch(PushEventPayload {
        event: PushEventKind::Notify,
        title: "Second Burst".to_owned(),
        body: "Must also deliver to all 16 endpoints".to_owned(),
        agent_id: Some("agy".to_owned()),
        session_id: Some("sess-burst-2".to_owned()),
        priority: None,
    });

    let expected = MAX_PUSH_ENDPOINTS * 2;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if reqs.lock().await.len() >= expected {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected {expected} push deliveries, only got {}",
            reqs.lock().await.len()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let captured = reqs.lock().await.clone();
    assert_eq!(captured.len(), expected);
    for req in &captured {
        assert!(
            req.body.len() <= redstart_server::push_payload::MAX_UNIFIEDPUSH_BYTES,
            "UnifiedPush payload exceeded cap: {} bytes",
            req.body.len()
        );
        let parsed: Value = serde_json::from_str(&req.body).expect("valid JSON");
        assert_eq!(parsed["v"], 1);
    }
}
