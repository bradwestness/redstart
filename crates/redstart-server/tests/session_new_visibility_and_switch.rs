use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tower::ServiceExt;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p =
            std::env::temp_dir().join(format!("redstart-new-vis-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Mock ACP agent that:
/// - Supports `session/list` and `session/close`
/// - Omits newly created `session/new` sessions from `session/list` until a prompt is sent
/// - Rejects `session/load` for closed/unknown sessions
/// - Records every `session/close` call in `result._meta.closed` of `session/list`
const UNSENT_NEW_SESSION_MOCK: &str = r#"
import os, sys, json

base_cwd = sys.argv[1] if len(sys.argv) > 1 else "/tmp"
new_counter = 0
closed_sessions = []

def send(obj):
    print(json.dumps(obj), flush=True)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-unsent", "version": "1.0"},
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"list": {}, "close": {}},
                },
            },
        })
    elif method == "session/list":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessions": [
                    {
                        "sessionId": "s-existing-1",
                        "title": "Existing History",
                        "cwd": base_cwd,
                        "updatedAt": 1700000000,
                    }
                ],
                "_meta": {"closed": list(closed_sessions)},
            },
        })
    elif method == "session/new":
        new_counter += 1
        sid = f"s-fresh-{new_counter}"
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": sid,
                "configOptions": [{"id": "mode", "name": "Mode", "currentValue": "code", "options": []}],
            },
        })
    elif method == "session/load":
        sid = (msg.get("params") or {}).get("sessionId", "")
        if sid == "s-existing-1":
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "Historical reply"},
                    },
                },
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {}})
        else:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32004, "message": f"session_not_found: {sid}"},
            })
    elif method == "session/close":
        sid = (msg.get("params") or {}).get("sessionId", "")
        closed_sessions.append(sid)
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif req_id is not None:
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
"#;

async fn get_json(router: &axum::Router, uri: &str) -> Value {
    let resp = router
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .expect("get request");
    assert_eq!(resp.status(), StatusCode::OK, "GET {uri} failed");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("valid json")
}

async fn post_json(router: &axum::Router, uri: &str, payload: Value) -> Value {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .expect("post request");
    assert_eq!(resp.status(), StatusCode::OK, "POST {uri} failed");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("valid json")
}

async fn spawn_unsent_mock_router(
    tmp: &TestDir,
    workspace: &TestDir,
) -> (
    axum::Router,
    redstart_server::agent::AgentHandle,
    ServerDb,
    AgentRegistry,
) {
    let script_path = tmp.path().join("mock_unsent.py");
    std::fs::write(&script_path, UNSENT_NEW_SESSION_MOCK).expect("write mock script");

    let db = ServerDb::open_in_memory().await.expect("open db");
    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec![
            "-u".to_owned(),
            script_path.display().to_string(),
            workspace.path().display().to_string(),
        ],
        cwd: Some(workspace.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(workspace.path().to_path_buf()));
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );
    let agent = registry.get_or_spawn("mock").expect("mock handle");
    let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !agent.is_running() && tokio::time::Instant::now() < wait_deadline {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(agent.is_running(), "mock agent should be running");
    let init = agent
        .call_internal_rpc(
            "rs-cat-init-1",
            json!({"jsonrpc": "2.0", "id": "rs-cat-init-1", "method": "initialize", "params": {"protocolVersion": 1}})
                .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("init");
    assert!(init.get("error").is_none());
    (router, agent, db, registry)
}

async fn create_client_session(
    agent: &redstart_server::agent::AgentHandle,
    rpc_id: i64,
    cwd: &str,
) -> String {
    let mut rx = agent.subscribe();
    agent
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "method": "session/new",
                "params": {"cwd": cwd, "mcpServers": []}
            })
            .to_string(),
        )
        .await
        .expect("send session/new");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let frame = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("frame timeout")
            .expect("frame recv");
        if let Ok(v) = serde_json::from_str::<Value>(&frame.line)
            && v.get("id") == Some(&json!(rpc_id))
        {
            return v["result"]["sessionId"]
                .as_str()
                .expect("sessionId")
                .to_owned();
        }
    }
    panic!("timed out waiting for session/new response");
}

#[tokio::test]
async fn new_unsent_session_surfaces_live_in_catalog_and_survives_switching_away() {
    let tmp = TestDir::new("unsent-new");
    let workspace = TestDir::new("unsent-ws");
    let (router, agent, db, registry) = spawn_unsent_mock_router(&tmp, &workspace).await;
    let cwd = workspace.path().display().to_string();

    // 1. Create a fresh user session via client-style numeric JSON-RPC id (not internal bg).
    let created_sid = create_client_session(&agent, 42, &cwd).await;
    assert_eq!(created_sid, "s-fresh-1");

    // 2. Immediately visible in BOTH /api/sessions and /api/fleet/sessions as live_local even though
    //    the upstream agent omits unsent sessions from session/list.
    let cat = get_json(&router, "/api/sessions?agent=mock").await;
    let fresh_in_cat = cat["sessions"]
        .as_array()
        .expect("sessions array")
        .iter()
        .find(|s| s["session_id"] == created_sid)
        .expect("fresh unsent session must appear in /api/sessions");
    assert_eq!(fresh_in_cat["live_state"], "live_local");
    assert_eq!(fresh_in_cat["cwd"], workspace.path().display().to_string());
    assert!(fresh_in_cat["updated_at"].as_i64().unwrap_or(0) > 0);

    let fleet = get_json(&router, "/api/fleet/sessions?limit=30").await;
    let fresh_in_fleet = fleet["sessions"]
        .as_array()
        .expect("fleet sessions")
        .iter()
        .find(|s| s["session_id"] == created_sid)
        .expect("fresh unsent session must appear in /api/fleet/sessions");
    assert_eq!(fresh_in_fleet["live_state"], "live_local");

    // 3. Switch away to s-existing-1 (which triggers auto-close sweep via /open and /api/state).
    let open_old = post_json(
        &router,
        "/api/sessions/s-existing-1/open",
        json!({"agent_id": "mock", "cwd": workspace.path().display().to_string(), "mcp_servers": []}),
    )
    .await;
    assert_eq!(open_old["loaded_from_agent"], true);
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "mock", "active_session_id": "s-existing-1"}),
    )
    .await;

    // 4. Verify s-fresh-1 was NOT auto-closed and STILL appears live in /api/fleet/sessions,
    //    and can be reopened cleanly with its cached configOptions.
    let list_check = agent
        .call_internal_rpc(
            "rs-cat-check-1",
            json!({"jsonrpc": "2.0", "id": "rs-cat-check-1", "method": "session/list", "params": {}})
                .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("session/list check");
    let closed: Vec<&str> = list_check["result"]["_meta"]["closed"]
        .as_array()
        .map_or_default(|a| a.iter().filter_map(Value::as_str).collect());
    assert!(
        !closed.contains(&"s-fresh-1"),
        "switching away must NOT auto-close a live empty user session; closed={closed:?}"
    );

    let fleet_after = get_json(&router, "/api/fleet/sessions?limit=30").await;
    assert!(
        fleet_after["sessions"]
            .as_array()
            .expect("fleet sessions")
            .iter()
            .any(|s| s["session_id"] == "s-fresh-1" && s["live_state"] == "live_local"),
        "s-fresh-1 must stay visible and live_local after switching away"
    );

    let reopen = post_json(
        &router,
        "/api/sessions/s-fresh-1/open",
        json!({"agent_id": "mock", "cwd": workspace.path().display().to_string(), "mcp_servers": []}),
    )
    .await;
    assert_eq!(reopen["loaded_from_agent"], true);
    assert_eq!(reopen["cwd"], workspace.path().display().to_string());
    assert_eq!(reopen["config_options"][0]["id"], "mode");

    // 5. Verify SQLite session_meta persisted agent_id, cwd, and non-zero updated_at for s-fresh-1.
    let stored = db
        .get_session_meta("s-fresh-1")
        .await
        .expect("get_session_meta")
        .expect("session_meta row for s-fresh-1");
    assert_eq!(stored.agent_id.as_deref(), Some("mock"));
    assert_eq!(
        stored.cwd.as_deref(),
        Some(workspace.path().display().to_string().as_str())
    );
    assert!(stored.updated_at > 0);

    registry.shutdown_all();
}

#[tokio::test]
async fn auto_close_sweep_not_starved_by_live_empty_sessions_at_front() {
    let tmp = TestDir::new("hol-sweep");
    let workspace = TestDir::new("hol-ws");
    let (router, agent, _db, registry) = spawn_unsent_mock_router(&tmp, &workspace).await;
    let cwd = workspace.path().display().to_string();

    // 1. Create 33 unsent user sessions at indices 0..33 of loaded_order (> AUTO_CLOSE_MAX_PER_PASS=32).
    let mut fresh_ids = Vec::with_capacity(33);
    for i in 1..=33_i64 {
        let sid = create_client_session(&agent, 100 + i, &cwd).await;
        fresh_ids.push(sid);
    }
    assert_eq!(fresh_ids.len(), 33);

    // 2. Load s-existing-1 after all 33 unsent sessions so it sits behind 32 skipped live_empty
    //    candidates when switching back to fresh_ids[0].
    let open_existing = post_json(
        &router,
        "/api/sessions/s-existing-1/open",
        json!({"agent_id": "mock", "cwd": cwd, "mcp_servers": []}),
    )
    .await;
    assert_eq!(open_existing["loaded_from_agent"], true);

    // 3. Switch active session back to fresh_ids[0] to trigger run_auto_close_sweep.
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "mock", "active_session_id": fresh_ids[0]}),
    )
    .await;

    // 4. Poll session/list _meta.closed until s-existing-1 is auto-closed despite 32 live_empty
    //    sessions sitting ahead of it in loaded_order.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut seq = 1u64;
    let mut closed: Vec<String> = Vec::new();
    while tokio::time::Instant::now() < deadline {
        let req_id = format!("rs-cat-hol-{seq}");
        seq += 1;
        let list_check = agent
            .call_internal_rpc(
                &req_id,
                json!({"jsonrpc": "2.0", "id": req_id, "method": "session/list", "params": {}})
                    .to_string(),
                Duration::from_secs(5),
            )
            .await
            .expect("session/list check");
        closed = list_check["result"]["_meta"]["closed"]
            .as_array()
            .map_or_default(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        if closed.iter().any(|s| s == "s-existing-1") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    assert!(
        closed.iter().any(|s| s == "s-existing-1"),
        "s-existing-1 must be auto-closed even behind 32 skipped live_empty sessions; closed={closed:?}"
    );
    for fresh in &fresh_ids {
        assert!(
            !closed.contains(fresh),
            "live_empty user session {fresh} must remain exempt from auto-close; closed={closed:?}"
        );
    }

    registry.shutdown_all();
}

#[tokio::test]
async fn background_non_user_live_empty_session_does_not_leak_into_fleet_catalog() {
    let tmp = TestDir::new("bg-no-leak");
    let workspace = TestDir::new("bg-ws");
    let (router, agent, db, registry) = spawn_unsent_mock_router(&tmp, &workspace).await;
    let cwd = workspace.path().display().to_string();

    // 1. Create an internal background session (sched-* prefix -> is_user = false).
    let bg_resp = agent
        .call_internal_rpc(
            "sched-42-new",
            json!({
                "jsonrpc": "2.0",
                "id": "sched-42-new",
                "method": "session/new",
                "params": {"cwd": cwd, "mcpServers": []}
            })
            .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("bg session/new");
    let bg_sid = bg_resp["result"]["sessionId"]
        .as_str()
        .expect("bg sessionId")
        .to_owned();

    // 2. Wait until the indexer persists the session_meta row for the background session so
    //    collect_host_all_sessions exercises the meta_list fallback path.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if db
            .get_session_meta(&bg_sid)
            .await
            .expect("get_session_meta")
            .is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        db.get_session_meta(&bg_sid)
            .await
            .expect("get_session_meta")
            .is_some(),
        "background session_meta row must exist before asserting catalog isolation"
    );

    // 3. Also create a real user unsent session to verify user sessions still surface live_local.
    let user_sid = create_client_session(&agent, 99, &cwd).await;

    for uri in [
        "/api/sessions?agent=mock",
        "/api/sessions/all?limit=30",
        "/api/fleet/sessions?limit=30",
    ] {
        let resp = get_json(&router, uri).await;
        let sessions = resp["sessions"].as_array().expect("sessions array");
        assert!(
            !sessions.iter().any(|s| s["session_id"] == bg_sid),
            "unsent background session {bg_sid} must NOT leak into {uri}: {sessions:?}"
        );
        assert!(
            sessions
                .iter()
                .any(|s| s["session_id"] == user_sid && s["live_state"] == "live_local"),
            "user unsent session {user_sid} must still appear live_local in {uri}: {sessions:?}"
        );
    }

    registry.shutdown_all();
}
