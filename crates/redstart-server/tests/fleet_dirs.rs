use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::auth::{CapabilitySet, required_capability_for_route};
use redstart_server::db::ServerDb;
use redstart_server::fleet_store::{UpsertFleetPeerRequest, upsert_fleet_peer};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::workspace::DirectoryListResponse;
use tokio::net::TcpListener;
use tower::ServiceExt;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn test_app_state(token: &str) -> AppState {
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
    AppState {
        registry,
        token: Some(Arc::new(token.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    }
}

async fn send_req(
    router: &axum::Router,
    method: Method,
    uri: &str,
    token: &str,
    extra_headers: &[(&str, &str)],
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder.body(Body::empty()).expect("request");
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 45100))));
    let resp = router.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("body");
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[test]
fn fleet_dirs_route_requires_fleet_read_and_workspace_capabilities() {
    let required = required_capability_for_route(&Method::GET, "/api/fleet/dirs");
    assert_eq!(
        required,
        Some(CapabilitySet::FLEET_READ.union(CapabilitySet::WORKSPACE))
    );
}

async fn seed_test_peers(db: &ServerDb, addr_b: SocketAddr) {
    upsert_fleet_peer(
        db.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-b".to_owned()),
            name: Some("gpu-box".to_owned()),
            pairing_uri: None,
            url: Some(format!("http://{addr_b}")),
            token: Some("peer-secret".to_owned()),
            clear_token: false,
            host_id: Some("host-b-id".to_owned()),
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert peer b");
    upsert_fleet_peer(
        db.pool(),
        &UpsertFleetPeerRequest {
            id: Some("peer-dead".to_owned()),
            name: Some("offline-box".to_owned()),
            pairing_uri: None,
            url: Some("http://127.0.0.1:1".to_owned()),
            token: None,
            clear_token: false,
            host_id: Some("host-dead-id".to_owned()),
            tailnet_dns_name: None,
            mac_address: None,
            wol_broadcast: None,
            enabled: Some(true),
        },
    )
    .await
    .expect("upsert dead peer");
}

#[tokio::test]
async fn fleet_dirs_and_partial_dirs_proxy_remote_peer_single_hop() {
    let tmp = unique_temp_dir("redstart-fleet-dirs");
    let remote_root = tmp.join("remote-root");
    let remote_repo = remote_root.join("alpha-app");
    let remote_sub = remote_root.join("notes");
    std::fs::create_dir_all(remote_repo.join(".git")).expect("create remote git repo");
    std::fs::create_dir_all(&remote_sub).expect("create remote sub");

    let db_b = ServerDb::open(&tmp.join("host-b.db"))
        .await
        .expect("open db b");
    let router_b = build_router_with_db(test_app_state("peer-secret"), db_b);
    let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let addr_b = listener_b.local_addr().expect("addr b");
    let server_b = tokio::spawn(async move {
        let _ = axum::serve(
            listener_b,
            router_b.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let db_a = ServerDb::open(&tmp.join("host-a.db"))
        .await
        .expect("open db a");
    seed_test_peers(&db_a, addr_b).await;

    let router_a = build_router_with_db(test_app_state("host-a-secret"), db_a);
    let root_q =
        redstart_server::web_partials::encode_query_component(&remote_root.display().to_string());

    // 1. JSON GET /api/fleet/dirs proxies to Peer B and returns git repo + subfolder.
    let (st, body) = send_req(
        &router_a,
        Method::GET,
        &format!("/api/fleet/dirs?host_id=host-b-id&path={root_q}"),
        "host-a-secret",
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body: {body}");
    let listing: DirectoryListResponse = serde_json::from_str(&body).expect("parse listing");
    assert!(listing.exists);
    assert!(
        listing
            .entries
            .iter()
            .any(|e| e.name == "alpha-app" && e.is_git_repo),
        "expected remote git repo entry, got {:?}",
        listing.entries
    );
    assert!(listing.entries.iter().any(|e| e.name == "notes"));

    // 2. HTMX GET /partials/dirs?host_id=host-b-id preserves host_id in row hx-get links and data-host-id.
    let (st, html) = send_req(
        &router_a,
        Method::GET,
        &format!("/partials/dirs?host_id=host-b-id&path={root_q}"),
        "host-a-secret",
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(html.contains(r#"data-host-id="host-b-id""#));
    assert!(html.contains("/partials/dirs?host_id=host-b-id&amp;path="));
    assert!(html.contains("alpha-app"));

    // 3. Single-hop guard rejects forwarded fleet requests.
    let (st, _) = send_req(
        &router_a,
        Method::GET,
        &format!("/api/fleet/dirs?host_id=host-b-id&path={root_q}"),
        "host-a-secret",
        &[("x-redstart-fleet-hop", "1")],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Unknown peer returns 404 on JSON endpoint.
    let (st, _) = send_req(
        &router_a,
        Method::GET,
        "/api/fleet/dirs?host_id=missing-host",
        "host-a-secret",
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 5. Unreachable peer returns 502 on JSON endpoint and graceful 200 error partial for HTMX.
    let (st, _) = send_req(
        &router_a,
        Method::GET,
        "/api/fleet/dirs?host_id=host-dead-id&path=~",
        "host-a-secret",
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);

    let (st, err_html) = send_req(
        &router_a,
        Method::GET,
        "/partials/dirs?host_id=host-dead-id&path=~",
        "host-a-secret",
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(err_html.contains(r#"data-host-id="host-dead-id""#));
    assert!(err_html.contains("Could not reach offline-box"));

    server_b.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}
