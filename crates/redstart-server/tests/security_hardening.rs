use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex as AsyncMutex;

static SESSION_TEST_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::terminal::TerminalManager;
use redstart_server::web_session::{
    init_session_epoch_store, mint_session_cookie_value, verify_session_cookie_value,
};
#[cfg(unix)]
use redstart_server::workspace::git_status_summary;
use redstart_server::workspace::{git_file_diff, read_workspace_file, read_workspace_raw_file};
#[cfg(unix)]
use redstart_server::workspace_cmd::run_command_stdout_bounded;
use redstart_server::workspace_download::open_workspace_download;
use serde_json::{Value, json};
use tower::ServiceExt;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()))
}

async fn test_router(token: Option<&str>) -> axum::Router {
    let agent = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let state = AppState {
        registry: AgentRegistry::single("test", "Test", agent),
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    build_router_with_db(state, db)
}

#[tokio::test]
async fn query_token_cannot_bypass_login_rate_limiter() {
    let _guard = SESSION_TEST_LOCK.lock().await;
    let secret = "rate-limit-test-secret";
    let router = test_router(Some(secret)).await;
    let valid_cookie = mint_session_cookie_value(secret);

    // Exhaust the 10-failure sliding window using invalid ?token= attempts.
    for i in 0..10 {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/?token=wrong-{i}"))
                    .header(header::HOST, "127.0.0.1:9123")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "invalid ?token= attempt #{i} should return 401"
        );
    }

    // Once rate-limited, even the CORRECT ?token= must return 429 Too Many Requests with Retry-After,
    // never falling through to is_authorized().
    for path in [
        format!("/?token={secret}"),
        format!("/acp/ui?token={secret}"),
    ] {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&path)
                    .header(header::HOST, "127.0.0.1:9123")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(
            resp.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "{path} must return 429 when login rate limiter is active"
        );
        assert_eq!(
            resp.headers()
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
            Some("60")
        );
    }

    // An already-authenticated browser holding a valid session cookie still gets the Web UI.
    let authed_resp = router
        .oneshot(
            Request::builder()
                .uri("/")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::COOKIE, format!("redstart_session={valid_cookie}"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(authed_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn dummy_token_query_param_cannot_bypass_download_fetch_metadata_guard() {
    let _guard = SESSION_TEST_LOCK.lock().await;
    let dir = unique_temp_dir("redstart-sec-dl");
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    tokio::fs::write(dir.join("secret.txt"), b"top-secret-data")
        .await
        .expect("write");
    let cwd = dir.to_string_lossy().into_owned();

    let secret = "download-guard-secret";
    let router = test_router(Some(secret)).await;
    let cookie = mint_session_cookie_value(secret);

    // Cross-port same-site attack appending a bogus ?token= parameter with valid cookie.
    let same_site_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/workspace/download?cwd={cwd}&path=secret.txt&token=bogus"
                ))
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::COOKIE, format!("redstart_session={cookie}"))
                .header("sec-fetch-site", "same-site")
                .header("sec-fetch-dest", "document")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(same_site_resp.status(), StatusCode::FORBIDDEN);

    // Cross-site attack in no-token mode appending a bogus ?token= parameter.
    let open_router = test_router(None).await;
    let cross_site_resp = open_router
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/workspace/download?cwd={cwd}&path=secret.txt&token=x"
                ))
                .header(header::HOST, "127.0.0.1:9123")
                .header("sec-fetch-site", "cross-site")
                .header("sec-fetch-dest", "document")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(cross_site_resp.status(), StatusCode::FORBIDDEN);

    // Frame embed destination is rejected even on same-origin.
    let frame_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/workspace/download?cwd={cwd}&path=secret.txt"))
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::COOKIE, format!("redstart_session={cookie}"))
                .header("sec-fetch-site", "same-origin")
                .header("sec-fetch-dest", "frame")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(frame_resp.status(), StatusCode::FORBIDDEN);

    // Legitimate same-origin browser download succeeds.
    let ok_browser = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/workspace/download?cwd={cwd}&path=secret.txt"))
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::COOKIE, format!("redstart_session={cookie}"))
                .header("sec-fetch-site", "same-origin")
                .header("sec-fetch-dest", "document")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok_browser.status(), StatusCode::OK);

    // Legitimate native client (no Sec-Fetch-* headers) with Bearer token succeeds.
    let ok_native = router
        .oneshot(
            Request::builder()
                .uri(format!("/workspace/download?cwd={cwd}&path=secret.txt"))
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok_native.status(), StatusCode::OK);

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[tokio::test]
async fn logout_revocation_persists_across_epoch_store_reload() {
    let _guard = SESSION_TEST_LOCK.lock().await;
    let dir = unique_temp_dir("redstart-sec-epoch");
    let epoch_path = dir.join("session.epoch");
    let secret = "epoch-persist-secret";

    let e1 = init_session_epoch_store(&epoch_path).expect("init epoch store");
    assert!(e1 >= 2);
    let cookie1 = mint_session_cookie_value(secret);
    assert!(verify_session_cookie_value(&cookie1, secret));

    let router = test_router(Some(secret)).await;
    let logout_resp = router
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/logout")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::ORIGIN, "http://127.0.0.1:9123")
                .header("sec-fetch-site", "same-origin")
                .header(header::COOKIE, format!("redstart_session={cookie1}"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(logout_resp.status(), StatusCode::SEE_OTHER);
    assert!(!verify_session_cookie_value(&cookie1, secret));

    let cookie2 = mint_session_cookie_value(secret);
    assert!(verify_session_cookie_value(&cookie2, secret));

    // Simulate server restart by reloading from the persisted epoch file.
    let e2 = init_session_epoch_store(&epoch_path).expect("reload epoch store");
    assert_eq!(e2, e1 + 1);
    assert!(
        !verify_session_cookie_value(&cookie1, secret),
        "revoked cookie must not resurrect after restart"
    );
    assert!(
        verify_session_cookie_value(&cookie2, secret),
        "post-logout cookie must stay valid after restart"
    );

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_readers_reject_fifos_without_blocking() {
    let dir = unique_temp_dir("redstart-sec-fifo");
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    let fifo = dir.join("ipc.pipe");

    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo");
    assert!(status.success(), "mkfifo should succeed");

    let timeout = Duration::from_secs(2);

    let file_res = tokio::time::timeout(timeout, read_workspace_file(&dir, "ipc.pipe"))
        .await
        .expect("read_workspace_file must not hang on FIFO");
    assert!(file_res.is_err());

    let raw_res = tokio::time::timeout(timeout, read_workspace_raw_file(&dir, "ipc.pipe"))
        .await
        .expect("read_workspace_raw_file must not hang on FIFO");
    assert!(raw_res.is_err());

    let diff_res = tokio::time::timeout(timeout, git_file_diff(&dir, "ipc.pipe"))
        .await
        .expect("git_file_diff must not hang on FIFO")
        .expect("git_file_diff returns empty diff when untracked target is non-regular");
    assert_eq!(diff_res.diff, "");

    let dl_res = tokio::time::timeout(timeout, open_workspace_download(&dir, "ipc.pipe"))
        .await
        .expect("open_workspace_download must not hang on FIFO");
    assert!(dl_res.is_err());

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_strips_inherited_redstart_token() {
    if std::env::var("REDSTART_TOKEN").is_err() {
        let exe = std::env::current_exe().expect("current_exe");
        let status = std::process::Command::new(exe)
            .env("REDSTART_TOKEN", "leaked-master-token-sentinel")
            .args([
                "--exact",
                "terminal_strips_inherited_redstart_token",
                "--nocapture",
            ])
            .status()
            .expect("re-exec test with REDSTART_TOKEN");
        assert!(status.success());
        return;
    }

    let mgr = TerminalManager::default();
    let create_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "terminal/create",
        "params": {
            "command": "sh",
            "args": ["-c", "printf '%s' \"${REDSTART_TOKEN:-UNSET}\""]
        }
    })
    .to_string();
    let create_resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&create_req)
            .await
            .expect("create"),
    )
    .expect("json");
    let term_id = create_resp["result"]["terminalId"]
        .as_str()
        .expect("terminalId")
        .to_owned();

    let wait_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "terminal/wait_for_exit",
        "params": { "terminalId": term_id }
    })
    .to_string();
    let _ = mgr.try_handle_agent_request(&wait_req).await;

    let out_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "terminal/output",
        "params": { "terminalId": term_id }
    })
    .to_string();
    let out_resp: Value =
        serde_json::from_str(&mgr.try_handle_agent_request(&out_req).await.expect("out"))
            .expect("json");
    let output = out_resp["result"]["output"].as_str().unwrap_or("");
    assert_eq!(output, "UNSET");
    assert!(!output.contains("leaked-master-token-sentinel"));
    mgr.kill_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_kill_terminates_grandchild_process_tree() {
    let dir = unique_temp_dir("redstart-sec-pgid");
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    let pid_file = dir.join("grandchild.pid");
    let script = format!("sleep 60 & echo $! > '{}' ; wait", pid_file.display());

    let mgr = TerminalManager::default();
    let create_req = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "terminal/create",
        "params": { "command": "sh", "args": ["-c", script] }
    })
    .to_string();
    let create_resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&create_req)
            .await
            .expect("create"),
    )
    .expect("json");
    let term_id = create_resp["result"]["terminalId"]
        .as_str()
        .expect("terminalId")
        .to_owned();

    // Wait for the shell to spawn the grandchild and record its PID.
    let mut grandchild_pid: Option<String> = None;
    for _ in 0..50 {
        if let Ok(raw) = tokio::fs::read_to_string(&pid_file).await {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                grandchild_pid = Some(trimmed.to_owned());
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let grandchild_pid = grandchild_pid.expect("grandchild pid should be written");

    let alive_before = std::process::Command::new("kill")
        .args(["-0", &grandchild_pid])
        .status()
        .expect("kill -0")
        .success();
    assert!(alive_before, "grandchild should be alive before kill");

    let kill_req = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "terminal/kill",
        "params": { "terminalId": term_id }
    })
    .to_string();
    let _ = mgr.try_handle_agent_request(&kill_req).await;

    let mut terminated = false;
    for _ in 0..80 {
        let still_alive = std::process::Command::new("kill")
            .args(["-0", &grandchild_pid])
            .status()
            .expect("kill -0")
            .success();
        if !still_alive {
            terminated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        terminated,
        "grandchild PID {grandchild_pid} must be terminated when parent terminal is killed"
    );

    mgr.kill_all().await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_enforces_concurrency_limit_and_recovers_across_kill_all_races() {
    let mgr = TerminalManager::default();
    let mut tasks = Vec::new();
    for i in 0..48 {
        let m = mgr.clone();
        tasks.push(tokio::spawn(async move {
            let req = json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "terminal/create",
                "params": { "command": "sleep", "args": ["10"] }
            })
            .to_string();
            let resp: Value =
                serde_json::from_str(&m.try_handle_agent_request(&req).await.expect("handled"))
                    .expect("json");
            resp.get("result").is_some()
        }));
    }

    let mut succeeded = 0usize;
    for handle in tasks {
        if handle.await.expect("join") {
            succeeded += 1;
        }
    }
    assert_eq!(
        succeeded, 32,
        "concurrent creates must never exceed MAX_CONCURRENT_TERMINALS (32)"
    );

    mgr.kill_all().await;

    // Race concurrent creates against kill_all() and verify zero slots leak afterward.
    let mut race_tasks = Vec::new();
    for i in 0..24 {
        let m = mgr.clone();
        race_tasks.push(tokio::spawn(async move {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 100 + i,
                "method": "terminal/create",
                "params": { "command": "sleep", "args": ["10"] }
            })
            .to_string();
            let _ = m.try_handle_agent_request(&req).await;
        }));
    }
    let killer = {
        let m = mgr.clone();
        tokio::spawn(async move {
            for _ in 0..5 {
                m.kill_all().await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    for h in race_tasks {
        let _ = h.await;
    }
    let _ = killer.await;
    mgr.kill_all().await;

    // All 32 slots must be cleanly available after kill_all().
    let mut active_ids = HashSet::new();
    for i in 0..32 {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 200 + i,
            "method": "terminal/create",
            "params": { "command": "true" }
        })
        .to_string();
        let resp: Value =
            serde_json::from_str(&mgr.try_handle_agent_request(&req).await.expect("handled"))
                .expect("json");
        let id = resp["result"]["terminalId"]
            .as_str()
            .expect("all 32 slots should be free after kill_all")
            .to_owned();
        active_ids.insert(id);
    }
    assert_eq!(active_ids.len(), 32);
    mgr.kill_all().await;
}

#[tokio::test]
async fn unauthenticated_logout_cannot_revoke_sessions() {
    let _guard = SESSION_TEST_LOCK.lock().await;
    let dir = unique_temp_dir("redstart-sec-unauth-logout");
    let epoch_path = dir.join("session.epoch");
    let secret = "unauth-logout-secret";

    let e1 = init_session_epoch_store(&epoch_path).expect("init epoch store");
    let cookie1 = mint_session_cookie_value(secret);
    assert!(verify_session_cookie_value(&cookie1, secret));

    let router = test_router(Some(secret)).await;

    // 1. Unauthenticated POST /auth/logout and /acp/auth/logout with no headers must return 401
    //    and MUST NOT revoke existing sessions or bump the persisted epoch file.
    for path in ["/auth/logout", "/acp/auth/logout"] {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(path)
                    .header(header::HOST, "127.0.0.1:9123")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "unauthenticated POST {path} must return 401"
        );
        assert!(resp.headers().contains_key(header::X_CONTENT_TYPE_OPTIONS));
    }

    // 2. Forged/invalid session cookie with same-origin headers must also be rejected with 401.
    let bad_cookie_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/logout")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::ORIGIN, "http://127.0.0.1:9123")
                .header("sec-fetch-site", "same-origin")
                .header(header::COOKIE, "redstart_session=v1.999.forged")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bad_cookie_resp.status(), StatusCode::UNAUTHORIZED);

    // Existing valid cookie and persisted epoch must remain completely untouched.
    assert!(
        verify_session_cookie_value(&cookie1, secret),
        "unauthenticated logout attempts must not revoke valid sessions"
    );
    let persisted: u64 = tokio::fs::read_to_string(&epoch_path)
        .await
        .expect("read epoch")
        .trim()
        .parse()
        .expect("u64 epoch");
    assert_eq!(persisted, e1);

    // 3. Authenticated logout (Bearer token) still revokes sessions cleanly.
    let authed_resp = router
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/logout")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(authed_resp.status(), StatusCode::SEE_OTHER);
    assert!(!verify_session_cookie_value(&cookie1, secret));

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[cfg(unix)]
#[tokio::test]
async fn agent_strips_inherited_redstart_token() {
    if std::env::var("REDSTART_TOKEN").is_err() {
        let exe = std::env::current_exe().expect("current_exe");
        let status = std::process::Command::new(exe)
            .env("REDSTART_TOKEN", "leaked-agent-token-sentinel")
            .args([
                "--exact",
                "agent_strips_inherited_redstart_token",
                "--nocapture",
            ])
            .status()
            .expect("re-exec test with REDSTART_TOKEN");
        assert!(status.success());
        return;
    }

    let handle = AgentHandle::spawn(
        "sh".to_owned(),
        vec![
            "-c".to_owned(),
            "printf '{\"token\":\"%s\"}\\n' \"${REDSTART_TOKEN:-UNSET}\"; sleep 5".to_owned(),
        ],
        None,
    );
    let mut rx = handle.subscribe();
    let frame = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("agent should emit stdout line promptly")
        .expect("broadcast frame");
    assert_eq!(frame.line, r#"{"token":"UNSET"}"#);
    assert!(!frame.line.contains("leaked-agent-token-sentinel"));
    handle.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_kill_all_waits_for_process_tree_termination() {
    let dir = unique_temp_dir("redstart-sec-killall-wait");
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    let pid_file = dir.join("grandchild.pid");
    let script = format!("sleep 60 & echo $! > '{}' ; wait", pid_file.display());

    let mgr = TerminalManager::default();
    let create_req = json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "terminal/create",
        "params": { "command": "sh", "args": ["-c", script] }
    })
    .to_string();
    let create_resp: Value = serde_json::from_str(
        &mgr.try_handle_agent_request(&create_req)
            .await
            .expect("create"),
    )
    .expect("json");
    assert!(create_resp["result"]["terminalId"].is_string());

    let mut grandchild_pid: Option<String> = None;
    for _ in 0..50 {
        if let Ok(raw) = tokio::fs::read_to_string(&pid_file).await {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                grandchild_pid = Some(trimmed.to_owned());
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let grandchild_pid = grandchild_pid.expect("grandchild pid should be written");
    assert!(
        std::process::Command::new("kill")
            .args(["-0", &grandchild_pid])
            .status()
            .expect("kill -0")
            .success(),
        "grandchild should be alive before kill_all"
    );

    // kill_all() must not return until the child process tree is killed and reaped.
    // On Linux, `kill -0` can still succeed briefly while PID 1 reaps a SIGKILL'd grandchild
    // zombie, so wait up to 500ms (far shorter than `sleep 60`) for kernel reap completion.
    mgr.kill_all().await;

    let mut terminated = false;
    for _ in 0..20 {
        let still_alive = std::process::Command::new("kill")
            .args(["-0", &grandchild_pid])
            .status()
            .expect("kill -0")
            .success();
        if !still_alive {
            terminated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        terminated,
        "grandchild PID {grandchild_pid} must be terminated when kill_all() returns"
    );

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[cfg(target_os = "linux")]
async fn terminal_rpc(mgr: &TerminalManager, id: u64, method: &str, params: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })
    .to_string();
    serde_json::from_str(&mgr.try_handle_agent_request(&req).await.expect("handled")).expect("json")
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn terminal_release_holds_slot_until_process_cleanup_completes() {
    let mgr = TerminalManager::default();

    // Fill 31 slots with long-running commands.
    for i in 0..31u64 {
        let resp = terminal_rpc(
            &mgr,
            400 + i,
            "terminal/create",
            json!({ "command": "sleep", "args": ["10"] }),
        )
        .await;
        assert!(resp["result"]["terminalId"].is_string());
    }

    // Slot 32 spawns an escaped setsid grandchild holding stdout open for 1s so the monitor task
    // must wait for PIPE_DRAIN_TIMEOUT (250ms) before dropping its semaphore permit.
    let resp32 = terminal_rpc(
        &mgr,
        432,
        "terminal/create",
        json!({
            "command": "sh",
            "args": ["-c", "setsid sh -c 'sleep 1' </dev/null & echo ready; sleep 10"]
        }),
    )
    .await;
    let term32 = resp32["result"]["terminalId"]
        .as_str()
        .expect("slot 32 terminalId")
        .to_owned();

    // Wait until the shell has launched the setsid grandchild and printed "ready".
    let mut ready = false;
    for _ in 0..50 {
        let out_resp = terminal_rpc(
            &mgr,
            433,
            "terminal/output",
            json!({ "terminalId": term32 }),
        )
        .await;
        if out_resp["result"]["output"]
            .as_str()
            .unwrap_or("")
            .contains("ready")
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(ready, "slot 32 should print ready");

    // Release slot 32 while its monitor task still has to drain/abort the held stdout pipe.
    let _ = terminal_rpc(
        &mgr,
        434,
        "terminal/release",
        json!({ "terminalId": term32 }),
    )
    .await;

    // Immediately attempting to allocate a new slot must fail because slot 32's cleanup is still in flight.
    let immediate_resp =
        terminal_rpc(&mgr, 435, "terminal/create", json!({ "command": "true" })).await;
    assert!(
        immediate_resp.get("error").is_some(),
        "slot permit must remain held until released process tree and pipe tasks finish cleanup"
    );

    // Once PIPE_DRAIN_TIMEOUT (250ms) elapses and cleanup completes, the slot becomes available again.
    tokio::time::sleep(Duration::from_millis(350)).await;
    let retry_resp = terminal_rpc(&mgr, 436, "terminal/create", json!({ "command": "true" })).await;
    assert!(
        retry_resp["result"]["terminalId"].is_string(),
        "slot permit must be released once cleanup completes"
    );

    mgr.kill_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn bounded_command_enforces_timeout_truncation_and_reaps_children() {
    let dir = unique_temp_dir("redstart-sec-cmd-bounds");
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    let pid_file = dir.join("sleep.pid");

    // 1. Timeout kills and reaps the stalled child process tree promptly.
    let mut hang_cmd = tokio::process::Command::new("sh");
    hang_cmd.args([
        "-c",
        &format!("sleep 60 & echo $! > '{}' ; wait", pid_file.display()),
    ]);
    let start = std::time::Instant::now();
    let hang_res =
        run_command_stdout_bounded(hang_cmd, 64 * 1024, Duration::from_millis(200)).await;
    assert!(hang_res.is_err(), "stalled command must time out");
    assert!(
        hang_res
            .as_ref()
            .err()
            .is_some_and(|e| e.contains("timed out")),
        "expected timeout error, got: {hang_res:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "timed out command must not stall handler"
    );
    if let Ok(raw_pid) = tokio::fs::read_to_string(&pid_file).await {
        let pid = raw_pid.trim();
        if !pid.is_empty() {
            // Poll briefly: on Linux, a SIGKILLed grandchild reparented to PID 1 can stay visible
            // to `kill -0` as a zombie for a few milliseconds until PID 1 reaps it.
            let mut terminated = false;
            for _ in 0..80 {
                let still_alive = std::process::Command::new("kill")
                    .args(["-0", pid])
                    .status()
                    .expect("kill -0")
                    .success();
                if !still_alive {
                    terminated = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                terminated,
                "timed out child tree PID {pid} must be terminated"
            );
        }
    }

    // 2. Output cap truncates noisy stdout and terminates the command promptly.
    let mut noisy_cmd = tokio::process::Command::new("sh");
    noisy_cmd.args(["-c", "yes 0123456789abcdef"]);
    let (bytes, truncated) = run_command_stdout_bounded(noisy_cmd, 4096, Duration::from_secs(2))
        .await
        .expect("bounded noisy command should truncate cleanly");
    assert!(truncated);
    assert_eq!(bytes.len(), 4096);

    // 3. git_status_summary works cleanly through bounded git execution.
    let repo = dir.join("repo");
    tokio::fs::create_dir_all(&repo).await.expect("mkdir repo");
    assert!(
        std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .arg("init")
            .status()
            .expect("git init")
            .success()
    );
    tokio::fs::write(repo.join("hello.txt"), "hello\n")
        .await
        .expect("write");
    let status = git_status_summary(&repo).await;
    assert!(status.is_repo);
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].path, "hello.txt");

    let _ = tokio::fs::remove_dir_all(&dir).await;
}
