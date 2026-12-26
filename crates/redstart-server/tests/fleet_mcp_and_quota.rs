//! Integration tests for expanded MCP host forwarding (`mcp_fleet`) and
//! fleet-wide account quota aggregation (`GET /api/agents/quota?scope=all`,
//! `GET /partials/agent-quota?scope=all`, `FLEET_READ` gating, and sandbox peer exclusion).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::get;
use http_body_util::BodyExt as _;
use redstart_server::agent_quota::{AgentQuotaEntry, AgentQuotaResponse};
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use redstart_server::mcp_fleet::attach_host_param_to_tools;
use redstart_server::mesh_registry::VerifiedMeshPeer;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db_auth_and_mesh};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleAclGrant, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

struct StaticWhoIs {
    self_info: TailscaleSelfInfo,
    peers: HashMap<IpAddr, TailscaleWhoIs>,
}

impl WhoIsProvider for StaticWhoIs {
    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo> {
        let info = self.self_info.clone();
        Box::pin(async move { info })
    }

    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        let entry = self.peers.get(&ip).cloned();
        Box::pin(async move { entry })
    }
}

fn sessions_only_and_host_peer_config() -> (TailscaleAuthConfig, IpAddr, IpAddr) {
    let sessions_only_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 2, 10));
    let host_peer_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 2, 11));
    let peers = HashMap::from([
        (
            sessions_only_ip,
            TailscaleWhoIs {
                stable_id: "nSessOnlyQuota".to_owned(),
                node_name: "guest.tail99.ts.net".to_owned(),
                host_name: "guest".to_owned(),
                user_id: Some(99),
                login_name: Some("guest@example.com".to_owned()),
                display_name: Some("Guest".to_owned()),
                tags: Vec::new(),
                redstart_grants: vec![TailscaleAclGrant {
                    role: None,
                    capabilities: vec!["sessions".to_owned()],
                }],
            },
        ),
        (
            host_peer_ip,
            TailscaleWhoIs {
                stable_id: "nHostQuota".to_owned(),
                node_name: "sibling.tail99.ts.net".to_owned(),
                host_name: "sibling".to_owned(),
                user_id: None,
                login_name: None,
                display_name: None,
                tags: vec!["tag:redstart".to_owned()],
                redstart_grants: Vec::new(),
            },
        ),
    ]);
    let cfg = TailscaleAuthConfig {
        mode: TailscaleAuthMode::On,
        trusted_peer_tags: vec!["tag:redstart".to_owned()],
        owner_logins: vec!["owner@example.com".to_owned()],
        allow_untagged_same_user_peers: false,
        provider: Arc::new(StaticWhoIs {
            self_info: TailscaleSelfInfo {
                available: true,
                user_id: Some(1),
                login_name: Some("owner@example.com".to_owned()),
                tailnet_suffix: Some("tail99.ts.net".to_owned()),
                dns_name: Some("workstation.tail99.ts.net".to_owned()),
                tags: Vec::new(),
            },
            peers,
        }),
    };
    (cfg, sessions_only_ip, host_peer_ip)
}

async fn send_req(app: &Router, peer_ip: IpAddr, uri: &str) -> (StatusCode, String) {
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::HOST, "workstation.tail99.ts.net")
        .body(Body::empty())
        .expect("build request");
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(peer_ip, 44321)));
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn attach_host_param_covers_session_agent_schedule_and_quota_tools() {
    let expected_forwardable = [
        "list_sessions",
        "list_agents",
        "manage_session",
        "list_schedules",
        "save_schedule",
        "delete_schedule",
        "run_schedule",
        "agent_quota",
    ];
    let expected_local_only = ["notify_phone", "list_fleet_hosts", "wait_for_human"];

    let mut tools: Vec<Value> = expected_forwardable
        .iter()
        .chain(expected_local_only.iter())
        .map(|name| {
            json!({
                "name": name,
                "description": "test tool",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            })
        })
        .collect();

    attach_host_param_to_tools(&mut tools);

    for name in expected_forwardable {
        let tool = tools
            .iter()
            .find(|t| t["name"] == name)
            .expect("tool present");
        assert!(
            tool["inputSchema"]["properties"].get("host").is_some(),
            "expected `{name}` to expose optional `host` fleet forwarding param"
        );
    }
    for name in expected_local_only {
        let tool = tools
            .iter()
            .find(|t| t["name"] == name)
            .expect("tool present");
        assert!(
            tool["inputSchema"]["properties"].get("host").is_none(),
            "expected local-only `{name}` not to expose `host` forwarding param"
        );
    }
}

async fn spawn_mock_quota_peer() -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let peer_app = Router::new().route(
        "/api/agents/quota",
        get(|| async {
            axum::Json(AgentQuotaResponse {
                fetched_at: 1_796_600_100,
                host_count: 1,
                agents: vec![AgentQuotaEntry {
                    agent_id: "remote-agy".to_owned(),
                    label: "Remote Agy".to_owned(),
                    status: "ok".to_owned(),
                    source: "cli:agy".to_owned(),
                    description: Some("Remote quota healthy".to_owned()),
                    fetched_at: 1_796_600_100,
                    ..AgentQuotaEntry::default()
                }],
            })
        }),
    );
    let peer_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind peer");
    let peer_addr = peer_listener.local_addr().expect("peer addr");
    let peer_handle = tokio::spawn(async move {
        let _ = axum::serve(peer_listener, peer_app).await;
    });
    (peer_addr, peer_handle)
}

#[tokio::test]
async fn fleet_quota_enforces_fleet_read_aggregates_peers_and_excludes_sandboxes() {
    let (peer_addr, peer_handle) = spawn_mock_quota_peer().await;

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    upsert_fleet_peer(
        db.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-gpu".to_owned()),
            pairing_uri: None,
            name: Some("gpu-box".to_owned()),
            url: Some(format!("http://{peer_addr}")),
            token: None,
            clear_token: false,
            host_id: Some("host-gpu".to_owned()),
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert workstation peer");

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
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (ts_cfg, sessions_only_ip, host_peer_ip) = sessions_only_and_host_peer_config();
    let (app, mesh) = build_router_with_db_auth_and_mesh(state, db, ts_cfg);
    mesh.set_peers_for_test(vec![VerifiedMeshPeer {
        host_id: "host-sb".to_owned(),
        host_name: "sandbox-1".to_owned(),
        dns_name: "sandbox-1.tail99.ts.net".to_owned(),
        web_url: "http://127.0.0.1:19999".to_owned(),
        ws_url: "ws://127.0.0.1:19999/acp".to_owned(),
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        role: "sandbox".to_owned(),
        tags: vec!["tag:redstart-sandbox".to_owned()],
        tailscale_auth: true,
        discovered_at: 1_796_600_000,
        manifest: None,
    }]);

    // 1. Sessions-only caller (no FLEET_READ) is rejected on scope=all (JSON & partial),
    // and sees host_count=1 on local scope so peer count is never leaked.
    let (st, _) = send_req(&app, sessions_only_ip, "/api/agents/quota?scope=all").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_req(&app, sessions_only_ip, "/partials/agent-quota?scope=all").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, local_body) = send_req(&app, sessions_only_ip, "/api/agents/quota").await;
    assert_eq!(st, StatusCode::OK);
    let local_snap: AgentQuotaResponse = serde_json::from_str(&local_body).expect("local snap");
    assert_eq!(local_snap.host_count, 1);

    // 2. Trusted host peer (has FLEET_READ) sees host_count=2 (self + gpu-box; sandbox excluded)
    // and receives both local and remote entries stamped with host_name on scope=all.
    let (st, fleet_body) = send_req(&app, host_peer_ip, "/api/agents/quota?scope=all").await;
    assert_eq!(st, StatusCode::OK);
    let fleet_snap: AgentQuotaResponse = serde_json::from_str(&fleet_body).expect("fleet snap");
    assert_eq!(fleet_snap.host_count, 2);
    assert_eq!(fleet_snap.agents.len(), 2);
    assert!(
        fleet_snap
            .agents
            .iter()
            .any(|e| e.agent_id == "remote-agy" && e.host_name.as_deref() == Some("gpu-box"))
    );
    assert!(
        fleet_snap
            .agents
            .iter()
            .all(|e| e.host_name.as_deref() != Some("sandbox-1"))
    );

    // 3. HTMX partial renders the @gpu-box host pill and "This host" toggle button.
    let (st, html) = send_req(&app, host_peer_ip, "/partials/agent-quota?scope=all").await;
    assert_eq!(st, StatusCode::OK);
    assert!(html.contains("@gpu-box"));
    assert!(html.contains("This host"));

    peer_handle.abort();
}

#[tokio::test]
async fn fetch_peer_update_check_bypasses_remote_update_cache_with_force_query() {
    let saw_force = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_force_srv = Arc::clone(&saw_force);
    let peer_app = Router::new().route(
        "/api/server/update/check",
        get(move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
            let flag = Arc::clone(&saw_force_srv);
            async move {
                flag.store(q.get("force").map(String::as_str) == Some("1"), std::sync::atomic::Ordering::SeqCst);
                axum::Json(json!({"eligible":true,"current_version":"0.10.4","latest_version":"0.11.0","update_available":true,"asset_available":true}))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, peer_app).await;
    });
    let peer = redstart_server::fleet_store::FleetPeerRecord {
        id: "p1".into(),
        name: "mac".into(),
        web_url: format!("http://{addr}"),
        ws_url: format!("ws://{addr}/acp"),
        host_id: Some("h1".into()),
        tailnet_dns_name: None,
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 0,
        updated_at: 0,
        source: redstart_server::fleet_store::PeerSource::Manual,
        role: None,
        tailscale_tags: vec![],
    };
    let res = redstart_server::fleet_client::fetch_peer_update_check(&peer, None)
        .await
        .expect("check");
    handle.abort();
    assert!(saw_force.load(std::sync::atomic::Ordering::SeqCst));
    assert!(res.update_available);
}

#[cfg(unix)]
struct TempDirGuard(std::path::PathBuf);

#[cfg(unix)]
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn write_rendezvous_agy_script(
    dir: &std::path::Path,
    local_started: &std::path::Path,
    peer_started: &std::path::Path,
) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let fake_agy = dir.join("agy");
    let script = format!(
        "#!/bin/sh\n\
         : > \"{}\"\n\
         i=0\n\
         while [ ! -f \"{}\" ] && [ \"$i\" -lt 300 ]; do\n\
           sleep 0.01\n\
           i=$((i + 1))\n\
         done\n\
         if [ ! -f \"{}\" ]; then\n\
           echo 'peer did not start concurrently' >&2\n\
           exit 1\n\
         fi\n\
         printf '%s\\n' '{{\"status\":\"SUCCESS\",\"command\":{{\"name\":\"usage\",\"data\":{{\"description\":\"Local concurrent ok\",\"groups\":[]}}}}}}'\n",
        local_started.display(),
        peer_started.display(),
        peer_started.display(),
    );
    std::fs::write(&fake_agy, script).expect("write fake agy");
    let mut perms = std::fs::metadata(&fake_agy).expect("stat").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&fake_agy, perms).expect("chmod");
    fake_agy
}

#[cfg(unix)]
async fn spawn_rendezvous_quota_peer(
    local_started: std::path::PathBuf,
    peer_started: std::path::PathBuf,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let peer_app = Router::new().route(
        "/api/agents/quota",
        get(move || {
            let local_flag = local_started.clone();
            let peer_flag = peer_started.clone();
            async move {
                let _ = std::fs::write(&peer_flag, b"1");
                for _ in 0..300 {
                    if local_flag.exists() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                axum::Json(AgentQuotaResponse {
                    fetched_at: 1_796_600_200,
                    host_count: 1,
                    agents: vec![AgentQuotaEntry {
                        agent_id: "remote-agy".to_owned(),
                        label: "Remote Agy".to_owned(),
                        status: "ok".to_owned(),
                        source: "cli:agy".to_owned(),
                        description: Some("Peer concurrent ok".to_owned()),
                        fetched_at: 1_796_600_200,
                        ..AgentQuotaEntry::default()
                    }],
                })
            }
        }),
    );
    let peer_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind peer");
    let peer_addr = peer_listener.local_addr().expect("peer addr");
    let peer_handle = tokio::spawn(async move {
        let _ = axum::serve(peer_listener, peer_app).await;
    });
    (peer_addr, peer_handle)
}

#[cfg(unix)]
#[tokio::test]
async fn fleet_quota_runs_local_probe_and_peer_fanout_concurrently() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "redstart-fleet-quota-concurrent-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let _guard = TempDirGuard(dir.clone());
    let local_started = dir.join("local_started");
    let peer_started = dir.join("peer_started");
    let fake_agy = write_rendezvous_agy_script(&dir, &local_started, &peer_started);
    let (peer_addr, peer_handle) = spawn_rendezvous_quota_peer(local_started, peer_started).await;

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    upsert_fleet_peer(
        db.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-concurrent".to_owned()),
            pairing_uri: None,
            name: Some("gpu-concurrent".to_owned()),
            url: Some(format!("http://{peer_addr}")),
            token: None,
            clear_token: false,
            host_id: Some("host-gpu-c".to_owned()),
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert peer");

    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "agy-concurrent-test".to_owned(),
            label: "Antigravity".to_owned(),
            command: fake_agy.to_string_lossy().into_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let state = AppState {
        registry,
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let (ts_cfg, _, host_peer_ip) = sessions_only_and_host_peer_config();
    let (app, _mesh) = build_router_with_db_auth_and_mesh(state, db, ts_cfg);

    let (st, body) = send_req(&app, host_peer_ip, "/api/agents/quota?scope=all&refresh=1").await;
    assert_eq!(st, StatusCode::OK);
    let snap: AgentQuotaResponse = serde_json::from_str(&body).expect("parse concurrent snap");
    assert_eq!(snap.host_count, 2);
    assert!(
        snap.agents.iter().any(|e| {
            e.agent_id == "agy-concurrent-test"
                && e.status == "ok"
                && e.description.as_deref() == Some("Local concurrent ok")
        }),
        "expected local probe to succeed via concurrent rendezvous with peer: {snap:?}"
    );
    assert!(
        snap.agents.iter().any(|e| {
            e.agent_id == "remote-agy"
                && e.status == "ok"
                && e.host_name.as_deref() == Some("gpu-concurrent")
        }),
        "expected peer quota entry: {snap:?}"
    );

    peer_handle.abort();
}
