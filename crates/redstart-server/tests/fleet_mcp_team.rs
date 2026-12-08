use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("redstart-fleet-mcp-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).expect("mkdir temp");
    dir
}

fn http_client() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .expect("client")
}

async fn spawn_test_host(
    token: &str,
    mut agents: Vec<AgentSpec>,
) -> (SocketAddr, ServerDb, AgentRegistry) {
    if agents.is_empty() {
        agents.push(AgentSpec {
            id: "idle".to_owned(),
            label: "Idle".to_owned(),
            command: "/bin/true".to_owned(),
            args: vec![],
            cwd: None,
        });
    }
    let registry = AgentRegistry::from_specs(agents, false, None);
    let db = ServerDb::open_in_memory().await.expect("mem db");
    let state = AppState {
        registry: registry.clone(),
        token: Some(Arc::new(token.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let app = build_router_with_db(state, db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, db, registry)
}

async fn call_mcp_tool(
    client: &reqwest::Client,
    addr: SocketAddr,
    token: &str,
    name: &str,
    args: Value,
    extra_hop: Option<u8>,
) -> Value {
    let mut req = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": args
            }
        }));
    if let Some(hop) = extra_hop {
        req = req.header("X-Redstart-Fleet-Hop", hop.to_string());
    }
    req.send()
        .await
        .expect("mcp send")
        .json::<Value>()
        .await
        .expect("mcp json")
}

fn extract_tool_json(resp: &Value) -> Value {
    assert_eq!(
        resp["result"]["isError"],
        json!(false),
        "expected tool success, got: {resp}"
    );
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("tool text");
    serde_json::from_str(text).expect("tool json payload")
}

fn write_mock_acp_script(dir: &Path, filename: &str, reply_text: &str) -> PathBuf {
    let script_path = dir.join(filename);
    let body = format!(
        r#"#!/usr/bin/env bash
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":[ ]*\([^,}}]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"sess-%s"}}}}\n' "$id" "{filename}"
      ;;
    *'"method":"session/prompt"'*)
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"sess-%s","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"%s"}}}}}}}}\n' "{filename}" "{reply_text}"
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      ;;
  esac
done
"#,
    );
    std::fs::write(&script_path, body).expect("write mock script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&script_path).expect("meta").permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&script_path, perms).expect("chmod");
    }
    script_path
}

async fn poll_pending_op_id(client: &reqwest::Client, addr: SocketAddr, token: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let resp = client
            .get(format!("http://{addr}/api/fleet/ops/pending"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .expect("pending get")
            .json::<Value>()
            .await
            .expect("pending json");
        if let Some(id) = resp["pending"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|o| o.get("id"))
            .and_then(Value::as_str)
        {
            return id.to_owned();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for pending op on {addr}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cross_host_mcp_forwarding_blackboard_and_hop_guard() {
    let client = http_client();
    let (addr_a, db_a, reg_a) = spawn_test_host("tok-a", vec![]).await;
    let (addr_b, _db_b, reg_b) = spawn_test_host("tok-b", vec![]).await;

    upsert_fleet_peer(
        db_a.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-b".to_owned()),
            pairing_uri: None,
            name: Some("Host B".to_owned()),
            url: Some(format!("http://{addr_b}")),
            token: Some("tok-b".to_owned()),
            clear_token: false,
            host_id: Some("host-b-id".to_owned()),
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("pair host b");

    // 1. tools/list exposes new tools + host param on host_stats & delegate_prompt.
    let list_resp = client
        .post(format!("http://{addr_a}/mcp"))
        .header("Authorization", "Bearer tok-a")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .expect("list")
        .json::<Value>()
        .await
        .expect("json");
    let tools = list_resp["result"]["tools"].as_array().expect("tools");
    for expected in [
        "list_fleet_hosts",
        "transfer_workspace_file",
        "watch_threshold",
        "shared_blackboard",
        "ask_council",
        "request_phone_input",
        "homelab_op",
    ] {
        assert!(
            tools.iter().any(|t| t["name"] == expected),
            "missing tool {expected}"
        );
    }
    let host_stats_tool = tools
        .iter()
        .find(|t| t["name"] == "host_stats")
        .expect("host_stats");
    assert!(host_stats_tool["inputSchema"]["properties"]["host"].is_object());

    // 2. list_fleet_hosts redacts peer token and lists Host B.
    let hosts = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_a,
            "tok-a",
            "list_fleet_hosts",
            json!({}),
            None,
        )
        .await,
    );
    assert_eq!(hosts["peers"].as_array().expect("peers").len(), 1);
    assert_eq!(hosts["peers"][0]["name"], "Host B");
    assert_eq!(hosts["peers"][0]["has_token"], true);
    assert!(hosts["peers"][0].get("token").is_none());

    // 3. Cross-host shared_blackboard post on Host A targeting Host B persists on Host B!
    let posted = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_a,
            "tok-a",
            "shared_blackboard",
            json!({
                "action": "post",
                "host": "peer-b",
                "board": "release-v2",
                "key": "plan",
                "author": "claude",
                "content": "Ready to cut v2.0",
                "tags": ["release"]
            }),
            None,
        )
        .await,
    );
    let seq1 = posted["seq"].as_i64().expect("seq1");
    assert!(seq1 >= 1);

    // Reading directly from Host B sees the posted entry; local Host A board stays empty.
    let read_b = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_b,
            "tok-b",
            "shared_blackboard",
            json!({"action": "read", "board": "release-v2"}),
            None,
        )
        .await,
    );
    assert_eq!(read_b["count"], 1);
    assert_eq!(read_b["entries"][0]["content"], "Ready to cut v2.0");

    let read_a_local = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_a,
            "tok-a",
            "shared_blackboard",
            json!({"action": "read", "board": "release-v2"}),
            None,
        )
        .await,
    );
    assert_eq!(read_a_local["count"], 0);

    // Updating the same key advances `seq` so `since_seq: seq1` picks up the update.
    let posted2 = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_b,
            "tok-b",
            "shared_blackboard",
            json!({
                "action": "post",
                "board": "release-v2",
                "key": "plan",
                "author": "codex",
                "content": "Tests green!"
            }),
            None,
        )
        .await,
    );
    assert!(posted2["seq"].as_i64().expect("seq2") > seq1);
    let inc = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_b,
            "tok-b",
            "shared_blackboard",
            json!({"action": "read", "board": "release-v2", "since_seq": seq1}),
            None,
        )
        .await,
    );
    assert_eq!(inc["count"], 1);
    assert_eq!(inc["entries"][0]["content"], "Tests green!");

    // 4. Cross-host host_stats forwarding succeeds, and hop >= 1 is rejected as a relay loop.
    let remote_stats = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_a,
            "tok-a",
            "host_stats",
            json!({"host": "Host B"}),
            None,
        )
        .await,
    );
    assert!(remote_stats["cpu_cores"].as_u64().unwrap_or(0) >= 1);

    let loop_resp = call_mcp_tool(
        &client,
        addr_a,
        "tok-a",
        "host_stats",
        json!({"host": "peer-b"}),
        Some(1),
    )
    .await;
    assert_eq!(loop_resp["result"]["isError"], true);
    let err_text = loop_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(err_text.contains("hop limit"), "got: {err_text}");

    reg_a.shutdown_all();
    reg_b.shutdown_all();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn transfer_workspace_file_verifies_sha256_and_enforces_safety_guards() {
    let client = http_client();
    let (addr_a, db_a, reg_a) = spawn_test_host("tok-a", vec![]).await;
    let (addr_b, _db_b, reg_b) = spawn_test_host("tok-b", vec![]).await;

    upsert_fleet_peer(
        db_a.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-b".to_owned()),
            pairing_uri: None,
            name: Some("Peer B".to_owned()),
            url: Some(format!("http://{addr_b}")),
            token: Some("tok-b".to_owned()),
            clear_token: false,
            host_id: None,
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("pair");

    let src_dir = unique_temp_dir("xfer-src");
    let dst_dir = unique_temp_dir("xfer-dst");
    std::fs::write(src_dir.join("artifact.txt"), b"v1-payload").expect("write src");

    let ok = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_a,
            "tok-a",
            "transfer_workspace_file",
            json!({
                "host": "peer-b",
                "source_cwd": src_dir,
                "source_path": "artifact.txt",
                "dest_cwd": dst_dir,
                "dest_path": "nested/artifact.txt"
            }),
            None,
        )
        .await,
    );
    assert_eq!(ok["ok"], true);
    assert_eq!(ok["size_bytes"], 10);
    assert_eq!(
        std::fs::read(dst_dir.join("nested/artifact.txt")).expect("read dst"),
        b"v1-payload"
    );

    // Duplicate transfer without overwrite=true must fail cleanly (409).
    let conflict = call_mcp_tool(
        &client,
        addr_a,
        "tok-a",
        "transfer_workspace_file",
        json!({
            "host": "peer-b",
            "source_cwd": src_dir,
            "source_path": "artifact.txt",
            "dest_cwd": dst_dir,
            "dest_path": "nested/artifact.txt",
            "overwrite": false
        }),
        None,
    )
    .await;
    assert_eq!(conflict["result"]["isError"], true);

    // Overwrite=true replaces file atomically.
    std::fs::write(src_dir.join("artifact.txt"), b"v2-updated-payload").expect("write v2");
    let replaced = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr_a,
            "tok-a",
            "transfer_workspace_file",
            json!({
                "host": "peer-b",
                "source_cwd": src_dir,
                "source_path": "artifact.txt",
                "dest_cwd": dst_dir,
                "dest_path": "nested/artifact.txt",
                "overwrite": true
            }),
            None,
        )
        .await,
    );
    assert_eq!(replaced["size_bytes"], 18);
    assert_eq!(
        std::fs::read(dst_dir.join("nested/artifact.txt")).expect("read v2"),
        b"v2-updated-payload"
    );

    // Traversal dest_path must be rejected.
    let trav = call_mcp_tool(
        &client,
        addr_a,
        "tok-a",
        "transfer_workspace_file",
        json!({
            "host": "peer-b",
            "source_cwd": src_dir,
            "source_path": "artifact.txt",
            "dest_cwd": dst_dir,
            "dest_path": "../escape.txt"
        }),
        None,
    )
    .await;
    assert_eq!(trav["result"]["isError"], true);

    let _ = std::fs::remove_dir_all(&src_dir);
    let _ = std::fs::remove_dir_all(&dst_dir);
    reg_a.shutdown_all();
    reg_b.shutdown_all();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn watch_threshold_and_phone_input_lifecycle() {
    let client = http_client();
    let (addr, _db, reg) = spawn_test_host("tok-w", vec![]).await;

    // 1. Threshold watch create -> check/trigger -> cooldown -> force -> delete.
    let created = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-w",
            "watch_threshold",
            json!({
                "action": "create",
                "name": "Disk always high test",
                "metric": "disk_pct",
                "comparator": ">=",
                "threshold": 0.0,
                "cooldown_secs": 300
            }),
            None,
        )
        .await,
    );
    let watch_id = created["id"].as_str().expect("watch id").to_owned();

    let check1 = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-w",
            "watch_threshold",
            json!({"action": "check", "id": watch_id, "trigger": true}),
            None,
        )
        .await,
    );
    assert_eq!(check1["results"][0]["breached"], true);
    assert_eq!(check1["results"][0]["triggered"], true);

    let check2 = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-w",
            "watch_threshold",
            json!({"action": "check", "id": watch_id, "trigger": true}),
            None,
        )
        .await,
    );
    assert_eq!(check2["results"][0]["triggered"], false);
    assert_eq!(check2["results"][0]["cooldown_blocked"], true);

    let del = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-w",
            "watch_threshold",
            json!({"action": "delete", "id": watch_id}),
            None,
        )
        .await,
    );
    assert_eq!(del["deleted"], true);

    // 2. request_phone_input waits for authenticated POST /api/fleet/ops/{id}/respond.
    let client_bg = client.clone();
    let mcp_task = tokio::spawn(async move {
        call_mcp_tool(
            &client_bg,
            addr,
            "tok-w",
            "request_phone_input",
            json!({
                "kind": "text",
                "title": "Deploy tag?",
                "prompt": "Enter release tag",
                "timeout_secs": 10
            }),
            None,
        )
        .await
    });
    let op_id = poll_pending_op_id(&client, addr, "tok-w").await;
    let respond_status = client
        .post(format!("http://{addr}/api/fleet/ops/{op_id}/respond"))
        .header("Authorization", "Bearer tok-w")
        .json(&json!({"approved": true, "text": "v2.4.0"}))
        .send()
        .await
        .expect("respond")
        .status();
    assert_eq!(respond_status, 200);

    let input_res = extract_tool_json(&mcp_task.await.expect("join"));
    assert_eq!(input_res["status"], "responded");
    assert_eq!(input_res["approved"], true);
    assert_eq!(input_res["text"], "v2.4.0");

    // 3. Timeout cleanly resolves with timed_out and removes pending entry.
    let timed_out = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-w",
            "request_phone_input",
            json!({"kind": "confirm", "prompt": "No one answers", "timeout_secs": 1}),
            None,
        )
        .await,
    );
    assert_eq!(timed_out["status"], "timed_out");
    assert_eq!(timed_out["approved"], false);

    reg.shutdown_all();
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ask_council_and_approval_gated_homelab_op() {
    let client = http_client();
    let work = unique_temp_dir("council-ops");
    let script_alpha = write_mock_acp_script(&work, "alpha.sh", "Alpha approves architecture");
    let script_beta = write_mock_acp_script(&work, "beta.sh", "Beta suggests adding cache");

    let agents = vec![
        AgentSpec {
            id: "alpha".to_owned(),
            label: "Alpha".to_owned(),
            command: script_alpha.to_string_lossy().into_owned(),
            args: vec![],
            cwd: None,
        },
        AgentSpec {
            id: "beta".to_owned(),
            label: "Beta".to_owned(),
            command: script_beta.to_string_lossy().into_owned(),
            args: vec![],
            cwd: None,
        },
    ];
    let (addr, _db, reg) = spawn_test_host("tok-c", agents).await;

    // 1. Parallel ask_council fan-out returns structured responses from both agents.
    let council = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-c",
            "ask_council",
            json!({
                "prompt": "Review this PR",
                "members": [
                    {"agent_id": "alpha", "role": "architect"},
                    {"agent_id": "beta", "role": "perf"}
                ],
                "timeout_secs": 20
            }),
            None,
        )
        .await,
    );
    assert_eq!(council["count"], 2);
    assert_eq!(council["succeeded"], 2);
    assert_eq!(council["failed"], 0);
    let replies: Vec<&str> = council["responses"]
        .as_array()
        .expect("responses")
        .iter()
        .filter_map(|r| r["reply"].as_str())
        .collect();
    assert!(replies.iter().any(|r| r.contains("Alpha approves")));
    assert!(replies.iter().any(|r| r.contains("Beta suggests")));

    // 2. Approval-gated homelab_op rejects unsafe script names before prompting.
    let unsafe_resp = call_mcp_tool(
        &client,
        addr,
        "tok-c",
        "homelab_op",
        json!({"op": "run_backup", "target": "../evil.sh", "reason": "bad"}),
        None,
    )
    .await;
    assert_eq!(unsafe_resp["result"]["isError"], true);

    // Create an allowlisted ops script in REDSTART_OPS_DIR/backup/daily.sh.
    let ops_dir = work.join("ops");
    let backup_dir = ops_dir.join("backup");
    std::fs::create_dir_all(&backup_dir).expect("mkdir ops");
    let marker = work.join("ran.marker");
    let backup_script = backup_dir.join("daily.sh");
    std::fs::write(
        &backup_script,
        format!(
            "#!/usr/bin/env bash\necho ok > '{}'\necho backup-complete\n",
            marker.display()
        ),
    )
    .expect("write script");
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&backup_script)
            .expect("meta")
            .permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&backup_script, perms).expect("chmod");
    }
    redstart_server::mcp_homelab_op::set_ops_dir_override(Some(ops_dir.clone()));

    // Denying must NOT execute the script!
    let client_deny = client.clone();
    let deny_task = tokio::spawn(async move {
        call_mcp_tool(
            &client_deny,
            addr,
            "tok-c",
            "homelab_op",
            json!({
                "op": "run_backup",
                "target": "daily.sh",
                "reason": "Nightly backup test",
                "timeout_secs": 10
            }),
            None,
        )
        .await
    });
    let deny_id = poll_pending_op_id(&client, addr, "tok-c").await;
    client
        .post(format!("http://{addr}/api/fleet/ops/{deny_id}/respond"))
        .header("Authorization", "Bearer tok-c")
        .json(&json!({"approved": false}))
        .send()
        .await
        .expect("deny");
    let denied = extract_tool_json(&deny_task.await.expect("join deny"));
    assert_eq!(denied["status"], "denied");
    assert_eq!(denied["executed"], false);
    assert!(!marker.exists(), "denied op must never execute");

    // Approving executes the allowlisted script and captures stdout.
    let client_ok = client.clone();
    let ok_task = tokio::spawn(async move {
        call_mcp_tool(
            &client_ok,
            addr,
            "tok-c",
            "homelab_op",
            json!({
                "op": "run_backup",
                "target": "daily.sh",
                "reason": "Approved backup run",
                "timeout_secs": 10
            }),
            None,
        )
        .await
    });
    let ok_id = poll_pending_op_id(&client, addr, "tok-c").await;
    client
        .post(format!("http://{addr}/api/fleet/ops/{ok_id}/respond"))
        .header("Authorization", "Bearer tok-c")
        .json(&json!({"approved": true}))
        .send()
        .await
        .expect("approve");
    let approved = extract_tool_json(&ok_task.await.expect("join approve"));
    assert_eq!(approved["status"], "succeeded");
    assert_eq!(approved["executed"], true);
    assert_eq!(approved["stdout"], "backup-complete");
    assert!(marker.exists(), "approved op must execute");

    redstart_server::mcp_homelab_op::set_ops_dir_override(None);
    let _ = std::fs::remove_dir_all(&work);
    reg.shutdown_all();
}

#[cfg(unix)]
#[tokio::test]
async fn ask_council_supports_six_local_members_in_parallel() {
    let client = http_client();
    let work = unique_temp_dir("council-6");
    let mut agents = Vec::new();
    let mut members = Vec::new();
    for idx in 1..=6 {
        let id = format!("member{idx}");
        let script = write_mock_acp_script(
            &work,
            &format!("{id}.sh"),
            &format!("Opinion from member {idx}"),
        );
        agents.push(AgentSpec {
            id: id.clone(),
            label: format!("Member {idx}"),
            command: script.to_string_lossy().into_owned(),
            args: vec![],
            cwd: None,
        });
        members.push(json!({"agent_id": id, "role": format!("reviewer-{idx}")}));
    }
    let (addr, _db, reg) = spawn_test_host("tok-c6", agents).await;

    let council = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-c6",
            "ask_council",
            json!({
                "prompt": "Review this architecture",
                "members": members,
                "timeout_secs": 20
            }),
            None,
        )
        .await,
    );
    assert_eq!(council["count"], 6);
    assert_eq!(council["succeeded"], 6, "council response: {council}");
    assert_eq!(council["failed"], 0, "council response: {council}");

    let _ = std::fs::remove_dir_all(&work);
    reg.shutdown_all();
}

#[tokio::test]
async fn watch_threshold_cpu_pct_evaluates_live_metric() {
    let client = http_client();
    let (addr, _db, reg) = spawn_test_host("tok-cpu", vec![]).await;

    let created = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-cpu",
            "watch_threshold",
            json!({
                "action": "create",
                "name": "CPU live metric check",
                "metric": "cpu_pct",
                "comparator": ">=",
                "threshold": 0.0,
                "cooldown_secs": 300
            }),
            None,
        )
        .await,
    );
    let watch_id = created["id"].as_str().expect("watch id").to_owned();

    let checked = extract_tool_json(
        &call_mcp_tool(
            &client,
            addr,
            "tok-cpu",
            "watch_threshold",
            json!({"action": "check", "id": watch_id, "trigger": true}),
            None,
        )
        .await,
    );
    let val = checked["results"][0]["value"]
        .as_f64()
        .expect("cpu_pct must evaluate to a numeric value, not null");
    assert!((0.0..=100.0).contains(&val), "unexpected cpu_pct: {val}");
    assert_eq!(checked["results"][0]["breached"], true);
    assert_eq!(checked["results"][0]["triggered"], true);

    reg.shutdown_all();
}

#[tokio::test]
async fn shared_blackboard_concurrent_posts_on_wal_db_succeed_without_busy_errors() {
    let client = http_client();
    let work = unique_temp_dir("bb-wal");
    let db_path = work.join("state.sqlite");
    let db = ServerDb::open(&db_path).await.expect("open wal db");
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "idle".to_owned(),
            label: "Idle".to_owned(),
            command: "/bin/true".to_owned(),
            args: vec![],
            cwd: None,
        }],
        false,
        None,
    );
    let state = AppState {
        registry: registry.clone(),
        token: Some(Arc::new("tok-bb".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let app = build_router_with_db(state, db);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let futs = (0..16).map(|idx| {
        let client = client.clone();
        async move {
            call_mcp_tool(
                &client,
                addr,
                "tok-bb",
                "shared_blackboard",
                json!({
                    "action": "post",
                    "board": "concurrent-wal",
                    "key": format!("worker-{idx}"),
                    "author": format!("agent-{idx}"),
                    "content": format!("finding {idx}")
                }),
                None,
            )
            .await
        }
    });
    let responses = futures_util::future::join_all(futs).await;
    let mut seqs = std::collections::HashSet::new();
    for resp in responses {
        let entry = extract_tool_json(&resp);
        let seq = entry["seq"].as_i64().expect("seq");
        assert!(seqs.insert(seq), "duplicate seq {seq}");
    }
    assert_eq!(seqs.len(), 16);

    let _ = std::fs::remove_dir_all(&work);
    registry.shutdown_all();
}
