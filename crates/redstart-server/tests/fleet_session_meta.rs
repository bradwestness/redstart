//! Integration tests for single-hop remote session metadata updates (`POST /api/fleet/sessions/meta`).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::db_types::SessionMeta;
use redstart_server::fleet_sessions::FleetSessionsResponse;
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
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

async fn send_req(
    router: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    peer_addr: SocketAddr,
    body: Option<&str>,
) -> (StatusCode, String) {
    let mut b = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let payload = if let Some(text) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        Body::from(text.to_owned())
    } else {
        Body::empty()
    };
    let mut req = b.body(payload).expect("request");
    req.extensions_mut().insert(ConnectInfo(peer_addr));
    let resp = router.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn idle_registry(agent_id: &str) -> AgentRegistry {
    AgentRegistry::from_specs(
        vec![AgentSpec {
            id: agent_id.to_owned(),
            label: agent_id.to_owned(),
            command: "true".to_owned(),
            args: vec![],
            cwd: None,
        }],
        false,
        None,
    )
}

async fn setup_two_host_routers() -> (Router, ServerDb) {
    let db_b = ServerDb::open_in_memory().await.expect("db_b");
    db_b.upsert_meta(
        "remote-sess-1",
        Some(false),
        Some(false),
        Some("CREDIT: Merge PR #88 and refactor RedstartViewModel"),
        Some("/repo/redstart"),
    )
    .await
    .expect("seed host b");

    let (router_b, _) = build_router_with_db_auth_and_mesh(
        AppState {
            registry: idle_registry("omp"),
            token: Some(Arc::new("host-b-tok".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db_b.clone(),
        TailscaleAuthConfig::default(),
    );
    let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let addr_b = listener_b.local_addr().expect("addr b");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener_b,
            router_b.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let db_a = ServerDb::open_in_memory().await.expect("db_a");
    let peer_url = format!("http://127.0.0.1:{}", addr_b.port());
    upsert_fleet_peer(
        db_a.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-b".to_owned()),
            name: Some("ML-J1QVPM2FW9".to_owned()),
            url: Some(peer_url),
            pairing_uri: None,
            token: Some("host-b-tok".to_owned()),
            clear_token: false,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
            host_id: Some("host-b-id".to_owned()),
            tailnet_dns_name: Some("win.tail99.ts.net".to_owned()),
        },
    )
    .await
    .expect("register peer-b");

    let mut whois = StaticWhoIs {
        self_info: TailscaleSelfInfo {
            available: true,
            dns_name: Some("bazzite.tail99.ts.net".to_owned()),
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
    let ts_cfg = TailscaleAuthConfig {
        mode: TailscaleAuthMode::Auto,
        provider: Arc::new(whois),
        ..TailscaleAuthConfig::default()
    };
    let (router_a, _) = build_router_with_db_auth_and_mesh(
        AppState {
            registry: idle_registry("agy"),
            token: Some(Arc::new("host-a-tok".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db_a,
        ts_cfg,
    );
    (router_a, db_b)
}

#[tokio::test]
async fn fleet_session_meta_proxies_single_hop_and_enforces_caps_and_validation() {
    let (router_a, db_b) = setup_two_host_routers().await;

    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51000);
    let auth_hdr = [("authorization", "Bearer host-a-tok")];

    // 1. Pin remote session on peer-b via Host A.
    let (st, body) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/sessions/meta",
        &auth_hdr,
        loopback,
        Some(
            &json!({"host_id": "peer-b", "session_id": "remote-sess-1", "pinned": true})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let updated: SessionMeta = serde_json::from_str(&body).expect("session meta");
    assert_eq!(updated.session_id, "remote-sess-1");
    assert!(updated.pinned);
    assert!(!updated.archived);

    // Verify Host B's DB and Host A's /api/fleet/sessions reflect pinned=true.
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
    let fleet: FleetSessionsResponse = serde_json::from_str(&body).expect("fleet");
    let remote = fleet
        .sessions
        .iter()
        .find(|s| s.session_id == "remote-sess-1")
        .expect("remote session visible");
    assert!(remote.pinned);

    // 2. Archive remote session on peer-b via Host A -> omitted from default /api/fleet/sessions.
    let (st, body) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/sessions/meta",
        &auth_hdr,
        loopback,
        Some(
            &json!({"host_id": "peer-b", "session_id": "remote-sess-1", "archived": true})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let archived: SessionMeta = serde_json::from_str(&body).expect("archived meta");
    assert!(archived.archived);

    let stored_b = db_b
        .list_meta()
        .await
        .expect("list b")
        .into_iter()
        .find(|m| m.session_id == "remote-sess-1")
        .expect("stored on b");
    assert!(stored_b.pinned);
    assert!(stored_b.archived);
}

#[tokio::test]
async fn fleet_session_meta_rejects_multi_hop_sandbox_and_invalid_payloads() {
    let (router_a, _) = setup_two_host_routers().await;
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51001);
    let auth_hdr = [("authorization", "Bearer host-a-tok")];

    // 1. Single-hop guard rejects inbound X-Redstart-Fleet-Hop: 1.
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/sessions/meta",
        &[
            ("authorization", "Bearer host-a-tok"),
            ("x-redstart-fleet-hop", "1"),
        ],
        loopback,
        Some(
            &json!({"host_id": "peer-b", "session_id": "remote-sess-1", "pinned": false})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Sandbox caller is forbidden.
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/sessions/meta",
        &[("x-forwarded-for", "100.64.0.55")],
        loopback,
        Some(
            &json!({"host_id": "peer-b", "session_id": "remote-sess-1", "pinned": false})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 5. Validation rejects empty session_id or no metadata fields.
    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/sessions/meta",
        &auth_hdr,
        loopback,
        Some(&json!({"host_id": "peer-b", "session_id": "   ", "pinned": true}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _) = send_req(
        &router_a,
        Method::POST,
        "/api/fleet/sessions/meta",
        &auth_hdr,
        loopback,
        Some(&json!({"host_id": "peer-b", "session_id": "remote-sess-1"}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}
