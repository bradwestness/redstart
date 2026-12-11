//! Stage 3 integration tests: unified cross-host + cross-agent sessions (`GET /api/sessions/all`,
//! `GET /api/fleet/sessions`), Smart `+ New` launch targets (`GET /api/fleet/launch-targets`),
//! authenticated single-hop session creation (`POST /api/sessions/create`, `POST /api/fleet/launch`),
//! and sandbox capability enforcement.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use redstart_protocol::SERVER_CAPABILITIES;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::fleet_launch::{
    FleetLaunchResponse, LaunchTargetsResponse, normalize_repo_grouping_key, score_launch_location,
};
use redstart_server::fleet_sessions::{FleetSessionsResponse, HostAllSessionsResponse};
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use redstart_server::host_manifest::{
    HostManifestResponse, ManifestAgentSummary, ManifestRepoSummary,
};
use redstart_server::mesh_registry::VerifiedMeshPeer;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db_auth_and_mesh};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use serde_json::json;
use tokio::net::TcpListener;
use tower::ServiceExt as _;

#[derive(Default)]
struct StaticWhoIs {
    self_info: TailscaleSelfInfo,
    by_ip: HashMap<IpAddr, TailscaleWhoIs>,
}

impl WhoIsProvider for StaticWhoIs {
    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        let out = self.by_ip.get(&ip).cloned();
        Box::pin(async move { out })
    }

    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo> {
        let info = self.self_info.clone();
        Box::pin(async move { info })
    }
}

fn mock_agent_cmd() -> (String, Vec<String>) {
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
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {}}}
    elif method == "session/new":
        cwd = (msg.get("params") or {}).get("cwd", "/")
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "created-sid-42", "cwd": cwd}}
    elif method == "session/list":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"sessions": []}}
    else:
        resp = {"jsonrpc": "2.0", "id": mid, "result": {}}
    print(json.dumps(resp), flush=True)
"#;
    (
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), script.to_owned()],
    )
}

fn test_app_state(token: &str) -> AppState {
    let (cmd, args) = mock_agent_cmd();
    let registry = AgentRegistry::from_specs(
        vec![
            AgentSpec {
                id: "omp".to_owned(),
                label: "omp".to_owned(),
                command: cmd.clone(),
                args: args.clone(),
                cwd: None,
            },
            AgentSpec {
                id: "claude".to_owned(),
                label: "Claude".to_owned(),
                command: cmd,
                args,
                cwd: None,
            },
        ],
        false,
        None,
    );
    AppState {
        registry,
        token: Some(Arc::new(token.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    }
}

async fn send_req(
    router: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    peer_addr: SocketAddr,
    body: Option<&str>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req_body = match body {
        Some(s) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(s.to_owned())
        }
        None => Body::empty(),
    };
    let mut req = builder.body(req_body).expect("request");
    req.extensions_mut().insert(ConnectInfo(peer_addr));
    let resp = router.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn handshake_advertises_stage3_capabilities_and_repo_grouping_normalizes() {
    assert!(SERVER_CAPABILITIES.contains(&"unified_recents"));
    assert!(SERVER_CAPABILITIES.contains(&"smart_launch"));

    let ssh_key =
        normalize_repo_grouping_key(Some("git@github.com:BradWestness/Redstart.git"), "redstart");
    let https_key =
        normalize_repo_grouping_key(Some("https://github.com/bradwestness/redstart"), "redstart");
    assert_eq!(ssh_key, https_key);
    assert_eq!(ssh_key, "git:github.com/bradwestness/redstart");

    assert!(
        score_launch_location(true, false, "host", true, false)
            > score_launch_location(true, false, "sandbox", true, false)
    );
    assert!(
        score_launch_location(true, false, "host", true, true)
            > score_launch_location(false, true, "host", true, false)
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn unified_sessions_and_remote_launch_work_across_two_hosts_and_block_sandbox() {
    let dir = std::env::temp_dir().join(format!("redstart-stage3-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tempdir");
    let peer_cwd = dir.to_string_lossy().into_owned();

    // Host B (sibling peer)
    let db_b = ServerDb::open_in_memory().await.expect("db b");
    db_b.upsert_meta(
        "remote-sess-1",
        Some(true),
        Some(false),
        Some("GPU training run"),
        Some(&peer_cwd),
    )
    .await
    .expect("pin b");
    db_b.record_session_agent("remote-sess-1", "claude")
        .await
        .expect("record b");
    let (router_b, _mesh_b) = build_router_with_db_auth_and_mesh(
        test_app_state("host-b-tok"),
        db_b,
        TailscaleAuthConfig::default(),
    );
    let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let addr_b = listener_b.local_addr().expect("addr b");
    tokio::spawn(async move {
        axum::serve(
            listener_b,
            router_b.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve b");
    });

    // Host A (local host) with Host B registered as enabled peer + sandbox caller WhoIs
    let db_a = ServerDb::open_in_memory().await.expect("db a");
    db_a.upsert_meta(
        "local-sess-1",
        Some(false),
        Some(false),
        Some("Fix primary menu"),
        Some(&peer_cwd),
    )
    .await
    .expect("meta a");
    db_a.record_session_agent("local-sess-1", "omp")
        .await
        .expect("record a");
    db_a.upsert_meta(
        "local-arch-1",
        Some(false),
        Some(true),
        Some("Old archived"),
        Some(&peer_cwd),
    )
    .await
    .expect("archive");
    db_a.record_session_agent("local-arch-1", "omp")
        .await
        .expect("record arch");

    let peer_url = format!("http://127.0.0.1:{}", addr_b.port());
    upsert_fleet_peer(
        db_a.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-b".to_owned()),
            name: Some("gpu-box".to_owned()),
            url: Some(peer_url.clone()),
            pairing_uri: None,
            token: Some("host-b-tok".to_owned()),
            clear_token: false,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
            host_id: Some("host-b-id".to_owned()),
            tailnet_dns_name: Some("gpu-box.tail99.ts.net".to_owned()),
        },
    )
    .await
    .expect("peer b saved");

    let mut whois = StaticWhoIs {
        self_info: TailscaleSelfInfo {
            available: true,
            dns_name: Some("macbook.tail99.ts.net".to_owned()),
            tailnet_suffix: Some("tail99.ts.net".to_owned()),
            user_id: Some(7),
            ..Default::default()
        },
        by_ip: HashMap::new(),
    };
    whois.by_ip.insert(
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 55)),
        TailscaleWhoIs {
            stable_id: "node-sandbox".to_owned(),
            node_name: "sandbox.tail99.ts.net".to_owned(),
            host_name: "sandbox".to_owned(),
            user_id: None,
            login_name: None,
            display_name: None,
            tags: vec!["tag:redstart-sandbox".to_owned()],
            redstart_grants: vec![],
        },
    );
    let (router_a, mesh_a) = build_router_with_db_auth_and_mesh(
        test_app_state("host-a-tok"),
        db_a,
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::Auto,
            provider: Arc::new(whois),
            ..TailscaleAuthConfig::default()
        },
    );

    // Seed Host B manifest into mesh_a so launch-targets sees Host B's repos & agents.
    mesh_a
        .set_peers_for_test(vec![VerifiedMeshPeer {
            host_id: "host-b-id".to_owned(),
            host_name: "gpu-box".to_owned(),
            dns_name: "gpu-box.tail99.ts.net".to_owned(),
            web_url: peer_url.clone(),
            ws_url: format!("ws://127.0.0.1:{}/ws", addr_b.port()),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "host".to_owned(),
            tags: vec![],
            tailscale_auth: true,
            discovered_at: 1_700_000_000,
            manifest: Some(HostManifestResponse {
                host_id: "host-b-id".to_owned(),
                host_name: "gpu-box".to_owned(),
                tailnet_dns_name: Some("gpu-box.tail99.ts.net".to_owned()),
                web_url: peer_url.clone(),
                ws_url: format!("ws://127.0.0.1:{}/ws", addr_b.port()),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                server_version: "0.3.0".to_owned(),
                api_version: 1,
                capabilities: vec![],
                tailscale_auth_mode: TailscaleAuthMode::Auto,
                tailscale_auth_active: true,
                tailscale_tags: vec![],
                role: "host".to_owned(),
                agents: vec![ManifestAgentSummary {
                    id: "claude".to_owned(),
                    name: "Claude".to_owned(),
                    running: false,
                    is_default: true,
                    remote_host_id: None,
                    remote_host_name: None,
                    remote_agent_id: None,
                }],
                repos: vec![ManifestRepoSummary {
                    name: "redstart".to_owned(),
                    path: peer_cwd.clone(),
                    git_remote_url: Some("https://github.com/bradwestness/redstart".to_owned()),
                    branch: Some("main".to_owned()),
                }],
                shared_mcp_servers: vec![],
                caller: redstart_server::auth::CallerAuthSummary {
                    auth_kind: redstart_server::auth::AuthKind::BearerToken,
                    role: Some("owner".to_owned()),
                    login: None,
                    node_name: None,
                    tags: vec![],
                    capabilities: vec![],
                },
            }),
        }])
        .await;

    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50000);
    let auth_hdr = [("authorization", "Bearer host-a-tok")];

    // 1. Local single-host /api/sessions/all excludes archived by default & never cold-spawns.
    let (st, body) = send_req(
        &router_a,
        Method::GET,
        "/api/sessions/all",
        &auth_hdr,
        loopback,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let all_local: HostAllSessionsResponse = serde_json::from_str(&body).expect("local sessions");
    assert_eq!(all_local.sessions.len(), 1);
    assert_eq!(all_local.sessions[0].session_id, "local-sess-1");
    assert_eq!(all_local.sessions[0].agent_id, "omp");

    // 2. Aggregated /api/fleet/sessions merges Host A + Host B with pinned remote session first.
    let (st, body) = send_req(
        &router_a,
        Method::GET,
        "/api/fleet/sessions",
        &auth_hdr,
        loopback,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let fleet: FleetSessionsResponse = serde_json::from_str(&body).expect("fleet sessions");
    assert!(fleet.has_multiple_hosts);
    assert_eq!(fleet.reachable_hosts, 2);
    assert_eq!(fleet.sessions.len(), 2);
    assert_eq!(fleet.sessions[0].session_id, "remote-sess-1");
    assert!(!fleet.sessions[0].is_self);
    assert_eq!(fleet.sessions[0].host_name, "gpu-box");
    assert_eq!(fleet.sessions[0].agent_id, "claude");
    assert_eq!(fleet.sessions[1].session_id, "local-sess-1");
    assert!(fleet.sessions[1].is_self);

    // 3. Single-hop loop guard rejects inbound X-Redstart-Fleet-Hop: 1.
    let (st, _) = send_req(
        &router_a,
        Method::GET,
        "/api/fleet/sessions",
        &[
            ("authorization", "Bearer host-a-tok"),
            ("x-redstart-fleet-hop", "1"),
        ],
        loopback,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Sandbox caller is denied /api/fleet/sessions and /api/fleet/launch.
    let sb_hdr = [("x-forwarded-for", "100.64.0.55")];
    let (st, _) = send_req(
        &router_a,
        Method::GET,
        "/api/fleet/sessions",
        &sb_hdr,
        loopback,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/launch",
        &sb_hdr,
        loopback,
        Some(&json!({"host_id": "host-b-id", "agent_id": "claude", "cwd": peer_cwd}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 5. GET /api/fleet/launch-targets returns hosts & repos with recommended host.
    let (st, body) = send_req(
        &router_a,
        Method::GET,
        "/api/fleet/launch-targets",
        &auth_hdr,
        loopback,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let targets: LaunchTargetsResponse = serde_json::from_str(&body).expect("launch targets");
    assert!(targets.has_multiple_hosts);
    assert!(
        targets
            .hosts
            .iter()
            .any(|h| h.host_id == "host-b-id" && h.online)
    );
    assert!(targets.repos.iter().any(|r| r.name == "redstart"));

    // 6. POST /api/fleet/launch creates a remote session on Host B and returns its session_id.
    let (st, body) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/launch",
        &auth_hdr,
        loopback,
        Some(&json!({"host_id": "host-b-id", "agent_id": "claude", "cwd": peer_cwd}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let launched: FleetLaunchResponse = serde_json::from_str(&body).expect("fleet launch");
    assert!(!launched.is_self);
    assert_eq!(launched.host_id, "host-b-id");
    assert_eq!(launched.agent_id, "claude");
    assert_eq!(launched.session_id.as_deref(), Some("created-sid-42"));

    // 7. Unknown host returns 404; invalid local cwd returns 400.
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/launch",
        &auth_hdr,
        loopback,
        Some(&json!({"host_id": "unknown-host", "cwd": peer_cwd}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/sessions/create",
        &auth_hdr,
        loopback,
        Some(&json!({"cwd": "/definitely/does/not/exist/redstart-stage3"}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[test]
fn parse_fleet_hop_fails_closed_on_duplicate_comma_or_invalid_headers() {
    let mut hdrs = axum::http::HeaderMap::new();
    assert_eq!(redstart_server::mcp_fleet::parse_fleet_hop(&hdrs), 0);

    hdrs.append("x-redstart-fleet-hop", "0".parse().expect("h1"));
    hdrs.append("x-redstart-fleet-hop", "1".parse().expect("h2"));
    assert_eq!(redstart_server::mcp_fleet::parse_fleet_hop(&hdrs), 1);

    let mut comma = axum::http::HeaderMap::new();
    comma.insert("x-redstart-fleet-hop", "0, 1".parse().expect("comma"));
    assert_eq!(redstart_server::mcp_fleet::parse_fleet_hop(&comma), 1);

    let mut bad = axum::http::HeaderMap::new();
    bad.insert("x-redstart-fleet-hop", "256".parse().expect("overflow"));
    assert_eq!(redstart_server::mcp_fleet::parse_fleet_hop(&bad), u8::MAX);
}
