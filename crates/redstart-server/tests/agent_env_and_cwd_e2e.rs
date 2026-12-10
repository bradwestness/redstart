use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use redstart_server::agent::AgentHandle;
use redstart_server::agent_env::{
    global_agent_env_path, per_agent_env_path, set_config_dir_from_env_file,
};
use redstart_server::db::ServerDb;
use redstart_server::env_file::write_private_file;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tower::ServiceExt;

static CONFIG_DIR_LOCK: Mutex<()> = Mutex::const_new(());
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("redstart-e2e-{tag}-{}-{n}", std::process::id()));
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

struct ConfigDirGuard;

impl Drop for ConfigDirGuard {
    fn drop(&mut self) {
        set_config_dir_from_env_file(None);
    }
}

/// Mock ACP agent that:
/// 1) Reports `GOOGLE_CLOUD_PROJECT`, `OMP_PROFILE`, and whether `REDSTART_TOKEN` leaked in
///    `initialize.result.agentInfo.version`.
/// 2) Advertises a session in `SESSION_CWD` via `session/list`.
/// 3) Rejects `session/load` with `ACP session load was cancelled` unless `params.cwd` matches
///    `SESSION_CWD` verbatim (reproducing strict `omp` switchSession semantics).
/// 4) Echoes `params.cwd` back in `session/new` as `result._meta.echoCwd`.
const STRICT_ACP_MOCK: &str = r#"
import os, sys, json

session_cwd = os.environ.get("MOCK_SESSION_CWD", "/tmp")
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
        proj = os.environ.get("GOOGLE_CLOUD_PROJECT", "")
        prof = os.environ.get("OMP_PROFILE", "")
        leaked = "LEAKED" if os.environ.get("REDSTART_TOKEN") else "CLEAN"
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-omp", "version": f"{proj}|{prof}|{leaked}"},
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
                        "sessionId": "s-strict-1",
                        "title": "\ue702 Strict OMP Session",
                        "cwd": session_cwd,
                    },
                    {
                        "sessionId": "s-strict-2",
                        "title": "\U000f024b Second OMP Session",
                        "cwd": session_cwd,
                    },
                ]
            },
        })
    elif method == "session/close":
        sid = msg.get("params", {}).get("sessionId")
        if sid:
            closed_sessions.append(sid)
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "mock/closed":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"closed": closed_sessions}})
    elif method == "session/load":
        params = msg.get("params", {})
        sid = params.get("sessionId")
        got_cwd = params.get("cwd")
        if sid == "s-strict-1" and got_cwd != session_cwd:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32603,
                    "message": "Internal error",
                    "data": {"details": f"ACP session load was cancelled: {sid} (got {got_cwd}, expected {session_cwd})"},
                },
            })
        else:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "content": {"type": "text", "text": "Loaded from exact cwd"},
                    },
                },
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/new":
        got_cwd = msg.get("params", {}).get("cwd", "")
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "s-new-healed", "_meta": {"echoCwd": got_cwd}},
        })
"#;

async fn read_json_body(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

async fn wait_for_running(handle: &AgentHandle) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if handle.is_running() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("agent did not become running in time");
}

#[tokio::test]
async fn agent_env_injects_overrides_strips_token_and_reloads_on_restart() {
    let _lock = CONFIG_DIR_LOCK.lock().await;
    let cfg_dir = TestDir::new("cfg");
    let fake_env_file = cfg_dir.path().join("server.env");
    set_config_dir_from_env_file(Some(&fake_env_file));
    let _guard = ConfigDirGuard;

    write_private_file(
        &global_agent_env_path(cfg_dir.path()),
        b"GOOGLE_CLOUD_PROJECT=proj-v1\nREDSTART_TOKEN=should-not-leak\n",
    )
    .expect("write global");
    write_private_file(
        &per_agent_env_path(cfg_dir.path(), "omp").expect("omp env"),
        b"OMP_PROFILE=work-v1\n",
    )
    .expect("write omp");

    let work_dir = TestDir::new("work");
    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Oh My Pi".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STRICT_ACP_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(work_dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: Some(Arc::new("secret-tok".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );

    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    let init1 = agent
        .call_internal_rpc(
            "init-1",
            json!({"jsonrpc": "2.0", "id": "init-1", "method": "initialize", "params": {"protocolVersion": 1}}).to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("init-1");
    assert_eq!(
        init1["result"]["agentInfo"]["version"],
        "proj-v1|work-v1|CLEAN"
    );

    // Update agent.env & agent.omp.env on disk, then trigger POST /api/agents/omp/restart.
    write_private_file(
        &global_agent_env_path(cfg_dir.path()),
        b"GOOGLE_CLOUD_PROJECT=proj-v2\n",
    )
    .expect("update global");
    write_private_file(
        &per_agent_env_path(cfg_dir.path(), "omp").expect("omp env"),
        b"OMP_PROFILE=work-v2\n",
    )
    .expect("update omp");

    let gen_before = *agent.child_generation().borrow();
    let restart_req = Request::builder()
        .method("POST")
        .uri("/api/agents/omp/restart")
        .header("Authorization", "Bearer secret-tok")
        .body(Body::empty())
        .expect("req");
    let resp = router.clone().oneshot(restart_req).await.expect("restart");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json_body(resp).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["restarted"], true);

    // Wait for child generation to advance and new process to become running.
    let mut gen_rx = agent.child_generation();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while *gen_rx.borrow() == gen_before {
        tokio::time::timeout_at(deadline, gen_rx.changed())
            .await
            .expect("gen advance timeout")
            .expect("watch open");
    }
    wait_for_running(&agent).await;

    let init2 = agent
        .call_internal_rpc(
            "init-2",
            json!({"jsonrpc": "2.0", "id": "init-2", "method": "initialize", "params": {"protocolVersion": 1}}).to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("init-2");
    assert_eq!(
        init2["result"]["agentInfo"]["version"],
        "proj-v2|work-v2|CLEAN"
    );

    registry.shutdown_all();
}

async fn get_json(router: &axum::Router, uri: &str) -> Value {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("get");
    assert_eq!(resp.status(), StatusCode::OK);
    read_json_body(resp).await
}

async fn post_json(router: &axum::Router, uri: &str, body: Value) -> Value {
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("req"),
        )
        .await
        .expect("post");
    assert_eq!(resp.status(), StatusCode::OK);
    read_json_body(resp).await
}

async fn wait_for_closed_session(agent: &AgentHandle, expected_sid: &str) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut seq = 1u64;
    loop {
        let req_id = format!("check-closed-{seq}");
        seq += 1;
        let resp = agent
            .call_internal_rpc(
                &req_id,
                json!({"jsonrpc": "2.0", "id": req_id, "method": "mock/closed", "params": {}})
                    .to_string(),
                Duration::from_secs(2),
            )
            .await
            .expect("mock/closed");
        let list: Vec<String> = resp["result"]["closed"].as_array().map_or_default(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        });
        if list.iter().any(|s| s == expected_sid) {
            return list;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{expected_sid} was not auto-closed; closed={list:?}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn strict_session_load_uses_authoritative_cwd_and_self_heals_deleted_dirs() {
    let _lock = CONFIG_DIR_LOCK.lock().await;
    let cfg_dir = TestDir::new("cfg");
    let fake_env_file = cfg_dir.path().join("server.env");
    set_config_dir_from_env_file(Some(&fake_env_file));
    let _guard = ConfigDirGuard;

    let default_repo = TestDir::new("def-repo");
    let session_repo = TestDir::new("sess-repo");
    let deleted_dir = default_repo.path().join("deleted-temp-dir");
    assert!(!Path::new(&deleted_dir).exists());

    write_private_file(
        &per_agent_env_path(cfg_dir.path(), "omp").expect("omp env"),
        format!("MOCK_SESSION_CWD={}\n", session_repo.path().display()).as_bytes(),
    )
    .expect("write mock cwd env");

    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Oh My Pi".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STRICT_ACP_MOCK.to_owned()],
        cwd: Some(default_repo.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(default_repo.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    db.update_client_state(
        Some("omp"),
        Some("s-strict-1"),
        Some(&deleted_dir.display().to_string()),
        None,
    )
    .await
    .expect("seed state");

    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );

    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    // 1. GET /api/state must self-heal the deleted active_cwd to default_repo.
    let state_json = get_json(&router, "/api/state").await;
    let canon_default = std::fs::canonicalize(default_repo.path())
        .expect("canon default")
        .display()
        .to_string();
    assert_eq!(state_json["active_cwd"], canon_default);

    // 2. Populate authoritative session_cwds via GET /api/sessions?agent=omp and verify leading
    //    PUA/Nerd Font icon prefixes are stripped from session titles.
    let catalog_json = get_json(&router, "/api/sessions?agent=omp").await;
    assert_eq!(catalog_json["sessions"][0]["title"], "Strict OMP Session");
    assert_eq!(catalog_json["sessions"][1]["title"], "Second OMP Session");

    // 3. Open s-strict-1 while passing a mismatched/deleted client cwd.
    let open_json = post_json(
        &router,
        "/api/sessions/s-strict-1/open",
        json!({
            "agent_id": "omp",
            "cwd": deleted_dir.display().to_string(),
            "mcp_servers": []
        }),
    )
    .await;
    assert_eq!(open_json["loaded_from_agent"], true);
    assert_eq!(open_json["cwd"], session_repo.path().display().to_string());
    assert_eq!(open_json["items"][0]["body"], "Loaded from exact cwd");

    // 3b. Switch to s-strict-2: because the agent advertises `sessionCapabilities.close`,
    //     idle s-strict-1 must be automatically closed via `session/close` while s-strict-2 stays open.
    let _ = post_json(
        &router,
        "/api/sessions/s-strict-2/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    let closed_list = wait_for_closed_session(&agent, "s-strict-1").await;
    assert!(closed_list.iter().any(|s| s == "s-strict-1"));
    assert!(!closed_list.iter().any(|s| s == "s-strict-2"));

    // 4. session/new with a deleted cwd must self-heal to default_repo before hitting the agent.
    let new_resp = agent
        .call_internal_rpc(
            "new-healed",
            json!({
                "jsonrpc": "2.0",
                "id": "new-healed",
                "method": "session/new",
                "params": {"cwd": deleted_dir.display().to_string(), "mcpServers": []}
            })
            .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("new-healed");
    assert_eq!(new_resp["result"]["_meta"]["echoCwd"], canon_default);

    registry.shutdown_all();
}

#[cfg(unix)]
const GRANDCHILD_MOCK: &str = r#"
import json, subprocess, sys

gc = subprocess.Popen(["sleep", "60"])

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": msg.get("id"),
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "gc-mock", "version": str(gc.pid)},
                "agentCapabilities": {},
            },
        }), flush=True)
"#;

#[cfg(unix)]
async fn wait_for_pid_exit(raw_pid: i32) {
    let pid = rustix::process::Pid::from_raw(raw_pid).expect("valid pid");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if rustix::process::test_kill_process(pid).is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("grandchild pid {raw_pid} survived agent restart/shutdown");
}

#[cfg(unix)]
#[tokio::test]
async fn agent_restart_and_shutdown_terminate_grandchild_process_group() {
    let work_dir = TestDir::new("gc-work");
    let agent = AgentHandle::spawn_with_id(
        Some("gc-test".to_owned()),
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), GRANDCHILD_MOCK.to_owned()],
        Some(work_dir.path().to_path_buf()),
    );
    wait_for_running(&agent).await;

    let init1 = agent
        .call_internal_rpc(
            "gc-init-1",
            json!({"jsonrpc": "2.0", "id": "gc-init-1", "method": "initialize", "params": {"protocolVersion": 1}}).to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("init-1");
    let gc1_pid: i32 = init1["result"]["agentInfo"]["version"]
        .as_str()
        .expect("gc1 pid str")
        .parse()
        .expect("gc1 pid int");
    assert!(
        rustix::process::test_kill_process(rustix::process::Pid::from_raw(gc1_pid).unwrap())
            .is_ok(),
        "grandchild 1 should be alive before restart"
    );

    let mut gen_rx = agent.child_generation();
    let gen_before = *gen_rx.borrow();
    agent.restart();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while *gen_rx.borrow() == gen_before {
        tokio::time::timeout_at(deadline, gen_rx.changed())
            .await
            .expect("restart gen advance")
            .expect("watch open");
    }
    wait_for_pid_exit(gc1_pid).await;
    wait_for_running(&agent).await;

    let init2 = agent
        .call_internal_rpc(
            "gc-init-2",
            json!({"jsonrpc": "2.0", "id": "gc-init-2", "method": "initialize", "params": {"protocolVersion": 1}}).to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("init-2");
    let gc2_pid: i32 = init2["result"]["agentInfo"]["version"]
        .as_str()
        .expect("gc2 pid str")
        .parse()
        .expect("gc2 pid int");
    assert_ne!(gc1_pid, gc2_pid);
    assert!(
        rustix::process::test_kill_process(rustix::process::Pid::from_raw(gc2_pid).unwrap())
            .is_ok(),
        "grandchild 2 should be alive before shutdown"
    );

    agent.shutdown();
    wait_for_pid_exit(gc2_pid).await;
}

const STALE_OPEN_MOCK: &str = r#"
import json, sys

held_slow_id = None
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
                "agentInfo": {"name": "stale-open-mock", "version": "1"},
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"close": {}},
                },
            },
        })
    elif method == "session/new":
        if isinstance(req_id, str) and (req_id.startswith("sched-") or req_id.startswith("delegate-")):
            sid = f"s-bg-{req_id}"
        else:
            sid = "s-new"
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid}})
    elif method == "session/load":
        sid = msg.get("params", {}).get("sessionId")
        if sid == "s-slow" and held_slow_id is None:
            held_slow_id = req_id
        else:
            send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "mock/status":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"slow_held": held_slow_id is not None}})
    elif method == "mock/release_slow":
        if held_slow_id is not None:
            send({"jsonrpc": "2.0", "id": held_slow_id, "result": {}})
            held_slow_id = None
        send({"jsonrpc": "2.0", "id": req_id, "result": {"ok": True}})
    elif method == "session/close":
        sid = msg.get("params", {}).get("sessionId")
        if sid:
            closed_sessions.append(sid)
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "mock/closed":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"closed": closed_sessions}})
"#;

async fn wait_for_slow_held(agent: &AgentHandle, id_prefix: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut poll_seq = 1u64;
    loop {
        let id = format!("{id_prefix}-{poll_seq}");
        poll_seq += 1;
        let resp = agent
            .call_internal_rpc(
                &id,
                json!({"jsonrpc": "2.0", "id": id, "method": "mock/status", "params": {}})
                    .to_string(),
                Duration::from_secs(2),
            )
            .await
            .expect("mock/status");
        if resp["result"]["slow_held"] == true {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "s-slow session/load never reached mock"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn stale_slow_open_does_not_clobber_newer_active_session() {
    let work_dir = TestDir::new("stale-open");
    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(work_dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );
    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    // 1. Start slow open for s-slow (held in mock until released).
    let slow_router = router.clone();
    let slow_task = tokio::spawn(async move {
        post_json(
            &slow_router,
            "/api/sessions/s-slow/open",
            json!({"agent_id": "omp", "mcp_servers": []}),
        )
        .await
    });

    // Wait deterministically until the mock has received session/load for s-slow.
    wait_for_slow_held(&agent, "status").await;

    // 2. User switches to s-fast while s-slow is still loading.
    let fast_json = post_json(
        &router,
        "/api/sessions/s-fast/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    assert_eq!(fast_json["loaded_from_agent"], true);

    // 2b. Delayed POST /api/state for the still-pinned stale s-slow must NOT clobber s-fast.
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-slow"}),
    )
    .await;

    // 3. Release s-slow: stale open finishes AFTER s-fast, must NOT close s-fast, and must
    //    trigger follow-up sweep closing s-slow instead.
    let _ = agent
        .call_internal_rpc(
            "release-slow",
            json!({"jsonrpc": "2.0", "id": "release-slow", "method": "mock/release_slow", "params": {}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("release");
    let _ = slow_task.await.expect("slow open task");

    let closed = wait_for_closed_session(&agent, "s-slow").await;
    assert!(closed.iter().any(|s| s == "s-slow"));
    assert!(
        !closed.iter().any(|s| s == "s-fast"),
        "newer active session s-fast must never be closed by stale s-slow open/state: {closed:?}"
    );

    registry.shutdown_all();
}

#[tokio::test]
async fn session_new_survives_delayed_state_update_for_prior_session() {
    let work_dir = TestDir::new("session-new-grace");
    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(work_dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );
    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    // Open an existing session first so it is loaded and eligible for auto-close.
    let open_json = post_json(
        &router,
        "/api/sessions/s-fast/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    assert_eq!(open_json["loaded_from_agent"], true);

    // Create s-new via session/new; a delayed POST /api/state for s-fast must not close s-new,
    // and the follow-up POST /api/state for s-new must close s-fast while keeping s-new.
    let new_resp = agent
        .call_internal_rpc(
            "new-sess-1",
            json!({"jsonrpc": "2.0", "id": "new-sess-1", "method": "session/new", "params": {"cwd": work_dir.path().to_string_lossy(), "mcpServers": []}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("session/new");
    assert_eq!(new_resp["result"]["sessionId"], "s-new");

    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-fast"}),
    )
    .await;
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-new"}),
    )
    .await;

    let closed_after_new = wait_for_closed_session(&agent, "s-fast").await;
    assert!(closed_after_new.iter().any(|s| s == "s-fast"));
    assert!(
        !closed_after_new.iter().any(|s| s == "s-new"),
        "newly created s-new must never be closed by delayed s-fast state: {closed_after_new:?}"
    );

    registry.shutdown_all();
}

#[tokio::test]
async fn concurrent_state_updates_never_cross_close_other_agent_session() {
    let work_dir = TestDir::new("cross-agent-state");
    let omp_spec = AgentSpec {
        id: "omp".to_owned(),
        label: "OMP".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let agy_spec = AgentSpec {
        id: "agy".to_owned(),
        label: "AGY".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry = AgentRegistry::from_specs(
        vec![omp_spec, agy_spec],
        false,
        Some(work_dir.path().to_path_buf()),
    );
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );
    let omp = registry.get_or_spawn("omp").expect("omp");
    let agy = registry.get_or_spawn("agy").expect("agy");
    wait_for_running(&omp).await;
    wait_for_running(&agy).await;

    // Open active sessions on both agents.
    let _ = post_json(
        &router,
        "/api/sessions/s-omp-active/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    let _ = post_json(
        &router,
        "/api/sessions/s-agy-old/open",
        json!({"agent_id": "agy", "mcp_servers": []}),
    )
    .await;

    // Race agy session state updates against omp agent-selection updates.
    for i in 0..8 {
        let r1 = router.clone();
        let r2 = router.clone();
        let agy_sid = format!("s-agy-{i}");
        let t1 = tokio::spawn(async move {
            post_json(
                &r1,
                "/api/state",
                json!({"active_agent_id": "agy", "active_session_id": agy_sid}),
            )
            .await
        });
        let t2 = tokio::spawn(async move {
            post_json(&r2, "/api/state", json!({"active_agent_id": "omp"})).await
        });
        let _ = tokio::join!(t1, t2);
    }

    // Confirm agy's old idle session was closed by agy's state updates, while omp's active session
    // was never closed by any agy state update.
    let agy_closed = wait_for_closed_session(&agy, "s-agy-old").await;
    assert!(agy_closed.iter().any(|s| s == "s-agy-old"));

    let omp_closed_resp = omp
        .call_internal_rpc(
            "check-omp-closed",
            json!({"jsonrpc": "2.0", "id": "check-omp-closed", "method": "mock/closed", "params": {}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("omp mock/closed");
    let omp_closed: Vec<String> = omp_closed_resp["result"]["closed"]
        .as_array()
        .map_or_default(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        });
    assert!(
        !omp_closed.iter().any(|s| s == "s-omp-active"),
        "omp active session must never be closed by agy state updates: {omp_closed:?}"
    );

    registry.shutdown_all();
}

#[tokio::test]
async fn background_sched_and_delegate_session_new_do_not_clobber_user_open_or_keep() {
    let work_dir = TestDir::new("bg-session-new");
    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(work_dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );
    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    // 1. Start an in-flight user /open for s-slow.
    let slow_router = router.clone();
    let slow_task = tokio::spawn(async move {
        post_json(
            &slow_router,
            "/api/sessions/s-slow/open",
            json!({"agent_id": "omp", "mcp_servers": []}),
        )
        .await
    });

    wait_for_slow_held(&agent, "bg-status").await;

    // 2. While s-slow is opening, background scheduler and delegate_prompt create sessions.
    for bg_id in ["sched-1-new", "delegate-1-new"] {
        let resp = agent
            .call_internal_rpc(
                bg_id,
                json!({"jsonrpc": "2.0", "id": bg_id, "method": "session/new", "params": {"cwd": work_dir.path().to_string_lossy(), "mcpServers": []}})
                    .to_string(),
                Duration::from_secs(2),
            )
            .await
            .expect("background session/new");
        assert_eq!(resp["result"]["sessionId"], format!("s-bg-{bg_id}"));
    }

    // 3. Release s-slow: it must NOT be treated as superseded; instead the idle background
    //    sessions must be auto-closed while s-slow remains kept.
    let _ = agent
        .call_internal_rpc(
            "bg-release-slow",
            json!({"jsonrpc": "2.0", "id": "bg-release-slow", "method": "mock/release_slow", "params": {}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("release");
    let _ = slow_task.await.expect("slow open");

    let _ = wait_for_closed_session(&agent, "s-bg-sched-1-new").await;
    let closed = wait_for_closed_session(&agent, "s-bg-delegate-1-new").await;
    assert!(
        !closed.iter().any(|s| s == "s-slow"),
        "user session s-slow must never be closed by background sched/delegate session/new: {closed:?}"
    );

    // 4. Another background sched session/new after /open must not install a grace window
    //    blocking the user's POST /api/state sweep for s-slow.
    let bg2 = agent
        .call_internal_rpc(
            "sched-2-new",
            json!({"jsonrpc": "2.0", "id": "sched-2-new", "method": "session/new", "params": {"cwd": work_dir.path().to_string_lossy(), "mcpServers": []}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("sched-2-new");
    assert_eq!(bg2["result"]["sessionId"], "s-bg-sched-2-new");
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-slow"}),
    )
    .await;
    let closed2 = wait_for_closed_session(&agent, "s-bg-sched-2-new").await;
    assert!(
        !closed2.iter().any(|s| s == "s-slow"),
        "s-slow must remain kept after subsequent background session/new: {closed2:?}"
    );

    registry.shutdown_all();
}

#[cfg(unix)]
const TERM_EXIT_RACE_MOCK: &str = r#"
import json, sys

stale_replies = []

def send(obj):
    print(json.dumps(obj), flush=True)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method is None:
        stale_replies.append(msg)
        continue
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "term-race-mock", "version": "1"},
                "agentCapabilities": {},
            },
        })
    elif method == "mock/emit_term_and_exit":
        pid_file = msg["params"]["pid_file"]
        send({
            "jsonrpc": "2.0",
            "id": "term-race-1",
            "method": "terminal/create",
            "params": {
                "command": "sh",
                "args": ["-c", f"echo $$ > {pid_file}; exec sleep 60"],
            },
        })
        sys.exit(0)
    elif method == "mock/stale_replies":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"replies": stale_replies}})
"#;

#[cfg(unix)]
#[tokio::test]
async fn terminal_create_on_exit_never_orphans_or_injects_stale_reply_on_restart() {
    let work_dir = TestDir::new("term-exit-race");
    let pid_file = work_dir.path().join("term.pid");
    let agent = AgentHandle::spawn_with_id(
        Some("term-race".to_owned()),
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            TERM_EXIT_RACE_MOCK.to_owned(),
        ],
        Some(work_dir.path().to_path_buf()),
    );
    wait_for_running(&agent).await;

    let mut gen_rx = agent.child_generation();
    let gen_before = *gen_rx.borrow();
    agent
        .send_line(
            json!({
                "jsonrpc": "2.0",
                "id": "trigger-exit",
                "method": "mock/emit_term_and_exit",
                "params": {"pid_file": pid_file.display().to_string()}
            })
            .to_string(),
        )
        .await
        .expect("send trigger");

    // Wait for child exit & reset, then trigger immediate restart so we don't wait 2s backoff.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while *gen_rx.borrow() == gen_before {
        tokio::time::timeout_at(deadline, gen_rx.changed())
            .await
            .expect("exit gen advance")
            .expect("watch open");
    }
    agent.restart();
    wait_for_running(&agent).await;

    // Confirm the restarted child is responsive and received zero stale terminal replies.
    let resp = agent
        .call_internal_rpc(
            "check-stale",
            json!({"jsonrpc": "2.0", "id": "check-stale", "method": "mock/stale_replies", "params": {}})
                .to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("mock/stale_replies");
    assert_eq!(
        resp["result"]["replies"].as_array().map(Vec::len),
        Some(0),
        "restarted child must not receive stale terminal reply from previous child: {resp}"
    );

    // If the terminal process ran far enough to write its PID before close(), it must be dead.
    if let Ok(raw) = std::fs::read_to_string(&pid_file)
        && let Ok(pid) = raw.trim().parse::<i32>()
    {
        wait_for_pid_exit(pid).await;
    }

    agent.shutdown();
}

#[tokio::test]
async fn bg_session_create_guard_protects_new_bg_session_until_reserved_or_dropped() {
    let work_dir = TestDir::new("bg-create-guard");
    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(work_dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );
    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    // 1. User opens s-user so AutoCloseCoordinator::keep == Some("s-user").
    let _ = post_json(
        &router,
        "/api/sessions/s-user/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;

    // 2. Arm a BgSessionCreateGuard (mirroring scheduler_rpc::create_new_agent_session) and run
    //    session/new, plus load an unprotected idle decoy session s-idle.
    let bg_guard = agent.begin_bg_session_create("sched-guard-new");
    let bg_resp = agent
        .call_internal_rpc(
            "sched-guard-new",
            json!({"jsonrpc": "2.0", "id": "sched-guard-new", "method": "session/new", "params": {"cwd": work_dir.path().to_string_lossy(), "mcpServers": []}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("sched-guard-new");
    assert_eq!(bg_resp["result"]["sessionId"], "s-bg-sched-guard-new");

    let _ = agent
        .call_internal_rpc(
            "load-idle-decoy",
            json!({"jsonrpc": "2.0", "id": "load-idle-decoy", "method": "session/load", "params": {"sessionId": "s-idle", "cwd": work_dir.path().to_string_lossy(), "mcpServers": []}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("load s-idle");

    // 3. Trigger an auto-close sweep for s-user BEFORE create_new_agent_session reserves the new
    //    session. The sweep must close s-idle while skipping the bg-pinned s-bg-sched-guard-new.
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-user"}),
    )
    .await;
    let closed_during_guard = wait_for_closed_session(&agent, "s-idle").await;
    assert!(
        !closed_during_guard
            .iter()
            .any(|s| s == "s-bg-sched-guard-new"),
        "bg-pinned session must not be auto-closed before ActiveTurnTracker reserves it: {closed_during_guard:?}"
    );
    assert!(
        !closed_during_guard.iter().any(|s| s == "s-user"),
        "user keep session must remain open: {closed_during_guard:?}"
    );

    // 4. Dropping the unreserved guard (simulating error/cancellation before reservation) must
    //    unpin s-bg-sched-guard-new and trigger a resweep that closes it.
    drop(bg_guard);
    let closed_after_drop = wait_for_closed_session(&agent, "s-bg-sched-guard-new").await;
    assert!(
        !closed_after_drop.iter().any(|s| s == "s-user"),
        "user keep session must still remain open after bg guard drop: {closed_after_drop:?}"
    );

    registry.shutdown_all();
}

#[tokio::test]
async fn delayed_state_from_superseded_session_does_not_close_newly_opened_session() {
    let work_dir = TestDir::new("superseded-state");
    let spec = AgentSpec {
        id: "omp".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), STALE_OPEN_MOCK.to_owned()],
        cwd: Some(work_dir.path().to_path_buf()),
    };
    let registry =
        AgentRegistry::from_specs(vec![spec], false, Some(work_dir.path().to_path_buf()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let router = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
    );
    let agent = registry.get_or_spawn("omp").expect("omp handle");
    wait_for_running(&agent).await;

    // 1. User opens s-1, then quickly switches to s-2; both /open calls complete (opening_pins empty).
    let _ = post_json(
        &router,
        "/api/sessions/s-1/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    let _ = post_json(
        &router,
        "/api/sessions/s-2/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    let _ = wait_for_closed_session(&agent, "s-1").await;

    // 2. Delayed POST /api/state(s-1) arrives after opening_pins emptied. It MUST NOT clobber
    //    keep="s-2" or close s-2.
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-1"}),
    )
    .await;
    // Load an idle decoy and sweep for s-2 to deterministically synchronize after the delayed state.
    let _ = agent
        .call_internal_rpc(
            "load-decoy",
            json!({"jsonrpc": "2.0", "id": "load-decoy", "method": "session/load", "params": {"sessionId": "s-decoy", "cwd": work_dir.path().to_string_lossy(), "mcpServers": []}})
                .to_string(),
            Duration::from_secs(2),
        )
        .await
        .expect("load s-decoy");
    let _ = post_json(
        &router,
        "/api/state",
        json!({"active_agent_id": "omp", "active_session_id": "s-2"}),
    )
    .await;
    let closed = wait_for_closed_session(&agent, "s-decoy").await;
    assert!(
        !closed.iter().any(|s| s == "s-2"),
        "delayed POST /api/state(s-1) must not close newly opened active session s-2: {closed:?}"
    );

    // 3. Explicit user click back to s-1 via /open succeeds and closes s-2.
    let _ = post_json(
        &router,
        "/api/sessions/s-1/open",
        json!({"agent_id": "omp", "mcp_servers": []}),
    )
    .await;
    let closed_after_reopen = wait_for_closed_session(&agent, "s-2").await;
    assert!(
        closed_after_reopen.iter().any(|s| s == "s-2"),
        "explicit /open back to s-1 must close s-2: {closed_after_reopen:?}"
    );

    registry.shutdown_all();
}

/// Mock Gemini-like ACP server that advertises `vertex-ai` in `authMethods` and rejects
/// `session/new` with `-32000` until `authenticate({"methodId": "vertex-ai"})` is called.
const GEMINI_AUTH_ACP_MOCK: &str = r#"
import os, sys, json

authed_method = None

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
                "authMethods": [
                    {"id": "oauth-personal", "name": "Log in with Google"},
                    {"id": "gemini-api-key", "name": "Gemini API key"},
                    {"id": "vertex-ai", "name": "Vertex AI"},
                ],
                "agentInfo": {"name": "gemini-cli", "version": "0.72.1"},
                "agentCapabilities": {"loadSession": True},
            },
        })
    elif method == "authenticate":
        authed_method = (msg.get("params") or {}).get("methodId")
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/new":
        if authed_method != "vertex-ai":
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32000, "message": "Gemini API key is missing or not configured."},
            })
        else:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "sessionId": "s-gemini-vertex-1",
                    "_meta": {
                        "authedMethod": authed_method,
                        "vertexFlag": os.environ.get("GOOGLE_GENAI_USE_VERTEXAI", ""),
                    },
                },
            })
"#;

#[tokio::test]
async fn gemini_agent_auto_authenticates_vertex_ai_from_agent_env_before_session_new() {
    let _guard = CONFIG_DIR_LOCK.lock().await;
    let _reset = ConfigDirGuard;
    let cfg_dir = TestDir::new("gemini-auto-auth-cfg");
    let work_dir = TestDir::new("gemini-auto-auth-work");
    let env_file = cfg_dir.path().join("server.env");
    write_private_file(&env_file, b"").expect("server.env");
    set_config_dir_from_env_file(Some(&env_file));
    write_private_file(
        &per_agent_env_path(cfg_dir.path(), "gemini").expect("gemini env path"),
        b"GOOGLE_GENAI_USE_VERTEXAI=true\nGOOGLE_CLOUD_PROJECT=demo-proj\nGOOGLE_CLOUD_LOCATION=global\n",
    )
    .expect("write agent.gemini.env");

    let agent = AgentHandle::spawn_with_id(
        Some("gemini".to_owned()),
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            GEMINI_AUTH_ACP_MOCK.to_owned(),
        ],
        Some(work_dir.path().to_path_buf()),
    );

    let init_resp = agent
        .call_internal_rpc(
            "init-gem-1",
            json!({
                "jsonrpc": "2.0",
                "id": "init-gem-1",
                "method": "initialize",
                "params": {"protocolVersion": 1, "clientCapabilities": {}}
            })
            .to_string(),
            Duration::from_secs(10),
        )
        .await
        .expect("initialize reply");
    assert_eq!(init_resp["result"]["agentInfo"]["name"], "gemini-cli");

    let new_resp = agent
        .call_internal_rpc(
            "new-gem-1",
            json!({
                "jsonrpc": "2.0",
                "id": "new-gem-1",
                "method": "session/new",
                "params": {"cwd": work_dir.path().to_string_lossy(), "mcpServers": []}
            })
            .to_string(),
            Duration::from_secs(10),
        )
        .await
        .expect("session/new reply");
    assert_eq!(new_resp["result"]["sessionId"], "s-gemini-vertex-1");
    assert_eq!(new_resp["result"]["_meta"]["authedMethod"], "vertex-ai");
    assert_eq!(new_resp["result"]["_meta"]["vertexFlag"], "true");

    agent.shutdown();
}
