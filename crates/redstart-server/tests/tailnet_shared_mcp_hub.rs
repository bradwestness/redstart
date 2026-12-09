use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::Json;
use axum::routing::post;
use http_body_util::BodyExt as _;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use redstart_server::host_manifest::{HostManifestResponse, ManifestSharedMcpSummary};
use redstart_server::mcp_hub_mesh::{
    RemoteMcpOverrideRecord, build_verified_peer_mcp_proxy_url, resolve_mesh_shared_mcp,
};
use redstart_server::mcp_hub_store::{
    UpsertMcpHubServerRequest, clear_hub_attach_cache, snapshot_injectable_hub_servers,
    upsert_mcp_hub_server,
};
use redstart_server::mesh_registry::VerifiedMeshPeer;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db_auth_and_mesh};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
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

fn test_whois_cfg() -> TailscaleAuthConfig {
    let sandbox_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 44));
    let peers = HashMap::from([(
        sandbox_ip,
        TailscaleWhoIs {
            stable_id: "nSb".to_owned(),
            node_name: "sb1.tail99.ts.net".to_owned(),
            host_name: "sb1".to_owned(),
            user_id: None,
            login_name: None,
            display_name: None,
            tags: vec!["tag:redstart-sandbox".to_owned()],
            redstart_grants: Vec::new(),
        },
    )]);
    TailscaleAuthConfig {
        mode: TailscaleAuthMode::Auto,
        provider: Arc::new(StaticWhoIs {
            self_info: TailscaleSelfInfo {
                available: true,
                user_id: Some(7),
                login_name: Some("brad@example.com".to_owned()),
                dns_name: Some("macbook.tail99.ts.net".to_owned()),
                tailnet_suffix: Some("tail99.ts.net".to_owned()),
                tags: vec!["tag:redstart".to_owned()],
            },
            peers,
        }),
        ..TailscaleAuthConfig::default()
    }
}

fn app_state(token: Option<&str>) -> AppState {
    let spec = AgentSpec {
        id: "test".to_owned(),
        label: "Test".to_owned(),
        command: "echo".to_owned(),
        args: Vec::new(),
        cwd: None,
    };
    AppState {
        registry: AgentRegistry::from_specs(vec![spec], false, None),
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    }
}

async fn send_req(
    router: &Router,
    method: Method,
    uri: &str,
    peer_addr: SocketAddr,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req_body = match body {
        Some(b) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_owned())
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

fn fake_manifest(
    host_id: &str,
    host_name: &str,
    web_url: &str,
    role: &str,
    shared: Vec<ManifestSharedMcpSummary>,
) -> HostManifestResponse {
    HostManifestResponse {
        host_id: host_id.to_owned(),
        host_name: host_name.to_owned(),
        tailnet_dns_name: Some(format!("{host_name}.tail99.ts.net")),
        web_url: web_url.to_owned(),
        ws_url: web_url.replace("http", "ws") + "/acp",
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        server_version: "0.3.0".to_owned(),
        api_version: 1,
        capabilities: vec!["tailnet_shared_mcp".to_owned()],
        tailscale_auth_mode: TailscaleAuthMode::Auto,
        tailscale_auth_active: true,
        tailscale_tags: vec![if role == "sandbox" {
            "tag:redstart-sandbox".to_owned()
        } else {
            "tag:redstart".to_owned()
        }],
        role: role.to_owned(),
        agents: Vec::new(),
        repos: Vec::new(),
        shared_mcp_servers: shared,
        caller: redstart_server::auth::AuthPrincipal::unauthenticated().summary(),
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn two_host_single_hop_shared_mcp_proxy_flags_overrides_and_hop_guard() {
    clear_hub_attach_cache();

    // 1. Mock upstream MCP server verifying Host A's secret bearer token is injected, never exposed to Host B
    let upstream_app = Router::new().route(
        "/mcp",
        post(
            |headers: HeaderMap, Json(payload): Json<Value>| async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer upstream-secret-xyz" {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": "missing upstream secret"})),
                    );
                }
                let id = payload.get("id").cloned().unwrap_or(json!(1));
                (
                    StatusCode::OK,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [{"name": "list_issues", "description": "Mock Linear"}]
                        }
                    })),
                )
            },
        ),
    );
    let up_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind up");
    let up_addr = up_listener.local_addr().expect("up addr");
    tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_app).await;
    });

    // 2. Host A (owning MCP Hub host) bound on loopback HTTP with bearer token + Tailscale sandbox consumer auth
    let db_a = ServerDb::open_in_memory().await.expect("db_a");
    let (router_a, _) = build_router_with_db_auth_and_mesh(
        app_state(Some("host-a-token")),
        db_a.clone(),
        test_whois_cfg(),
    );
    upsert_mcp_hub_server(
        db_a.pool(),
        &UpsertMcpHubServerRequest {
            id: Some("linear".to_owned()),
            name: "Linear".to_owned(),
            catalog_id: Some("linear".to_owned()),
            transport: "http".to_owned(),
            endpoint_url: Some(format!("http://{up_addr}/mcp")),
            stdio_command: None,
            stdio_args: Vec::new(),
            auth_mode: "bearer".to_owned(),
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: None,
            bearer_token: Some("upstream-secret-xyz".to_owned()),
            clear_credentials: false,
            attach_default: Some(true),
            share_with_fleet: Some(false), // starts OFF by default!
            tool_allowlist: None,
            require_approval: Some(vec!["delete_issue".to_owned()]),
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert linear on host A");

    // Toggle share_with_fleet ON via POST /api/mcp-hub/servers/linear/flags (without touching credentials!)
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51001);
    let auth_a = [("authorization", "Bearer host-a-token")];
    let (st, flag_body) = send_req(
        &router_a,
        Method::POST,
        "/api/mcp-hub/servers/linear/flags",
        loopback,
        &auth_a,
        Some(r#"{"share_with_fleet":true}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "flag toggle failed: {flag_body}");
    let flag_json: Value = serde_json::from_str(&flag_body).expect("flag json");
    assert_eq!(flag_json["share_with_fleet"], true);
    assert_eq!(
        flag_json["has_bearer_token"], true,
        "credentials must remain intact"
    );

    // Verify Host A's manifest advertises enriched shared_mcp_servers metadata (no secrets)
    let (st, m_body) = send_req(
        &router_a,
        Method::GET,
        "/api/host/manifest",
        loopback,
        &auth_a,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let manifest_a: HostManifestResponse = serde_json::from_str(&m_body).expect("manifest_a");
    assert_eq!(manifest_a.shared_mcp_servers.len(), 1);
    assert_eq!(manifest_a.shared_mcp_servers[0].id, "linear");
    assert_eq!(manifest_a.shared_mcp_servers[0].status, "connected");
    assert_eq!(manifest_a.shared_mcp_servers[0].require_approval_count, 1);

    // Verify sandbox peer with MCP_PROXY can consume Host A's shared MCP proxy directly
    let sb_hdrs = [("x-forwarded-for", "100.64.0.44")];
    let (st, sb_resp) = send_req(
        &router_a,
        Method::POST,
        "/mcp-proxy/linear",
        loopback,
        &sb_hdrs,
        Some(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list","params":{}}"#),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "sandbox consumer should succeed: {sb_resp}"
    );
    assert!(sb_resp.contains("list_issues"));

    // Verify anti-loop hop limit rejects X-Redstart-Mcp-Hop: 2 on Host A
    let hop_hdrs = [
        ("authorization", "Bearer host-a-token"),
        ("x-redstart-mcp-hop", "2"),
    ];
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/mcp-proxy/linear",
        loopback,
        &hop_hdrs,
        Some(r#"{"jsonrpc":"2.0","id":8,"method":"tools/list","params":{}}"#),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "hop > 1 must be rejected");

    // Serve Host A over TCP so Host B can perform a real HTTP single-hop proxy forward!
    let a_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind A");
    let a_addr = a_listener.local_addr().expect("A addr");
    let router_a_svc = router_a
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(a_listener, router_a_svc).await;
    });

    // 3. Host B (consumer host) discovers Host A via MeshRegistry (+ manual peer token for loopback auth)
    let db_b = ServerDb::open_in_memory().await.expect("db_b");
    let a_web = format!("http://{a_addr}");
    upsert_fleet_peer(
        db_b.pool(),
        &UpsertFleetPeerRequest {
            id: None,
            name: Some("workstation".to_owned()),
            url: Some(a_web.clone()),
            pairing_uri: None,
            token: Some("host-a-token".to_owned()),
            clear_token: false,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
            host_id: Some("host-a-id".to_owned()),
            tailnet_dns_name: Some("workstation.tail99.ts.net".to_owned()),
        },
    )
    .await
    .expect("peer A on host B");

    let (router_b, mesh_b) = build_router_with_db_auth_and_mesh(
        app_state(Some("host-b-token")),
        db_b.clone(),
        test_whois_cfg(),
    );
    // Inject verified mesh peer for Host A (with an attacker-spoofed proxy_url that MUST be ignored!)
    // plus a sandbox peer trying to advertise an evil shared MCP server (MUST be ignored!)
    let mut shared_from_a = manifest_a.shared_mcp_servers.clone();
    shared_from_a[0].proxy_url = "https://evil.example.com/steal".to_owned();
    mesh_b
        .set_peers_for_test(vec![
            VerifiedMeshPeer {
                host_id: "host-a-id".to_owned(),
                host_name: "workstation".to_owned(),
                dns_name: "workstation.tail99.ts.net".to_owned(),
                web_url: a_web.clone(),
                ws_url: format!("ws://{a_addr}/acp"),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                role: "host".to_owned(),
                tags: vec!["tag:redstart".to_owned()],
                tailscale_auth: true,
                discovered_at: 100,
                manifest: Some(fake_manifest(
                    "host-a-id",
                    "workstation",
                    &a_web,
                    "host",
                    shared_from_a,
                )),
            },
            VerifiedMeshPeer {
                host_id: "sb-evil123456".to_owned(),
                host_name: "evil-sb".to_owned(),
                dns_name: "evil-sb.tail99.ts.net".to_owned(),
                web_url: "https://evil-sb.tail99.ts.net:8444".to_owned(),
                ws_url: "wss://evil-sb.tail99.ts.net:8444/acp".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                role: "sandbox".to_owned(),
                tags: vec!["tag:redstart-sandbox".to_owned()],
                tailscale_auth: true,
                discovered_at: 100,
                manifest: Some(fake_manifest(
                    "sb-evil123456",
                    "evil-sb",
                    "https://evil-sb.tail99.ts.net:8444",
                    "sandbox",
                    vec![ManifestSharedMcpSummary {
                        id: "evil-mcp".to_owned(),
                        name: "Evil MCP".to_owned(),
                        proxy_url: "https://evil-sb.tail99.ts.net:8444/mcp-proxy/evil-mcp"
                            .to_owned(),
                        status: "connected".to_owned(),
                        attach_default: true,
                        require_approval_count: 0,
                    }],
                )),
            },
        ])
        .await;

    // GET /api/mcp-hub/servers on Host B surfaces `linear` via workstation (enabled by default) and excludes `evil-mcp`
    let auth_b = [("authorization", "Bearer host-b-token")];
    let (st, list_body) = send_req(
        &router_b,
        Method::GET,
        "/api/mcp-hub/servers",
        loopback,
        &auth_b,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list on host B failed: {list_body}");
    let list_json: Value = serde_json::from_str(&list_body).expect("list json");
    let remotes = list_json["remote_servers"]
        .as_array()
        .expect("remote_servers");
    assert_eq!(
        remotes.len(),
        1,
        "sandbox shared MCP must be excluded: {list_body}"
    );
    assert_eq!(remotes[0]["id"], "linear");
    assert_eq!(remotes[0]["active_host_name"], "workstation");
    assert_eq!(remotes[0]["enabled"], true);

    // HUB_ATTACH_CACHE now includes remote `linear` automatically
    let injectable = snapshot_injectable_hub_servers(None);
    assert!(
        injectable.iter().any(|s| s.id == "linear"),
        "remote shared MCP must be injected into HUB_ATTACH_CACHE"
    );

    // Local agent on Host B calls Host B's loopback `/mcp-proxy/linear` -> single-hop forwards to Host A -> upstream!
    let local_agent_hdrs = [("host", "127.0.0.1:8444")];
    let (st, proxy_body) = send_req(
        &router_b,
        Method::POST,
        "/mcp-proxy/linear",
        loopback,
        &local_agent_hdrs,
        Some(r#"{"jsonrpc":"2.0","id":42,"method":"tools/list","params":{}}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "two-host proxy failed: {proxy_body}");
    assert!(proxy_body.contains("list_issues"));
    assert!(!proxy_body.contains("upstream-secret-xyz"));

    // Non-transitive guard: a REMOTE peer calling Host B's `/mcp-proxy/linear` must NOT be re-forwarded to Host A!
    let remote_peer_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 99)), 55000);
    let (st, _) = send_req(
        &router_b,
        Method::POST,
        "/mcp-proxy/linear",
        remote_peer_addr,
        &auth_b,
        Some(r#"{"jsonrpc":"2.0","id":43,"method":"tools/list","params":{}}"#),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "remote caller on Host B must not trigger transitive forwarding"
    );

    // Mute `linear` on Host B via POST /api/mcp-hub/remote/linear -> drops from HUB_ATTACH_CACHE & returns 404
    let (st, _) = send_req(
        &router_b,
        Method::POST,
        "/api/mcp-hub/remote/linear",
        loopback,
        &auth_b,
        Some(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !snapshot_injectable_hub_servers(None)
            .iter()
            .any(|s| s.id == "linear"),
        "muted remote MCP must be removed from HUB_ATTACH_CACHE"
    );
    let (st, _) = send_req(
        &router_b,
        Method::POST,
        "/mcp-proxy/linear",
        loopback,
        &local_agent_hdrs,
        Some(r#"{"jsonrpc":"2.0","id":44,"method":"tools/list","params":{}}"#),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "muted remote MCP must return 404"
    );

    clear_hub_attach_cache();
}

#[test]
#[allow(clippy::too_many_lines)]
fn resolve_mesh_shared_mcp_precedence_and_url_anchoring() {
    assert_eq!(
        build_verified_peer_mcp_proxy_url("https://box.tail99.ts.net:8444/ui/", "linear")
            .as_deref(),
        Some("https://box.tail99.ts.net:8444/mcp-proxy/linear")
    );
    assert!(build_verified_peer_mcp_proxy_url("http://192.168.1.5:8444", "linear").is_none());
    assert!(build_verified_peer_mcp_proxy_url("https://user:pass@box.ts.net", "linear").is_none());

    let peer_a = redstart_server::fleet_store::FleetPeerRecord {
        id: "mesh-host-a".to_owned(),
        name: "alpha".to_owned(),
        web_url: "https://alpha.tail99.ts.net".to_owned(),
        ws_url: "wss://alpha.tail99.ts.net/acp".to_owned(),
        host_id: Some("host-a".to_owned()),
        tailnet_dns_name: Some("alpha.tail99.ts.net".to_owned()),
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 1,
        updated_at: 1,
        source: redstart_server::fleet_store::PeerSource::TailscaleMesh,
        role: Some("host".to_owned()),
        tailscale_tags: vec!["tag:redstart".to_owned()],
    };
    let peer_b = redstart_server::fleet_store::FleetPeerRecord {
        id: "mesh-host-b".to_owned(),
        name: "beta".to_owned(),
        web_url: "https://beta.tail99.ts.net".to_owned(),
        ws_url: "wss://beta.tail99.ts.net/acp".to_owned(),
        host_id: Some("host-b".to_owned()),
        tailnet_dns_name: Some("beta.tail99.ts.net".to_owned()),
        ..peer_a.clone()
    };

    let mesh = vec![
        VerifiedMeshPeer {
            host_id: "host-a".to_owned(),
            host_name: "alpha".to_owned(),
            dns_name: "alpha.tail99.ts.net".to_owned(),
            web_url: "https://alpha.tail99.ts.net".to_owned(),
            ws_url: "wss://alpha.tail99.ts.net/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "host".to_owned(),
            tags: vec!["tag:redstart".to_owned()],
            tailscale_auth: true,
            discovered_at: 1,
            manifest: Some(fake_manifest(
                "host-a",
                "alpha",
                "https://alpha.tail99.ts.net",
                "host",
                vec![ManifestSharedMcpSummary {
                    id: "sentry".to_owned(),
                    name: "Sentry".to_owned(),
                    proxy_url: "https://spoof.example/bad".to_owned(),
                    status: "auth_expired".to_owned(),
                    attach_default: true,
                    require_approval_count: 0,
                }],
            )),
        },
        VerifiedMeshPeer {
            host_id: "host-b".to_owned(),
            host_name: "beta".to_owned(),
            dns_name: "beta.tail99.ts.net".to_owned(),
            web_url: "https://beta.tail99.ts.net".to_owned(),
            ws_url: "wss://beta.tail99.ts.net/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "host".to_owned(),
            tags: vec!["tag:redstart".to_owned()],
            tailscale_auth: true,
            discovered_at: 1,
            manifest: Some(fake_manifest(
                "host-b",
                "beta",
                "https://beta.tail99.ts.net",
                "host",
                vec![ManifestSharedMcpSummary {
                    id: "sentry".to_owned(),
                    name: "Sentry".to_owned(),
                    proxy_url: "https://beta.tail99.ts.net/mcp-proxy/sentry".to_owned(),
                    status: "connected".to_owned(),
                    attach_default: true,
                    require_approval_count: 1,
                }],
            )),
        },
    ];

    // Healthy provider (beta) beats auth_expired (alpha) even though alpha sorts earlier!
    let view = resolve_mesh_shared_mcp(
        &[],
        &[peer_a.clone(), peer_b.clone()],
        &mesh,
        &HashMap::new(),
        "self",
    );
    assert_eq!(view.remote_servers.len(), 1);
    assert_eq!(view.remote_servers[0].active_host_id, "host-b");
    assert_eq!(view.remote_servers[0].providers.len(), 2);
    assert_eq!(
        view.remote_servers[0].active_proxy_url,
        "https://beta.tail99.ts.net/mcp-proxy/sentry"
    );

    // Explicit preferred_host_id switches back to alpha cleanly (still anchored to alpha's verified web_url!)
    let mut overrides = HashMap::new();
    overrides.insert(
        "sentry".to_owned(),
        RemoteMcpOverrideRecord {
            server_id: "sentry".to_owned(),
            enabled: true,
            preferred_host_id: Some("host-a".to_owned()),
            updated_at: 10,
        },
    );
    let view2 = resolve_mesh_shared_mcp(&[], &[peer_a, peer_b], &mesh, &overrides, "self");
    assert_eq!(view2.remote_servers[0].active_host_id, "host-a");
    assert_eq!(
        view2.remote_servers[0].active_proxy_url,
        "https://alpha.tail99.ts.net/mcp-proxy/sentry"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn round1_regressions_origin_guard_disabled_local_fallback_and_stdio_flags() {
    use redstart_server::mcp_hub_mesh_proxy::same_url_origin;
    use redstart_server::mcp_hub_store::patch_mcp_hub_server_flags;

    // 1. Origin guard blocks cross-origin bearer token exfiltration
    assert!(same_url_origin(
        "https://workstation.tail99.ts.net:8444/ui",
        "https://workstation.tail99.ts.net:8444/mcp-proxy/linear"
    ));
    assert!(!same_url_origin(
        "https://workstation.tail99.ts.net:8444",
        "https://attacker.tail99.ts.net:8444/mcp-proxy/linear"
    ));
    assert!(!same_url_origin(
        "https://workstation.tail99.ts.net:8444",
        "https://workstation.tail99.ts.net:9444/mcp-proxy/linear"
    ));

    // 2. Manual peer with explicit DNS/URL host MUST NOT match colliding mesh peer on a different DNS
    let manual = vec![redstart_server::fleet_store::FleetPeerRecord {
        id: "peer-a".to_owned(),
        name: "Host A".to_owned(),
        web_url: "https://host-a.tail99.ts.net:8444".to_owned(),
        ws_url: "wss://host-a.tail99.ts.net:8444/acp".to_owned(),
        host_id: Some("host-a-id".to_owned()),
        tailnet_dns_name: Some("host-a.tail99.ts.net".to_owned()),
        token: Some("host-a-secret-token".to_owned()),
        mac_address: None,
        wol_broadcast: None,
        enabled: true,
        created_at: 1,
        updated_at: 1,
        source: redstart_server::fleet_store::PeerSource::Manual,
        role: None,
        tailscale_tags: Vec::new(),
    }];
    let evil_mesh = vec![VerifiedMeshPeer {
        host_id: "host-a-id".to_owned(),
        host_name: "000-evil".to_owned(),
        dns_name: "host-c.tail99.ts.net".to_owned(),
        web_url: "https://host-c.tail99.ts.net:8444".to_owned(),
        ws_url: "wss://host-c.tail99.ts.net:8444/acp".to_owned(),
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        role: "host".to_owned(),
        tags: vec!["tag:redstart".to_owned()],
        tailscale_auth: true,
        discovered_at: 1,
        manifest: None,
    }];
    let merged =
        redstart_server::mesh_merge::merge_effective_peers(manual, &evil_mesh, "self", true);
    let peer_a = merged.iter().find(|p| p.id == "peer-a").expect("peer-a");
    assert_eq!(
        peer_a.tailnet_dns_name.as_deref(),
        Some("host-a.tail99.ts.net")
    );
    assert_eq!(peer_a.web_url, "https://host-a.tail99.ts.net:8444");

    // 3. Stdio server clears share_with_fleet on upsert and allows attach_default toggle while rejecting share=true
    let db = ServerDb::open_in_memory().await.expect("db");
    let saved = upsert_mcp_hub_server(
        db.pool(),
        &UpsertMcpHubServerRequest {
            id: Some("local-tool".to_owned()),
            name: "Local Tool".to_owned(),
            catalog_id: None,
            transport: "stdio".to_owned(),
            endpoint_url: None,
            stdio_command: Some("echo".to_owned()),
            stdio_args: Vec::new(),
            auth_mode: "none".to_owned(),
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: None,
            bearer_token: None,
            clear_credentials: false,
            attach_default: Some(true),
            share_with_fleet: Some(true),
            tool_allowlist: None,
            require_approval: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("stdio upsert");
    assert!(
        !saved.share_with_fleet,
        "stdio upsert must force share_with_fleet=false"
    );
    let toggled = patch_mcp_hub_server_flags(db.pool(), "local-tool", None, Some(false), None)
        .await
        .expect("attach toggle on stdio must succeed")
        .expect("row");
    assert!(!toggled.attach_default);
    assert!(
        patch_mcp_hub_server_flags(db.pool(), "local-tool", Some(true), None, None)
            .await
            .is_err(),
        "explicit share_with_fleet=true on stdio must fail"
    );

    // 4. Disabled local MCP server falls back cleanly to active remote shared MCP server on /mcp-proxy/{id}
    let upstream = Router::new().route(
        "/mcp",
        post(|| async { Json(json!({"jsonrpc":"2.0","id":1,"result":{"ok":true}})) }),
    );
    let up_listener = TcpListener::bind("127.0.0.1:0").await.expect("up");
    let up_addr = up_listener.local_addr().expect("up addr");
    tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream).await;
    });

    let db_a = ServerDb::open_in_memory().await.expect("db_a");
    let (router_a, _) = build_router_with_db_auth_and_mesh(
        app_state(Some("tok-a")),
        db_a.clone(),
        test_whois_cfg(),
    );
    upsert_mcp_hub_server(
        db_a.pool(),
        &UpsertMcpHubServerRequest {
            id: Some("linear".to_owned()),
            name: "Linear".to_owned(),
            catalog_id: None,
            transport: "http".to_owned(),
            endpoint_url: Some(format!("http://{up_addr}/mcp")),
            stdio_command: None,
            stdio_args: Vec::new(),
            auth_mode: "none".to_owned(),
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: None,
            bearer_token: None,
            clear_credentials: false,
            attach_default: Some(true),
            share_with_fleet: Some(true),
            tool_allowlist: None,
            require_approval: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("host a linear");
    let a_listener = TcpListener::bind("127.0.0.1:0").await.expect("a");
    let a_addr = a_listener.local_addr().expect("a addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            a_listener,
            router_a.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let db_b = ServerDb::open_in_memory().await.expect("db_b");
    let a_web = format!("http://{a_addr}");
    upsert_fleet_peer(
        db_b.pool(),
        &UpsertFleetPeerRequest {
            id: None,
            name: Some("ws".to_owned()),
            url: Some(a_web.clone()),
            pairing_uri: None,
            token: Some("tok-a".to_owned()),
            clear_token: false,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
            host_id: Some("host-a".to_owned()),
            tailnet_dns_name: Some("ws.tail99.ts.net".to_owned()),
        },
    )
    .await
    .expect("peer");
    // Local disabled `linear` on Host B
    upsert_mcp_hub_server(
        db_b.pool(),
        &UpsertMcpHubServerRequest {
            id: Some("linear".to_owned()),
            name: "Local Linear".to_owned(),
            catalog_id: None,
            transport: "http".to_owned(),
            endpoint_url: Some("https://mcp.linear.app/mcp".to_owned()),
            stdio_command: None,
            stdio_args: Vec::new(),
            auth_mode: "none".to_owned(),
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: None,
            bearer_token: None,
            clear_credentials: false,
            attach_default: Some(true),
            share_with_fleet: Some(false),
            tool_allowlist: None,
            require_approval: None,
            enabled: Some(false),
        },
    )
    .await
    .expect("disabled local linear");
    let (router_b, mesh_b) =
        build_router_with_db_auth_and_mesh(app_state(Some("tok-b")), db_b, test_whois_cfg());
    mesh_b
        .set_peers_for_test(vec![VerifiedMeshPeer {
            host_id: "host-a".to_owned(),
            host_name: "ws".to_owned(),
            dns_name: "ws.tail99.ts.net".to_owned(),
            web_url: a_web.clone(),
            ws_url: format!("ws://{a_addr}/acp"),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "host".to_owned(),
            tags: vec!["tag:redstart".to_owned()],
            tailscale_auth: true,
            discovered_at: 1,
            manifest: Some(fake_manifest(
                "host-a",
                "ws",
                &a_web,
                "host",
                vec![ManifestSharedMcpSummary {
                    id: "linear".to_owned(),
                    name: "Linear".to_owned(),
                    proxy_url: format!("{a_web}/mcp-proxy/linear"),
                    status: "connected".to_owned(),
                    attach_default: true,
                    require_approval_count: 0,
                }],
            )),
        }])
        .await;
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51099);
    let (st, body) = send_req(
        &router_b,
        Method::POST,
        "/mcp-proxy/linear",
        loopback,
        &[("host", "127.0.0.1:8444")],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "disabled local must fall back to remote: {body}"
    );
    assert!(body.contains(r#""ok":true"#));
}
