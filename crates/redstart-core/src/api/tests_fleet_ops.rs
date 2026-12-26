//! Unit and loopback HTTP tests for quota, host stats, attention inbox, git actions, fleet ops,
//! and worktree teleport/matrix APIs.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::json;
use tokio::sync::Notify;

use super::*;
use crate::RedstartError;
use crate::http_client::CoreCancelToken;

fn spawn_ws_url(rt: &tokio::runtime::Runtime, app: Router) -> String {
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
fn parses_agent_quota_and_host_stats_accurately() {
    let quota_raw = json!({
        "fetched_at": 1_700_000_000,
        "agents": [{
            "agent_id": "claude",
            "label": "Claude",
            "status": "ok",
            "source": "oauth",
            "plan_type": "max",
            "groups": [{
                "name": "Session",
                "buckets": [
                    { "id": "5h", "label": "5-hour", "used_fraction": 0.25 },
                    { "id": "bad", "remaining_fraction": -1.0 },
                    { "id": "overshoot", "label": "Weekly", "remaining_fraction": 1.0005 }
                ]
            }]
        }]
    })
    .to_string();
    let quota = core_parse_agent_quota(&quota_raw).expect("quota");
    assert_eq!(quota.host_count, 1);
    assert_eq!(quota.agents.len(), 1);
    assert_eq!(quota.agents[0].host_id, None);
    assert_eq!(quota.agents[0].host_name, None);
    let b0 = &quota.agents[0].groups[0].buckets[0];
    assert_eq!(b0.used_fraction, Some(0.25));
    assert_eq!(b0.remaining_fraction, Some(0.75));
    assert_eq!(
        quota.agents[0].groups[0].buckets[1].remaining_fraction,
        None
    );
    let b2 = &quota.agents[0].groups[0].buckets[2];
    assert_eq!(b2.remaining_fraction, Some(1.0));
    assert_eq!(b2.used_fraction, Some(0.0));

    let fleet_quota = core_parse_agent_quota(
        r#"{"fetched_at":1796600000,"host_count":3,"agents":[{"agent_id":"agy","label":"Antigravity","status":"ok","source":"cli:agy","host_id":"host-gpu","host_name":"gpu-box","groups":[]}]}"#,
    )
    .expect("fleet quota");
    assert_eq!(fleet_quota.host_count, 3);
    assert_eq!(fleet_quota.agents[0].host_id.as_deref(), Some("host-gpu"));
    assert_eq!(fleet_quota.agents[0].host_name.as_deref(), Some("gpu-box"));

    let stats_raw = json!({
        "hostname": "bazzite",
        "os": "linux",
        "arch": "x86_64",
        "cpu_cores": 16,
        "load_avg": [1.25, 0.75],
        "gpu": { "name": "RTX 4090", "temp_c": 52, "mem_used_mb": 4096, "mem_total_mb": 24576 },
        "window": "15m",
        "running_agents": ["claude", " "],
        "charts": [{ "id": "cpu", "title": "CPU", "svg": "<svg></svg>" }]
    })
    .to_string();
    let stats = core_parse_host_stats(&stats_raw).expect("stats");
    assert_eq!(stats.hostname, "bazzite");
    assert_eq!(stats.window, "15m");
    assert_eq!(stats.gpus.len(), 1);
    assert_eq!(stats.gpu.as_ref().expect("gpu").name, "RTX 4090");
    assert_eq!(stats.running_agents, vec!["claude"]);
    assert_eq!(stats.charts.len(), 1);
}

#[test]
fn quota_fetch_cancels_promptly_via_core_cancel_token() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let accepted = Arc::new(Notify::new());
    let accepted_srv = Arc::clone(&accepted);
    let release = Arc::new(Notify::new());
    let release_srv = Arc::clone(&release);
    let app = Router::new().route(
        "/acp/api/agents/quota",
        get(move || {
            let acc = Arc::clone(&accepted_srv);
            let rel = Arc::clone(&release_srv);
            async move {
                acc.notify_one();
                rel.notified().await;
                Json(json!({ "fetched_at": 1, "agents": [] }))
            }
        }),
    );
    let ws_url = spawn_ws_url(&rt, app);
    let cancel = CoreCancelToken::new();
    let cancel_bg = Arc::clone(&cancel);
    rt.spawn(async move {
        accepted.notified().await;
        cancel_bg.cancel();
    });
    let started = Instant::now();
    let res = core_fetch_agent_quota(
        &ws_url,
        None,
        Some("agy".to_owned()),
        false,
        None,
        Some(cancel),
    );
    release.notify_waiters();
    assert!(res.is_none());
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "cancellation took too long: {:?}",
        started.elapsed()
    );
}

#[test]
fn attention_inbox_parses_and_distinguishes_resolved_conflict_and_ok_false() {
    let inbox_raw = json!({
        "items": [
            {
                "id": "att-1",
                "kind": "permission",
                "priority": 1,
                "agent_id": "claude",
                "session_id": "sess-1234567890abcd",
                "summary": "Run cargo test",
                "permission": {
                    "request_id_json": "7",
                    "title": "Allow Bash?",
                    "options": [{ "option_id": "allow", "name": "Allow", "kind": "allow_once" }]
                }
            },
            {
                "id": "att-2",
                "kind": "parked_wait",
                "priority": 2,
                "agent_id": "claude",
                "session_id": "sess-2",
                "summary": "Needs approval",
                "parked_wait": {
                    "wait_id": "w-1",
                    "run_id": "r-1",
                    "wait_kind": "human",
                    "title": "Approve deploy",
                    "prompt": "Ship?",
                    "options": ["Yes", "No"],
                    "wake_at_ms": 999
                }
            }
        ]
    })
    .to_string();
    let inbox = core_parse_attention_inbox(&inbox_raw).expect("inbox");
    assert_eq!(inbox.counts.total, 2);
    assert_eq!(inbox.counts.permissions, 1);
    assert_eq!(inbox.counts.waiting_human, 1);
    assert_eq!(inbox.items[0].session_title, "sess-1234567");

    let rt = tokio::runtime::Runtime::new().expect("rt");
    let app = Router::new()
        .route(
            "/api/attention/permission",
            post(|| async { (StatusCode::CONFLICT, Json(json!({ "ok": false }))) }),
        )
        .route(
            "/api/attention/elicitation",
            post(|| async { (StatusCode::OK, Json(json!({ "ok": false }))) }),
        )
        .route(
            "/api/runs/r-1/resume",
            post(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
        );
    let ws_url = spawn_ws_url(&rt, app);

    assert_eq!(
        core_attention_respond_permission(&ws_url, None, "claude", "s-1", "7", None, true),
        CoreAttentionActionOutcome::AlreadyResolved
    );
    assert_eq!(
        core_attention_respond_elicitation(&ws_url, None, "claude", "s-1", "8", "accept"),
        CoreAttentionActionOutcome::Failed
    );
    assert_eq!(
        core_attention_resolve_interrupted_run(&ws_url, None, "r-1", "resume"),
        CoreAttentionActionOutcome::Resolved
    );
    assert_eq!(
        core_attention_resolve_interrupted_run(&ws_url, None, "r-1", "bogus"),
        CoreAttentionActionOutcome::Failed
    );
}

#[test]
fn git_actions_safe_urls_etag_polling_and_no_double_post_on_timeout() {
    assert!(core_is_safe_remote_action_url(
        "https://github.com/a/b/pull/new/x"
    ));
    assert!(core_is_safe_remote_action_url("http://127.0.0.1:8080/pr"));
    assert!(!core_is_safe_remote_action_url("http://evil.example/pr"));
    assert!(!core_is_safe_remote_action_url(
        "https://user:pass@github.com/a"
    ));
    assert!(!core_is_safe_remote_action_url("javascript:alert(1)"));

    let action_res = core_parse_git_action_result(
        &json!({
            "ok": true,
            "action": "push",
            "summary": "Pushed",
            "remote_urls": [
                { "url": "https://github.com/org/repo/pull/new/feat", "label": "Create PR" },
                { "url": "http://evil.example/phish", "label": "Bad" }
            ]
        })
        .to_string(),
    )
    .expect("action");
    assert_eq!(action_res.remote_urls.len(), 1);

    let rt = tokio::runtime::Runtime::new().expect("rt");
    let post_hits = Arc::new(AtomicUsize::new(0));
    let post_hits_srv = Arc::clone(&post_hits);
    let app = Router::new()
        .route(
            "/api/workspace/git",
            get(|| async { StatusCode::NOT_FOUND }),
        )
        .route(
            "/workspace/git",
            get(|headers: HeaderMap| async move {
                if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some("\"v1\"") {
                    return (StatusCode::NOT_MODIFIED, HeaderMap::new(), String::new());
                }
                let mut resp_headers = HeaderMap::new();
                resp_headers.insert("etag", "\"v1\"".parse().expect("etag"));
                (
                    StatusCode::OK,
                    resp_headers,
                    json!({ "is_repo": true, "branch": "main", "files": [] }).to_string(),
                )
            }),
        )
        .route(
            "/acp/workspace/git/stash",
            post(move || {
                let hits = Arc::clone(&post_hits_srv);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    Json(json!({ "ok": true }))
                }
            }),
        )
        .route(
            "/workspace/git/stash",
            post(|| async { Json(json!({ "ok": true, "summary": "should not run" })) }),
        );
    let ws_url = spawn_ws_url(&rt, app);

    match core_poll_git_status(&ws_url, None, "/repo", None) {
        CoreGitStatusPollResult::Updated { status, etag } => {
            assert!(status.is_repo);
            assert_eq!(etag.as_deref(), Some("\"v1\""));
        }
        other => panic!("expected Updated, got {other:?}"),
    }
    assert_eq!(
        core_poll_git_status(&ws_url, None, "/repo", Some("\"v1\"".to_owned())),
        CoreGitStatusPollResult::NotModified
    );
    let timeout_res = core_git_post_action(&ws_url, None, "/workspace/git/stash", "{}", 150);
    assert!(timeout_res.is_err());
    assert_eq!(
        post_hits.load(Ordering::SeqCst),
        1,
        "POST read timeout must not fall back to second candidate"
    );
}

#[test]
fn fleet_ops_and_teleport_roundtrip_over_loopback() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let app = Router::new()
        .route(
            "/api/fleet/peers",
            get(|| async {
                Json(json!({
                    "peers": [{ "id": "p1", "name": "gpu", "web_url": "https://gpu.ts.net", "ws_url": "wss://gpu.ts.net/acp" }]
                }))
            }),
        )
        .route(
            "/api/fleet/peers/p1",
            delete(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/api/fleet/prefs",
            get(|| async { Json(json!({ "prefs": { "theme": "dark" } })) })
                .post(|| async { Json(json!({ "ok": true })) }),
        )
        .route(
            "/api/fleet/matrix/targets",
            get(|| async {
                Json(json!({
                    "self_host_id": "h1",
                    "repo_name": "redstart",
                    "branch": "main",
                    "is_dirty": true,
                    "hosts": [{ "host_id": "h1", "host_name": "bazzite", "is_self": true, "online": true, "os": "linux", "arch": "x86_64", "has_repo": true, "agents": ["claude"] }],
                    "presets": [{ "label": "Cargo test", "command": "cargo test" }]
                }))
            }),
        )
        .route(
            "/api/fleet/teleport",
            post(|| async {
                Json(json!({
                    "host_id": "h2",
                    "host_name": "mac",
                    "host_web_url": "https://mac.ts.net",
                    "is_self": false,
                    "worktree_path": "/tmp/wt",
                    "branch": "feat/x",
                    "head_sha": "abc123",
                    "wip_applied": true,
                    "imported_checkpoints": 2,
                    "bundle_bytes": 4096
                }))
            }),
        );
    let ws_url = spawn_ws_url(&rt, app);

    let peers = core_fetch_fleet_peers(&ws_url, None).expect("peers");
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].id, "p1");
    assert!(core_delete_fleet_peer(&ws_url, None, "p1"));

    let prefs = core_fetch_synced_prefs(&ws_url, None).expect("prefs");
    assert_eq!(prefs.len(), 1);
    assert_eq!(prefs[0].key, "theme");
    assert_eq!(prefs[0].value, "dark");
    assert!(core_push_synced_prefs(&ws_url, None, prefs));

    let targets =
        core_fetch_matrix_targets(&ws_url, None, Some("/repo".to_owned())).expect("targets");
    assert_eq!(targets.repo_name.as_deref(), Some("redstart"));
    assert_eq!(targets.presets.len(), 1);

    let tp = core_teleport_worktree(
        &ws_url,
        None,
        CoreTeleportWorktreeRequest {
            target_host_id: "h2".to_owned(),
            cwd: "/repo".to_owned(),
            session_id: None,
            source_agent_id: None,
            target_agent_id: None,
            include_wip: true,
            include_checkpoints: true,
        },
    )
    .expect("teleport");
    assert_eq!(tp.host_id, "h2");
    assert_eq!(tp.imported_checkpoints, 2);
}

#[test]
fn audit_regressions_url_safety_html_200_ok_false_and_connection_error_typing() {
    // BiDi override, empty-userinfo `@`, and raw control chars must all be rejected.
    assert!(!core_is_safe_remote_action_url(
        "https://github.com/\u{202E}pr"
    ));
    assert!(!core_is_safe_remote_action_url(
        "https://@github.com/org/repo"
    ));
    assert!(!core_is_safe_remote_action_url(
        "\r\nhttps://github.com/org/repo\r\n"
    ));
    let trimmed_action = core_parse_git_action_result(
        &json!({ "remote_urls": [{ "url": " https://github.com/org/repo/pull/1 ", "label": " PR " }] }).to_string(),
    )
    .expect("trimmed action");
    assert_eq!(
        trimmed_action.remote_urls[0].url,
        "https://github.com/org/repo/pull/1"
    );
    assert_eq!(trimmed_action.remote_urls[0].label, "PR");
    assert!(
        core_parse_git_status("").is_none(),
        "empty git status must fail"
    );

    let rt = tokio::runtime::Runtime::new().expect("rt");
    let quota_hits = Arc::new(AtomicUsize::new(0));
    let quota_hits_srv = Arc::clone(&quota_hits);
    let app = Router::new()
        .route(
            "/api/attention/permission",
            post(|| async { (StatusCode::OK, "<html><body>Sign in</body></html>") }),
        )
        .route(
            "/api/fleet/peers/p-false",
            delete(|| async { Json(json!({ "ok": false })) }),
        )
        .route(
            "/api/fleet/peers/p-html",
            delete(|| async { (StatusCode::OK, "<html></html>") }),
        )
        .route(
            "/api/fleet/schedules/h1/s1/run",
            post(|| async { Json(json!({ "ok": false, "error": "schedule disabled" })) }),
        )
        .route(
            "/acp/api/agents/quota",
            get(move || {
                let hits = Arc::clone(&quota_hits_srv);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::SERVICE_UNAVAILABLE
                }
            }),
        )
        .route(
            "/api/agents/quota",
            get(|| async { Json(json!({ "fetched_at": 1, "agents": [] })) }),
        )
        .route(
            "/workspace/git",
            get(|| async { Json(json!({ "is_repo": true, "branch": "main", "files": [] })) }),
        );
    let ws_url = spawn_ws_url(&rt, app);

    assert_eq!(
        core_attention_respond_permission(&ws_url, None, "claude", "s1", "1", None, true),
        CoreAttentionActionOutcome::Failed,
        "HTML 200 OK must not report Resolved"
    );
    assert!(!core_delete_fleet_peer(&ws_url, None, "p-false"));
    assert!(!core_delete_fleet_peer(&ws_url, None, "p-html"));
    let sched_err = core_run_fleet_schedule(&ws_url, None, "h1", "s1")
        .expect_err("200 OK ok:false must return error");
    assert!(sched_err.to_string().contains("schedule disabled"));
    assert!(
        core_fetch_agent_quota(&ws_url, None, None, true, Some("all".to_owned()), None).is_none()
    );
    assert_eq!(
        quota_hits.load(Ordering::SeqCst),
        1,
        "503 on primary must not retry Candidate 2"
    );
    // Non-ASCII ETag must be ignored cleanly instead of poisoning reqwest HeaderValue.
    assert!(matches!(
        core_poll_git_status(&ws_url, None, "/repo", Some("\"café\"".to_owned())),
        CoreGitStatusPollResult::Updated { .. }
    ));

    // A TCP connection drop mid-request must classify as ConnectionFailed (for self-update IOException).
    let drop_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind drop");
    let drop_port = drop_listener.local_addr().expect("addr").port();
    let drop_thread = std::thread::spawn(move || {
        if let Ok((stream, _)) = drop_listener.accept() {
            drop(stream);
        }
    });
    let drop_ws = format!("ws://127.0.0.1:{drop_port}/acp");
    let err = core_trigger_fleet_update(&drop_ws, None, None, true)
        .expect_err("dropped TCP socket must fail");
    let _ = drop_thread.join();
    assert!(
        matches!(err, RedstartError::ConnectionFailed { .. }),
        "expected ConnectionFailed for self-update restart drop, got {err:?}"
    );
}
