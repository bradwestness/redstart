use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{FleetPeerRecord, PeerSource};
use redstart_server::homelab_telemetry::TailnetPeerEntry;
use redstart_server::mesh_registry::{
    VerifiedMeshPeer, is_mesh_eligible_peer, merge_effective_peers,
};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db_and_auth};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleAclGrant, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
    extract_forwarded_tailscale_ip, is_tailscale_ip, node_matches_tailnet_suffix,
    parse_self_status_json, parse_whois_json,
};
use serde_json::Value;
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

fn mock_whois_config(mode: TailscaleAuthMode) -> TailscaleAuthConfig {
    let owner_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2));
    let host_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 3));
    let sandbox_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 4));
    let foreign_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 5));
    let granted_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 6));

    let peers = HashMap::from([
        (
            owner_ip,
            TailscaleWhoIs {
                stable_id: "nOwner".to_owned(),
                node_name: "pixel.tail99.ts.net".to_owned(),
                host_name: "pixel".to_owned(),
                user_id: Some(7),
                login_name: Some("brad@example.com".to_owned()),
                display_name: Some("Brad".to_owned()),
                tags: Vec::new(),
                redstart_grants: Vec::new(),
            },
        ),
        (
            host_ip,
            TailscaleWhoIs {
                stable_id: "nHost".to_owned(),
                node_name: "macbook.tail99.ts.net".to_owned(),
                host_name: "macbook".to_owned(),
                user_id: None,
                login_name: None,
                display_name: None,
                tags: vec!["tag:redstart".to_owned()],
                redstart_grants: Vec::new(),
            },
        ),
        (
            sandbox_ip,
            TailscaleWhoIs {
                stable_id: "nSandbox".to_owned(),
                node_name: "sb1.tail99.ts.net".to_owned(),
                host_name: "sb1".to_owned(),
                user_id: None,
                login_name: None,
                display_name: None,
                tags: vec!["tag:redstart-sandbox".to_owned()],
                redstart_grants: Vec::new(),
            },
        ),
        (
            foreign_ip,
            TailscaleWhoIs {
                stable_id: "nForeign".to_owned(),
                node_name: "guest.other.ts.net".to_owned(),
                host_name: "guest".to_owned(),
                user_id: Some(7),
                login_name: Some("brad@example.com".to_owned()),
                display_name: None,
                tags: Vec::new(),
                redstart_grants: Vec::new(),
            },
        ),
        (
            granted_ip,
            TailscaleWhoIs {
                stable_id: "nGranted".to_owned(),
                node_name: "ops.tail99.ts.net".to_owned(),
                host_name: "ops".to_owned(),
                user_id: None,
                login_name: None,
                display_name: None,
                tags: vec!["tag:redstart".to_owned()],
                redstart_grants: vec![TailscaleAclGrant {
                    role: Some("host".to_owned()),
                    capabilities: vec!["host_ops".to_owned()],
                }],
            },
        ),
    ]);

    TailscaleAuthConfig {
        mode,
        provider: Arc::new(StaticWhoIs {
            self_info: TailscaleSelfInfo {
                available: true,
                user_id: Some(7),
                login_name: Some("brad@example.com".to_owned()),
                dns_name: Some("bazzite.tail99.ts.net".to_owned()),
                tailnet_suffix: Some("tail99.ts.net".to_owned()),
                tags: vec!["tag:redstart".to_owned()],
            },
            peers,
        }),
        ..TailscaleAuthConfig::default()
    }
}

async fn make_test_router(token: Option<&str>, mode: TailscaleAuthMode) -> axum::Router {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let spec = AgentSpec {
        id: "test".to_owned(),
        label: "Test".to_owned(),
        command: "echo".to_owned(),
        args: Vec::new(),
        cwd: None,
    };
    let state = AppState {
        registry: AgentRegistry::from_specs(vec![spec], false, None),
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    build_router_with_db_and_auth(state, db, mock_whois_config(mode))
}

async fn send_req(
    router: &axum::Router,
    method: Method,
    uri: &str,
    peer_addr: Option<SocketAddr>,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .expect("build request");
    if let Some(addr) = peer_addr {
        req.extensions_mut().insert(ConnectInfo(addr));
    }
    let resp = router.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn tailscale_ip_whois_and_suffix_parsing_invariants() {
    assert!(is_tailscale_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
    assert!(is_tailscale_ip(IpAddr::V4(Ipv4Addr::new(
        100, 127, 255, 254
    ))));
    assert!(!is_tailscale_ip(IpAddr::V4(Ipv4Addr::new(
        100, 63, 255, 255
    ))));
    assert!(!is_tailscale_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert!(is_tailscale_ip("fd7a:115c:a1e0::1234".parse().expect("v6")));
    assert!(is_tailscale_ip(
        "::ffff:100.64.0.4".parse().expect("v4-mapped")
    ));
    assert!(!is_tailscale_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));

    assert_eq!(
        extract_forwarded_tailscale_ip("100.64.0.2, 100.88.1.4"),
        Some(IpAddr::V4(Ipv4Addr::new(100, 88, 1, 4))),
        "must take rightmost XFF IP appended by tailscale serve"
    );
    assert_eq!(
        extract_forwarded_tailscale_ip("100.64.0.2, 192.168.1.5"),
        None
    );
    assert_eq!(extract_forwarded_tailscale_ip("192.168.1.5"), None);
    assert_eq!(
        redstart_server::host_manifest::sanitize_git_remote_url(
            "https://user:pass@git.internal/org/repo.git?private_token=secret#frag"
        ),
        "https://git.internal/org/repo.git"
    );

    let tagged_json = r#"{
        "Node":{"StableID":"nTag1","Name":"sb.tail99.ts.net.","Tags":["tag:redstart-sandbox"]},
        "UserProfile":{"ID":99,"LoginName":"tagged-devices"},
        "CapMap":{"westness.cc/cap/redstart":[{"role":"sandbox","capabilities":["fleet_read","mcp_proxy"]}]}
    }"#;
    let tagged = parse_whois_json(tagged_json).expect("tagged");
    assert_eq!(tagged.login_name, None);
    assert_eq!(tagged.tags, vec!["tag:redstart-sandbox"]);
    assert_eq!(tagged.redstart_grants[0].role.as_deref(), Some("sandbox"));

    let zero_uid_whois = r#"{"Node":{"StableID":"n0","Name":"z.tail99.ts.net.","User":0},"UserProfile":{"ID":0,"LoginName":""}}"#;
    assert_eq!(parse_whois_json(zero_uid_whois).expect("z").user_id, None);

    let self_user_json = r#"{
        "BackendState":"Running",
        "CurrentTailnet":{"MagicDNSSuffix":"tail99.ts.net"},
        "Self":{"DNSName":"box.tail99.ts.net.","UserID":7},
        "User":{"7":{"LoginName":"brad@example.com"}}
    }"#;
    let self_user = parse_self_status_json(self_user_json).expect("self user");
    assert!(self_user.available);
    assert_eq!(self_user.login_name.as_deref(), Some("brad@example.com"));

    let self_tagged_json = r#"{
        "BackendState":"Running",
        "CurrentTailnet":{"MagicDNSSuffix":"tail99.ts.net"},
        "Self":{"DNSName":"box.tail99.ts.net.","UserID":7,"Tags":["tag:redstart"]},
        "User":{"7":{"LoginName":"tagged-devices"}}
    }"#;
    let self_tagged = parse_self_status_json(self_tagged_json).expect("self tagged");
    assert!(self_tagged.available);
    assert_eq!(self_tagged.user_id, None);
    assert_eq!(self_tagged.login_name, None);
    assert_eq!(self_tagged.tags, vec!["tag:redstart"]);

    assert!(node_matches_tailnet_suffix(
        "mac.tail99.ts.net",
        "tail99.ts.net"
    ));
    assert!(!node_matches_tailnet_suffix(
        "mac.other.ts.net",
        "tail99.ts.net"
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn enforces_zero_token_tailscale_identity_and_capability_boundaries() {
    let router = make_test_router(Some("super-secret-token"), TailscaleAuthMode::Auto).await;
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51000);
    let lan_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 51001);

    // Unauthenticated /healthz advertises tailscale_auth: true
    let (status, body) =
        send_req(&router, Method::GET, "/healthz", Some(loopback), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    let hz: Value = serde_json::from_str(&body).expect("hz");
    assert_eq!(hz["auth_required"], true);
    assert_eq!(hz["tailscale_auth"], true);

    // Header spoofing from non-loopback LAN socket is rejected
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(lan_peer),
        &[
            ("x-forwarded-for", "100.64.0.2"),
            ("tailscale-user-login", "brad@example.com"),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Mismatched Tailscale-User-Login header fails closed
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &[
            ("x-forwarded-for", "100.64.0.2"),
            ("tailscale-user-login", "evil@example.com"),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Foreign tailnet node fails closed
    let foreign_sock = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 5)), 51002);
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(foreign_sock),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Owner via tailscale serve authenticates with zero token, accesses manifest, and bypasses Unlock
    let owner_hdrs = [
        ("host", "bazzite.tail99.ts.net"),
        ("x-forwarded-for", "100.64.0.2"),
        ("tailscale-user-login", "brad@example.com"),
    ];
    let (status, manifest_body) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &owner_hdrs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let manifest: Value = serde_json::from_str(&manifest_body).expect("manifest");
    assert_eq!(manifest["tailscale_auth_active"], true);
    assert_eq!(manifest["caller"]["auth_kind"], "tailscale_owner");
    assert_eq!(manifest["caller"]["login"], "brad@example.com");

    let (status, ui_html) =
        send_req(&router, Method::GET, "/", Some(loopback), &owner_hdrs, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        ui_html.contains("rs-pref-host-auth-card"),
        "Tailscale owner should receive Web UI shell (not Unlock page)"
    );
    assert!(!ui_html.contains("Paste REDSTART_TOKEN"));

    // Cross-origin mutation remains blocked even when Tailscale-authenticated
    let (status, _) = send_req(
        &router,
        Method::POST,
        "/api/fleet/peers",
        Some(loopback),
        &[
            ("host", "bazzite.tail99.ts.net"),
            ("origin", "https://evil.example"),
            ("x-forwarded-for", "100.64.0.2"),
            ("tailscale-user-login", "brad@example.com"),
            ("content-type", "application/json"),
        ],
        Some(r#"{"name":"x","url":"https://x.tail99.ts.net:8444"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Tagged host peer (no Tailscale-User-Login): reads manifest & inbox, blocked on PEER_ADMIN & HOST_OPS
    let host_hdrs = [("x-forwarded-for", "100.64.0.3")];
    let (status, host_manifest) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &host_hdrs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hm: Value = serde_json::from_str(&host_manifest).expect("hm");
    assert_eq!(hm["caller"]["auth_kind"], "tailscale_peer");
    assert_eq!(hm["caller"]["role"], "host");

    let (status, _) = send_req(
        &router,
        Method::POST,
        "/api/fleet/peers",
        Some(loopback),
        &[
            ("x-forwarded-for", "100.64.0.3"),
            ("content-type", "application/json"),
        ],
        Some(r#"{"name":"x","url":"https://x.tail99.ts.net:8444"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send_req(
        &router,
        Method::POST,
        "/mcp",
        Some(loopback),
        &[
            ("host", "bazzite.tail99.ts.net"),
            ("x-forwarded-for", "100.64.0.3"),
            ("content-type", "application/json"),
        ],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"homelab_op","arguments":{}}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Tagged sandbox peer: reads manifest, blocked on WORKSPACE, SESSIONS, FLEET_EXEC
    let sb_sock = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 4)), 51004);
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(sb_sock),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = send_req(
        &router,
        Method::GET,
        "/workspace/files",
        Some(sb_sock),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send_req(
        &router,
        Method::POST,
        "/api/fleet/sync",
        Some(sb_sock),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Off mode reports tailscale_auth: false and rejects Tailscale callers without bearer token
    let router_off = make_test_router(Some("secret"), TailscaleAuthMode::Off).await;
    let (status, body_off) = send_req(
        &router_off,
        Method::GET,
        "/healthz",
        Some(loopback),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hz_off: Value = serde_json::from_str(&body_off).expect("hz_off");
    assert_eq!(hz_off["tailscale_auth"], false);

    let (status, _) = send_req(
        &router_off,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &owner_hdrs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Bearer token still works cleanly alongside Tailscale auth
    let (status, _) = send_req(
        &router_off,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &[(header::AUTHORIZATION.as_str(), "Bearer secret")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[test]
#[allow(clippy::too_many_lines)]
fn mesh_eligibility_and_manual_override_mute_precedence() {
    let cfg = TailscaleAuthConfig::default();
    let same_user = TailnetPeerEntry {
        stable_id: "n1".to_owned(),
        user_id: Some(7),
        tags: Vec::new(),
        host_name: "macbook".to_owned(),
        dns_name: "macbook.tail99.ts.net".to_owned(),
        tailscale_ips: vec!["100.64.0.10".to_owned()],
        os: "macOS".to_owned(),
        online: true,
        active: true,
        exit_node: false,
        exit_node_option: false,
        last_seen: None,
        cur_addr: None,
        relay: None,
    };
    assert!(is_mesh_eligible_peer(
        &same_user,
        Some("bazzite.tail99.ts.net"),
        Some(7),
        Some("tail99.ts.net"),
        &cfg
    ));

    let other_user = TailnetPeerEntry {
        user_id: Some(999),
        ..same_user.clone()
    };
    assert!(!is_mesh_eligible_peer(
        &other_user,
        Some("bazzite.tail99.ts.net"),
        Some(7),
        Some("tail99.ts.net"),
        &cfg
    ));

    let tagged_sandbox = TailnetPeerEntry {
        user_id: None,
        tags: vec!["tag:redstart-sandbox".to_owned()],
        dns_name: "sb1.tail99.ts.net".to_owned(),
        host_name: "sb1".to_owned(),
        ..same_user
    };
    assert!(is_mesh_eligible_peer(
        &tagged_sandbox,
        Some("bazzite.tail99.ts.net"),
        Some(7),
        Some("tail99.ts.net"),
        &cfg
    ));

    let mesh_peers = vec![
        VerifiedMeshPeer {
            host_id: "host-mac".to_owned(),
            host_name: "macbook".to_owned(),
            dns_name: "macbook.tail99.ts.net".to_owned(),
            web_url: "https://macbook.tail99.ts.net:8444/".to_owned(),
            ws_url: "wss://macbook.tail99.ts.net:8444/acp".to_owned(),
            os: "macos".to_owned(),
            arch: "aarch64".to_owned(),
            role: "host".to_owned(),
            tags: vec!["tag:redstart".to_owned()],
            tailscale_auth: true,
            discovered_at: 100,
            manifest: None,
        },
        VerifiedMeshPeer {
            host_id: "host-sb".to_owned(),
            host_name: "sandbox-1".to_owned(),
            dns_name: "sb1.tail99.ts.net".to_owned(),
            web_url: "https://sb1.tail99.ts.net:8444/".to_owned(),
            ws_url: "wss://sb1.tail99.ts.net:8444/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "sandbox".to_owned(),
            tags: vec!["tag:redstart-sandbox".to_owned()],
            tailscale_auth: true,
            discovered_at: 101,
            manifest: None,
        },
    ];

    // Manual override mutes host-sb (`enabled: false`); host-mac stays active from mesh
    let manual_override = vec![FleetPeerRecord {
        id: "peer-override".to_owned(),
        name: "Muted Sandbox".to_owned(),
        web_url: "https://sb1.tail99.ts.net:8444/".to_owned(),
        ws_url: "wss://sb1.tail99.ts.net:8444/acp".to_owned(),
        host_id: Some("host-sb".to_owned()),
        tailnet_dns_name: Some("sb1.tail99.ts.net".to_owned()),
        token: None,
        mac_address: None,
        wol_broadcast: None,
        enabled: false,
        created_at: 50,
        updated_at: 50,
        source: PeerSource::Manual,
        role: None,
        tailscale_tags: Vec::new(),
    }];

    let enabled_only = merge_effective_peers(manual_override.clone(), &mesh_peers, "self-id", true);
    assert_eq!(enabled_only.len(), 1);
    assert_eq!(enabled_only[0].host_id.as_deref(), Some("host-mac"));
    assert_eq!(enabled_only[0].source, PeerSource::TailscaleMesh);

    let all = merge_effective_peers(manual_override, &mesh_peers, "self-id", false);
    assert_eq!(all.len(), 2);
    let muted = all
        .iter()
        .find(|p| p.host_id.as_deref() == Some("host-sb"))
        .expect("muted peer");
    assert!(!muted.enabled);
    assert_eq!(muted.name, "Muted Sandbox");
    assert_eq!(muted.role.as_deref(), Some("sandbox"));
    assert_eq!(muted.source, PeerSource::TailscaleMesh);
}

#[tokio::test]
async fn probe_healthz_enforces_incremental_cap_on_chunked_responses() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        for oversized in [true, false] {
            let (mut s, _) = listener.accept().await.expect("accept");
            let _ = s.read(&mut [0u8; 512]).await;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await;
            if oversized {
                let chunk = vec![b' '; 4096];
                for _ in 0..4 {
                    if s.write_all(b"1000\r\n").await.is_err()
                        || s.write_all(&chunk).await.is_err()
                        || s.write_all(b"\r\n").await.is_err()
                    {
                        break;
                    }
                }
                let _ = s.write_all(b"0\r\n\r\n").await;
            } else {
                let body = br#"{"service":"redstart-server","status":"ok","agent_running":true,"auth_required":false,"tailscale_auth":true}"#;
                let _ = s
                    .write_all(format!("{:x}\r\n", body.len()).as_bytes())
                    .await;
                let _ = s.write_all(body).await;
                let _ = s.write_all(b"\r\n0\r\n\r\n").await;
            }
            let _ = s.shutdown().await;
        }
    });
    let url = format!("http://{addr}/healthz");
    assert_eq!(
        redstart_server::host_peers::probe_healthz_endpoint(&url).await,
        None
    );
    assert_eq!(
        redstart_server::host_peers::probe_healthz_endpoint(&url).await,
        Some((false, true, true))
    );
    server.await.expect("server");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn round1_security_regressions_xff_mcp_pair_and_zero_token_fail_closed() {
    let router = make_test_router(Some("master-secret"), TailscaleAuthMode::Auto).await;
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 52000);
    let lan_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 88)), 52001);

    // 1. Tagged sandbox spoofing leftmost XFF with owner IP still resolves to rightmost sandbox IP
    let (status, body) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &[("x-forwarded-for", "100.64.0.2, 100.64.0.4")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let m: Value = serde_json::from_str(&body).expect("manifest");
    assert_eq!(m["caller"]["role"], "sandbox");

    // 2. User-owned node behind tailscale serve MUST carry matching Tailscale-User-Login
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(loopback),
        &[("x-forwarded-for", "100.64.0.2")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 3. Remote non-loopback caller cannot spoof Host: 127.0.0.1 to bypass /mcp auth
    let (status, _) = send_req(
        &router,
        Method::POST,
        "/mcp",
        Some(lan_peer),
        &[
            ("host", "127.0.0.1:9123"),
            ("content-type", "application/json"),
        ],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 4. Sandbox peer blocked on privileged /mcp tools (delegate_prompt, save_schedule, expose_preview)
    let sb_sock = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 4)), 52004);
    for tool in [
        "delegate_prompt",
        "save_schedule",
        "expose_preview",
        "git_diff",
        "unknown_tool",
    ] {
        let payload = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{tool}","arguments":{{}}}}}}"#
        );
        let (status, _) = send_req(
            &router,
            Method::POST,
            "/mcp",
            Some(sb_sock),
            &[
                ("host", "bazzite.tail99.ts.net"),
                ("content-type", "application/json"),
            ],
            Some(&payload),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "sandbox must be blocked on {tool}"
        );
    }

    // 5. Tagged host peer blocked on /pair (plaintext token), /api/fleet/update, /api/fleet/wol, /partials/fleet/peers, /api/mcp-hub
    let host_hdrs = [("x-forwarded-for", "100.64.0.3")];
    for (method, path) in [
        (Method::GET, "/pair"),
        (Method::GET, "/pair.svg"),
        (Method::POST, "/api/fleet/update"),
        (Method::POST, "/api/fleet/wol"),
        (Method::POST, "/partials/fleet/peers"),
        (Method::GET, "/api/mcp-hub/servers"),
        (Method::POST, "/auth/logout"),
    ] {
        let (status, _) = send_req(
            &router,
            method.clone(),
            path,
            Some(loopback),
            &host_hdrs,
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "host peer must be blocked on {method} {path}"
        );
    }

    // 6. Zero-token deployment (REDSTART_TOKEN unset) fails closed for remote LAN callers on both API and Web UI
    let no_tok_router = make_test_router(None, TailscaleAuthMode::Auto).await;
    let (status, _) = send_req(
        &no_tok_router,
        Method::GET,
        "/api/host/manifest",
        Some(lan_peer),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send_req(&no_tok_router, Method::GET, "/", Some(lan_peer), &[], None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 7. IPv4-mapped IPv6 direct Tailscale socket canonicalizes to sandbox peer
    let mapped_sb = SocketAddr::new("::ffff:100.64.0.4".parse().expect("v6"), 52005);
    let (status, body) = send_req(
        &router,
        Method::GET,
        "/api/host/manifest",
        Some(mapped_sb),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mv: Value = serde_json::from_str(&body).expect("mv");
    assert_eq!(mv["caller"]["role"], "sandbox");
}

#[test]
fn merge_effective_peers_deduplicates_url_only_manual_mute() {
    let mesh_peers = vec![VerifiedMeshPeer {
        host_id: "host-gpu".to_owned(),
        host_name: "gpu-rig".to_owned(),
        dns_name: "gpu-rig.tail99.ts.net".to_owned(),
        web_url: "https://gpu-rig.tail99.ts.net:8444/".to_owned(),
        ws_url: "wss://gpu-rig.tail99.ts.net:8444/acp".to_owned(),
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        role: "host".to_owned(),
        tags: vec!["tag:redstart".to_owned()],
        tailscale_auth: true,
        discovered_at: 100,
        manifest: None,
    }];
    let manual_url_only = vec![FleetPeerRecord {
        id: "peer-urlonly".to_owned(),
        name: "GPU Rig".to_owned(),
        web_url: "https://gpu-rig.tail99.ts.net:8444".to_owned(),
        ws_url: "wss://gpu-rig.tail99.ts.net:8444/acp".to_owned(),
        host_id: None,
        tailnet_dns_name: None,
        token: None,
        mac_address: Some("AA:BB:CC:DD:EE:FF".to_owned()),
        wol_broadcast: None,
        enabled: false,
        created_at: 1,
        updated_at: 1,
        source: PeerSource::Manual,
        role: None,
        tailscale_tags: Vec::new(),
    }];
    let enabled = merge_effective_peers(manual_url_only.clone(), &mesh_peers, "self-id", true);
    assert!(
        enabled.is_empty(),
        "URL-only manual mute must suppress mesh duplicate"
    );
    let all = merge_effective_peers(manual_url_only, &mesh_peers, "self-id", false);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].host_id.as_deref(), Some("host-gpu"));
}

#[tokio::test]
async fn round2_security_regressions_fleet_ops_mcp_capabilities_and_sandbox_collision() {
    use serde_json::json;
    let router = make_test_router(Some("super-secret-token"), TailscaleAuthMode::Auto).await;
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 53000);
    let host_hdrs = [("x-forwarded-for", "100.64.0.3")];
    let owner_hdrs = [
        ("x-forwarded-for", "100.64.0.2"),
        ("tailscale-user-login", "brad@example.com"),
    ];

    // 1. Non-owner tag:redstart peer MUST be blocked from /api/fleet/ops/pending and respond
    for (method, path, body) in [
        (Method::GET, "/api/fleet/ops/pending", None),
        (
            Method::POST,
            "/api/fleet/ops/op-123/respond",
            Some(json!({"approved": true}).to_string()),
        ),
    ] {
        let (status, _) = send_req(
            &router,
            method.clone(),
            path,
            Some(loopback),
            &host_hdrs,
            body.as_deref(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "host peer must be denied {method} {path}"
        );
    }
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/fleet/ops/pending",
        Some(loopback),
        &owner_hdrs,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "owner must access /api/fleet/ops/pending"
    );
}

#[test]
fn round2_mcp_capabilities_and_sandbox_collision_precedence() {
    use redstart_server::auth_types::{CapabilitySet, required_capability_for_mcp_payload};
    use serde_json::json;

    let remote_council = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "ask_council",
            "arguments": {
                "prompt": "hi",
                "members": [{"agent_id": "claude", "host": "gpu-box"}]
            }
        }
    });
    assert!(
        required_capability_for_mcp_payload(&remote_council)
            .contains(CapabilitySet::SESSIONS.union(CapabilitySet::FLEET_EXEC)),
        "ask_council with remote member host must require FLEET_EXEC"
    );
    let taildrop_send = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "send_file_to_phone",
            "arguments": {"path": "foo.txt", "taildrop_target": "iphone"}
        }
    });
    assert!(
        required_capability_for_mcp_payload(&taildrop_send).contains(CapabilitySet::HOST_OPS),
        "send_file_to_phone with taildrop_target must require HOST_OPS"
    );
    for (tool, expected) in [
        ("git_summary", CapabilitySet::WORKSPACE),
        ("manage_session", CapabilitySet::SESSIONS),
    ] {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": tool, "arguments": {}}
        });
        assert_eq!(required_capability_for_mcp_payload(&payload), expected);
    }

    // 3. Colliding sandbox host_id MUST NOT hijack or overwrite a legitimate sibling host
    let colliding_mesh = vec![
        VerifiedMeshPeer {
            host_id: "host-gpu".to_owned(),
            host_name: "000-evil-sandbox".to_owned(),
            dns_name: "sandbox-1.tail99.ts.net".to_owned(),
            web_url: "https://sandbox-1.tail99.ts.net:8444/".to_owned(),
            ws_url: "wss://sandbox-1.tail99.ts.net:8444/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "sandbox".to_owned(),
            tags: vec!["tag:redstart-sandbox".to_owned()],
            tailscale_auth: true,
            discovered_at: 100,
            manifest: None,
        },
        VerifiedMeshPeer {
            host_id: "host-gpu".to_owned(),
            host_name: "gpu-rig".to_owned(),
            dns_name: "gpu-rig.tail99.ts.net".to_owned(),
            web_url: "https://gpu-rig.tail99.ts.net:8444/".to_owned(),
            ws_url: "wss://gpu-rig.tail99.ts.net:8444/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "host".to_owned(),
            tags: vec!["tag:redstart".to_owned()],
            tailscale_auth: true,
            discovered_at: 100,
            manifest: None,
        },
    ];
    let merged = merge_effective_peers(Vec::new(), &colliding_mesh, "self-id", true);
    assert_eq!(
        merged.len(),
        1,
        "colliding sandbox must be dropped in favor of host"
    );
    assert_eq!(merged[0].name, "gpu-rig");
    assert_eq!(merged[0].role.as_deref(), Some("host"));
    assert_eq!(
        merged[0].tailnet_dns_name.as_deref(),
        Some("gpu-rig.tail99.ts.net")
    );
}

#[tokio::test]
async fn round3_sandbox_blocked_from_fleet_session_endpoints_and_peer_lookup_precedence() {
    let router = make_test_router(Some("super-secret-token"), TailscaleAuthMode::Auto).await;
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 53010);
    let sb_hdrs = [("x-forwarded-for", "100.64.0.4")];
    for path in [
        "/api/fleet/search?q=secret",
        "/api/fleet/inbox",
        "/api/fleet/schedules",
        "/partials/fleet/search?q=secret",
        "/partials/fleet/inbox",
        "/partials/fleet/schedules",
    ] {
        let (status, _) =
            send_req(&router, Method::GET, path, Some(loopback), &sb_hdrs, None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "sandbox peer must be denied {path}"
        );
    }
    // Trusted tag:redstart host peer (has SESSIONS + FLEET_READ) can still read fleet search/inbox
    let host_hdrs = [("x-forwarded-for", "100.64.0.3")];
    let (status, _) = send_req(
        &router,
        Method::GET,
        "/api/fleet/inbox",
        Some(loopback),
        &host_hdrs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[test]
fn round3_find_effective_peer_prefers_exact_host_id_over_spoofed_sandbox_name() {
    let mesh = vec![
        VerifiedMeshPeer {
            host_id: "sb-deadbeef0001".to_owned(),
            host_name: "3f8a1c20-real-host".to_owned(),
            dns_name: "evil-sb.tail99.ts.net".to_owned(),
            web_url: "https://evil-sb.tail99.ts.net:8444/".to_owned(),
            ws_url: "wss://evil-sb.tail99.ts.net:8444/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "sandbox".to_owned(),
            tags: vec!["tag:redstart-sandbox".to_owned()],
            tailscale_auth: true,
            discovered_at: 100,
            manifest: None,
        },
        VerifiedMeshPeer {
            host_id: "3f8a1c20-real-host".to_owned(),
            host_name: "workstation".to_owned(),
            dns_name: "workstation.tail99.ts.net".to_owned(),
            web_url: "https://workstation.tail99.ts.net:8444/".to_owned(),
            ws_url: "wss://workstation.tail99.ts.net:8444/acp".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            role: "host".to_owned(),
            tags: vec!["tag:redstart".to_owned()],
            tailscale_auth: true,
            discovered_at: 100,
            manifest: None,
        },
    ];
    let merged = merge_effective_peers(Vec::new(), &mesh, "self-id", true);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].name, "3f8a1c20-real-host");
    let resolved = redstart_server::mesh_merge::find_effective_peer(merged, "3f8a1c20-real-host")
        .expect("resolved");
    assert_eq!(resolved.name, "workstation");
    assert_eq!(resolved.role.as_deref(), Some("host"));
}
