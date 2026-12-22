//! End-to-end integration tests for Stage 5: Peer-to-Peer Worktree Teleport,
//! hardened hook-safe bundle unpack, ephemeral handoff drafts, Cross-OS Build/Verify Matrix,
//! SHA-256 artifact pull-back, sandbox capability isolation, and MCP approval gating.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use redstart_server::fleet_transfer::sha256_hex;
use redstart_server::host_identity::{current_host_identity, generate_host_id};
use redstart_server::mcp::{McpContext, handle_mcp_request};
use redstart_server::mcp_ops::{HumanOpResponse, PendingHumanOpsStore};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_checkpoints::capture_hidden_checkpoint;
use redstart_server::server::{AppState, build_router_with_db_auth_and_mesh};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tower::ServiceExt as _;

const TEST_TOKEN: &str = "stage5-teleport-matrix-secret-token";

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "redstart-{prefix}-{}-{}",
            std::process::id(),
            &generate_host_id()[..10]
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .output()
        .expect("git exec");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_sample_repo(dir: &Path) -> String {
    run_git(dir, &["init", "-b", "main"]);
    std::fs::write(dir.join("README.md"), "hello\n").expect("write readme");
    std::fs::write(dir.join("remove-me.txt"), "bye\n").expect("write remove-me");
    run_git(dir, &["add", "-A"]);
    run_git(dir, &["commit", "-m", "initial commit"]);
    run_git(dir, &["rev-parse", "HEAD"])
}

fn mock_agent_registry() -> AgentRegistry {
    let script = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method", "")
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False}, "agentInfo": {"name": "Mock", "version": "1.0"}}}
    elif method == "session/new":
        cwd = (msg.get("params") or {}).get("cwd", "/")
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "tp-sess-001", "cwd": cwd}}
    else:
        resp = {"jsonrpc": "2.0", "id": mid, "result": {}}
    print(json.dumps(resp), flush=True)
"#;
    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "python3".to_owned(),
        args: vec!["-u".to_owned(), "-c".to_owned(), script.to_owned()],
        cwd: None,
    };
    AgentRegistry::from_specs(vec![spec], false, None)
}

async fn spawn_test_server(db: ServerDb) -> (String, tokio::task::JoinHandle<()>) {
    let app = AppState {
        registry: mock_agent_registry(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (router, _mesh) = build_router_with_db_auth_and_mesh(
        app,
        db,
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::Off,
            ..Default::default()
        },
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (format!("http://{addr}"), handle)
}

#[derive(Clone)]
struct FixedWhoIs(TailscaleWhoIs);

impl WhoIsProvider for FixedWhoIs {
    fn whois(&self, _ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        let val = self.0.clone();
        Box::pin(async move { Some(val) })
    }

    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo> {
        Box::pin(async move {
            TailscaleSelfInfo {
                available: true,
                dns_name: Some("host-a.tail.ts.net".to_owned()),
                tailnet_suffix: Some("tail.ts.net".to_owned()),
                ..Default::default()
            }
        })
    }
}

fn test_http_client() -> reqwest::Client {
    redstart_server::install_rustls_provider();
    reqwest::Client::new()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn two_host_worktree_teleport_preserves_commits_wip_deletions_checkpoints_and_draft() {
    let tmp = TestTempDir::new("stage5-tp");
    let repo_a = tmp.path().join("repo-a");
    let repo_b = tmp.path().join("repo-b");
    std::fs::create_dir_all(&repo_a).expect("mkdir a");
    std::fs::create_dir_all(&repo_b).expect("mkdir b");

    let base_sha = init_sample_repo(&repo_a);
    run_git(
        tmp.path(),
        &[
            "clone",
            repo_a.to_str().expect("a"),
            repo_b.to_str().expect("b"),
        ],
    );

    // Plant a malicious post-checkout hook inside repo_b/.git/hooks to verify core.hooksPath=/dev/null blocks it.
    let hook_marker = tmp.path().join("hook-pwned.txt");
    let hook_path = repo_b.join(".git").join("hooks").join("post-checkout");
    std::fs::write(
        &hook_path,
        format!("#!/bin/sh\ntouch {}\n", hook_marker.display()),
    )
    .expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&hook_path).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&hook_path, perms).expect("chmod");
    }

    // Add an unpushed branch commit + hidden checkpoint + dirty edits, deletion, and untracked file on Host A.
    run_git(&repo_a, &["checkout", "-b", "feat/teleport-demo"]);
    std::fs::write(repo_a.join("committed.txt"), "unpushed commit\n").expect("write");
    run_git(&repo_a, &["add", "committed.txt"]);
    run_git(&repo_a, &["commit", "-m", "unpushed feature commit"]);
    let head_sha = run_git(&repo_a, &["rev-parse", "HEAD"]);
    assert_ne!(base_sha, head_sha);

    let ckpt = capture_hidden_checkpoint(&repo_a, "run-tp-1", "pre")
        .await
        .expect("ckpt")
        .expect("some ckpt");

    std::fs::write(repo_a.join("README.md"), "hello dirty wip\n").expect("edit readme");
    std::fs::remove_file(repo_a.join("remove-me.txt")).expect("delete file");
    std::fs::write(repo_a.join("untracked.txt"), "brand new untracked\n").expect("untracked");

    let db_a = ServerDb::open_in_memory().await.expect("db_a");
    let db_b = ServerDb::open_in_memory().await.expect("db_b");
    db_a.insert_session_message("sess-origin", "user", "", "Port parser to Rust")
        .await
        .expect("msg");
    db_a.insert_session_message(
        "sess-origin",
        "agent",
        "",
        "Updated lexer and started tests.",
    )
    .await
    .expect("msg");

    let (url_b, srv_b) = spawn_test_server(db_b).await;
    upsert_fleet_peer(
        db_a.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-b".to_owned()),
            pairing_uri: None,
            name: Some("host-b".to_owned()),
            url: Some(url_b.clone()),
            host_id: Some("host-b-id".to_owned()),
            tailnet_dns_name: None,
            token: Some(TEST_TOKEN.to_owned()),
            clear_token: false,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert peer");

    let (url_a, srv_a) = spawn_test_server(db_a).await;
    let client = test_http_client();
    let resp = client
        .post(format!("{url_a}/api/fleet/teleport"))
        .bearer_auth(TEST_TOKEN)
        .json(&json!({
            "target_host_id": "peer-b",
            "cwd": repo_a.to_str().expect("a"),
            "session_id": "sess-origin",
            "dest_repo_path": repo_b.to_str().expect("b"),
            "include_wip": true,
            "include_checkpoints": true,
            "handoff_session": true,
        }))
        .send()
        .await
        .expect("teleport req");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.expect("json");
    assert_eq!(body["head_sha"], head_sha);
    assert_eq!(body["wip_applied"], true);
    assert_eq!(body["imported_checkpoints"].as_u64().unwrap_or(0), 1);
    assert_eq!(body["session_id"], "tp-sess-001");
    assert!(
        !hook_marker.exists(),
        "git post-checkout hook must never execute"
    );

    let wt_path = Path::new(body["worktree_path"].as_str().expect("wt"));
    assert_eq!(
        std::fs::read_to_string(wt_path.join("committed.txt")).expect("committed"),
        "unpushed commit\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_path.join("README.md")).expect("readme"),
        "hello dirty wip\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_path.join("untracked.txt")).expect("untracked"),
        "brand new untracked\n"
    );
    assert!(
        !wt_path.join("remove-me.txt").exists(),
        "deleted WIP file must be removed"
    );

    let ckpt_sha = run_git(&repo_b, &["rev-parse", "--verify", &ckpt.checkpoint_ref]);
    assert_eq!(ckpt_sha, ckpt.commit_sha);

    let draft_id = body["draft_id"].as_str().expect("draft_id");
    let draft_resp = client
        .get(format!("{url_b}/api/sessions/handoff-draft/{draft_id}"))
        .bearer_auth(TEST_TOKEN)
        .send()
        .await
        .expect("draft req");
    assert_eq!(draft_resp.status(), StatusCode::OK);
    let draft_json: Value = draft_resp.json().await.expect("draft json");
    let draft_text = draft_json["text"].as_str().expect("draft text");
    assert!(draft_text.contains("Port parser to Rust"));
    assert!(draft_text.contains("feat/teleport-demo"));

    srv_a.abort();
    srv_b.abort();
}

#[tokio::test]
async fn cross_os_matrix_runs_parallel_legs_pulls_verified_artifacts_and_cleans_worktrees() {
    let tmp = TestTempDir::new("stage5-mtx");
    let repo_a = tmp.path().join("matrix-repo");
    std::fs::create_dir_all(&repo_a).expect("mkdir");
    init_sample_repo(&repo_a);
    std::fs::write(repo_a.join("wip-input.txt"), "dirty-build-42").expect("wip");

    let db_a = ServerDb::open_in_memory().await.expect("db_a");
    let db_b = ServerDb::open_in_memory().await.expect("db_b");
    let (url_b, srv_b) = spawn_test_server(db_b).await;
    upsert_fleet_peer(
        db_a.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-builder".to_owned()),
            pairing_uri: None,
            name: Some("builder-b".to_owned()),
            url: Some(url_b.clone()),
            host_id: Some("builder-b-id".to_owned()),
            tailnet_dns_name: None,
            token: Some(TEST_TOKEN.to_owned()),
            clear_token: false,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert");

    let (url_a, srv_a) = spawn_test_server(db_a).await;
    let client = test_http_client();
    let cmd = "mkdir -p dist && cat wip-input.txt > dist/out.txt && echo built-ok";
    let start_resp = client
        .post(format!("{url_a}/api/fleet/matrix"))
        .bearer_auth(TEST_TOKEN)
        .json(&json!({
            "cwd": repo_a.to_str().expect("repo"),
            "include_wip": true,
            "keep_worktree": false,
            "legs": [
                { "host": "self", "command": cmd, "artifact_paths": ["dist/out.txt"] },
                { "host": "builder-b", "command": cmd, "artifact_paths": ["dist/out.txt"] }
            ]
        }))
        .send()
        .await
        .expect("matrix start");
    assert_eq!(start_resp.status(), StatusCode::ACCEPTED);
    let initial: Value = start_resp.json().await.expect("initial");
    let matrix_id = initial["matrix_id"].as_str().expect("matrix_id").to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut final_snap = initial;
    while tokio::time::Instant::now() < deadline {
        if final_snap["status"] != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let poll = client
            .get(format!("{url_a}/api/fleet/matrix/{matrix_id}"))
            .bearer_auth(TEST_TOKEN)
            .send()
            .await
            .expect("poll");
        assert_eq!(poll.status(), StatusCode::OK);
        final_snap = poll.json().await.expect("poll json");
    }

    assert_eq!(final_snap["status"], "passed", "snapshot: {final_snap}");
    let legs = final_snap["legs"].as_array().expect("legs");
    assert_eq!(legs.len(), 2);
    let expected_sha = sha256_hex(b"dirty-build-42");
    for leg in legs {
        assert_eq!(leg["status"], "passed");
        assert_eq!(leg["exit_code"], 0);
        assert!(
            leg["stdout_tail"]
                .as_str()
                .unwrap_or("")
                .contains("built-ok")
        );
        assert_eq!(leg["worktree_cleaned"], true);
        let art = &leg["artifacts"][0];
        assert_eq!(art["verified"], true);
        assert_eq!(art["sha256"], expected_sha);
        let local_path = Path::new(art["local_path"].as_str().expect("local_path"));
        assert_eq!(
            std::fs::read_to_string(local_path).expect("artifact bytes"),
            "dirty-build-42"
        );
    }

    srv_a.abort();
    srv_b.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn teleport_and_matrix_enforce_sandbox_caps_sha256_hop_limits_and_mcp_approval() {
    let sandbox_whois = TailscaleWhoIs {
        stable_id: "n-sandbox".to_owned(),
        node_name: "sandbox.tail.ts.net".to_owned(),
        host_name: "sandbox".to_owned(),
        tags: vec!["tag:redstart-sandbox".to_owned()],
        user_id: None,
        login_name: None,
        display_name: None,
        redstart_grants: Vec::new(),
    };
    let app = AppState {
        registry: mock_agent_registry(),
        token: Some(Arc::new(TEST_TOKEN.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (router, _mesh) = build_router_with_db_auth_and_mesh(
        app,
        ServerDb::open_in_memory().await.expect("db"),
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::On,
            provider: Arc::new(FixedWhoIs(sandbox_whois)),
            ..Default::default()
        },
    );

    // 1. tag:redstart-sandbox peer is rejected (403) on matrix read/exec and worktree receive.
    let peer_addr: SocketAddr = "100.64.0.77:51234".parse().expect("addr");
    for (method, path) in [
        ("POST", "/api/fleet/matrix/exec"),
        ("POST", "/api/fleet/worktree/receive"),
        ("GET", "/api/fleet/matrix"),
        ("GET", "/api/fleet/matrix/targets"),
        ("GET", "/api/fleet/matrix/mtx-123"),
    ] {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(if method == "POST" {
                Body::from("{}")
            } else {
                Body::empty()
            })
            .expect("req");
        req.extensions_mut().insert(ConnectInfo(peer_addr));
        let resp = router.clone().oneshot(req).await.expect("oneshot");
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "sandbox must be blocked on {method} {path}"
        );
    }

    // 1b. Peer worktree cleanup rejects .. path traversal and non-teleport leaves.
    for bad_path in [
        "/tmp/repo/.redstart-worktrees/../../etc",
        "/tmp/repo/.redstart-worktrees/my-repo/regular-wt",
    ] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/fleet/worktree/cleanup")
            .header("authorization", format!("Bearer {TEST_TOKEN}"))
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "worktree_path": bad_path, "delete_branch": true }).to_string(),
            ))
            .expect("req");
        let resp = router.clone().oneshot(req).await.expect("oneshot");
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "cleanup must reject {bad_path}"
        );
    }
    let bad_sha_req = Request::builder()
        .method("POST")
        .uri("/api/fleet/worktree/receive")
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .header("x-redstart-repo-name", "demo")
        .header(
            "x-redstart-head-sha",
            "0123456789abcdef0123456789abcdef01234567",
        )
        .header(
            "x-redstart-sha256",
            "0000000000000000000000000000000000000000000000000000000000000000",
        )
        .body(Body::from("not-a-valid-bundle"))
        .expect("req");
    let bad_sha_resp = router.clone().oneshot(bad_sha_req).await.expect("oneshot");
    assert_eq!(bad_sha_resp.status(), StatusCode::BAD_REQUEST);

    // 3. Single-hop guard rejects X-Redstart-Fleet-Hop: 1 on /api/fleet/teleport.
    let loop_req = Request::builder()
        .method("POST")
        .uri("/api/fleet/teleport")
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .header("content-type", "application/json")
        .header("x-redstart-fleet-hop", "1")
        .body(Body::from(r#"{"target_host_id":"self","cwd":"/tmp"}"#))
        .expect("req");
    let loop_resp = router.clone().oneshot(loop_req).await.expect("oneshot");
    assert_eq!(loop_resp.status(), StatusCode::LOOP_DETECTED);

    // 4. MCP run_matrix_verify command leg requires explicit human approval and honors Deny.
    let tmp = TestTempDir::new("stage5-mcp");
    let repo = tmp.path().join("mcp-repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    init_sample_repo(&repo);
    let _ = current_host_identity();

    let (tx, mut rx) = broadcast::channel::<String>(16);
    let pending_ops = PendingHumanOpsStore::default();
    let ops_for_responder = pending_ops.clone();
    let responder = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            if let Ok(v) = serde_json::from_str::<Value>(&msg)
                && v["params"]["action"] == "homelab_op_approval"
                && let Some(op_id) = v["params"]["id"].as_str()
            {
                let _ = ops_for_responder.resolve(
                    op_id,
                    HumanOpResponse {
                        approved: false,
                        text: None,
                        selected_option: None,
                        attachment_path: None,
                        mime_type: None,
                    },
                );
                break;
            }
        }
    });

    let ctx = McpContext {
        default_cwd: &repo,
        running_agents: vec!["Mock".to_owned()],
        phone_action_tx: &tx,
        db: None,
        scheduler: None,
        registry: None,
        host_metrics: None,
        fleet_hop: 0,
        pending_ops: Some(&pending_ops),
        waits: None,
        correlation: None,
        mesh: None,
        lsp: None,
        vdisplay: None,
    };
    let call = json!({
        "jsonrpc": "2.0",
        "id": 42,
        "method": "tools/call",
        "params": {
            "name": "run_matrix_verify",
            "arguments": {
                "legs": [{ "host": "self", "command": "echo should-not-run" }],
                "reason": "Verify unit tests"
            }
        }
    });
    let mcp_resp = handle_mcp_request(&call, &ctx).await.expect("mcp resp");
    let _ = responder.await;
    assert_eq!(mcp_resp["result"]["isError"], false);
    let payload: Value = serde_json::from_str(
        mcp_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("txt"),
    )
    .expect("json");
    assert_eq!(payload["status"], "denied");
    assert_eq!(payload["executed"], false);
}

#[tokio::test]
async fn matrix_command_drains_large_logs_without_sigkill_and_preserves_failure_stdout() {
    let tmp = TestTempDir::new("stage5-biglog");
    let repo = tmp.path().join("biglog-repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    init_sample_repo(&repo);

    let (url, srv) = spawn_test_server(ServerDb::open_in_memory().await.expect("db")).await;
    let client = test_http_client();
    // Emit >160 KiB to BOTH stdout and stderr, then exit 7 (failure) and 0 (success) across 2 legs.
    let fail_cmd = "python3 -c 'import sys; sys.stdout.write(\"O\"*170000 + \"\\nSTDOUT-END\\n\"); sys.stderr.write(\"E\"*170000 + \"\\nSTDERR-END\\n\"); sys.exit(7)'";
    let pass_cmd = "python3 -c 'import sys; sys.stdout.write(\"P\"*170000 + \"\\nPASS-TAIL\\n\"); sys.stderr.write(\"W\"*170000 + \"\\nWARN-TAIL\\n\")'";
    let resp = client
        .post(format!("{url}/api/fleet/matrix"))
        .bearer_auth(TEST_TOKEN)
        .json(&json!({
            "cwd": repo.to_str().expect("repo"),
            "include_wip": false,
            "keep_worktree": false,
            "legs": [
                { "host": "self", "command": fail_cmd },
                { "host": "self", "command": pass_cmd }
            ]
        }))
        .send()
        .await
        .expect("start");
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let mut snap: Value = resp.json().await.expect("json");
    let mid = snap["matrix_id"].as_str().expect("mid").to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline && snap["status"] == "running" {
        tokio::time::sleep(Duration::from_millis(50)).await;
        snap = client
            .get(format!("{url}/api/fleet/matrix/{mid}"))
            .bearer_auth(TEST_TOKEN)
            .send()
            .await
            .expect("poll")
            .json()
            .await
            .expect("json");
    }
    assert_eq!(snap["status"], "partial", "snap: {snap}");
    let legs = snap["legs"].as_array().expect("legs");
    assert_eq!(legs[0]["status"], "failed");
    assert_eq!(legs[0]["exit_code"], 7);
    assert_eq!(legs[0]["timed_out"], false);
    assert!(
        legs[0]["stdout_tail"]
            .as_str()
            .unwrap_or("")
            .contains("STDOUT-END")
    );
    assert!(
        legs[0]["stderr_tail"]
            .as_str()
            .unwrap_or("")
            .contains("STDERR-END")
    );
    assert_eq!(legs[1]["status"], "passed");
    assert_eq!(legs[1]["exit_code"], 0);
    assert!(
        legs[1]["stdout_tail"]
            .as_str()
            .unwrap_or("")
            .contains("PASS-TAIL")
    );
    assert!(
        legs[1]["stderr_tail"]
            .as_str()
            .unwrap_or("")
            .contains("WARN-TAIL")
    );
    // Sibling worktree container must keep source repo working tree clean.
    assert_eq!(run_git(&repo, &["status", "--porcelain=v1"]), "");
    srv.abort();
}
