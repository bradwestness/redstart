use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::host_identity::current_host_identity;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::run_dag_store::{NewDagChild, park_parent_for_children};
use redstart_server::run_store::create_agent_run;
use redstart_server::run_types::{DagJoinPolicy, NewAgentRun, RecoveryPolicy, RunIsolationMode};
use redstart_server::server::{AppState, build_router_with_db_and_auth};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleAclGrant, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use serde_json::{Value, json};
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
    let sessions_only_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 1, 10));
    let host_peer_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 1, 11));
    let peers = HashMap::from([
        (
            sessions_only_ip,
            TailscaleWhoIs {
                stable_id: "nSessOnly".to_owned(),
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
                stable_id: "nHost".to_owned(),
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

async fn setup_app() -> (axum::Router, ServerDb, IpAddr, IpAddr) {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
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
    let app = build_router_with_db_and_auth(state, db.clone(), ts_cfg);
    (app, db, sessions_only_ip, host_peer_ip)
}

async fn send_as(
    app: &axum::Router,
    ip: IpAddr,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    let mut req = if let Some(val) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        builder.body(Body::from(val.to_string())).expect("req")
    } else {
        builder.body(Body::empty()).expect("req")
    };
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(ip, 44444)));
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn agent_hub_enforces_fleet_read_and_fleet_exec_capabilities_and_single_hop() {
    let (app, _db, sessions_only_ip, host_peer_ip) = setup_app().await;

    // 1. SESSIONS-only principal can read local scope and fleet_hop=1 (no fan-out).
    let (st_local, _) = send_as(
        &app,
        sessions_only_ip,
        Method::GET,
        "/api/agent-hub?scope=local",
        None,
    )
    .await;
    assert_eq!(st_local, StatusCode::OK);

    let (st_hop, _) = send_as(
        &app,
        sessions_only_ip,
        Method::GET,
        "/api/agent-hub?scope=all&fleet_hop=1",
        None,
    )
    .await;
    assert_eq!(st_hop, StatusCode::OK);

    // 2. SESSIONS-only principal is rejected (403) on scope=all fleet fan-out (JSON & HTMX partial).
    let (st_all, body_all) = send_as(
        &app,
        sessions_only_ip,
        Method::GET,
        "/api/agent-hub?scope=all",
        None,
    )
    .await;
    assert_eq!(st_all, StatusCode::FORBIDDEN, "expected 403: {body_all}");

    let (st_partial_all, body_partial_all) = send_as(
        &app,
        sessions_only_ip,
        Method::GET,
        "/partials/agent-hub?scope=all",
        None,
    )
    .await;
    assert_eq!(
        st_partial_all,
        StatusCode::FORBIDDEN,
        "expected 403: {body_partial_all}"
    );

    // 3. SESSIONS-only principal is rejected (403) when forwarding POST actions to remote host_id.
    for (path, payload) in [
        (
            "/api/agent-hub/fork",
            json!({ "session_id": "s-1", "host_id": "peer-gpu" }),
        ),
        (
            "/api/agent-hub/steer",
            json!({ "session_id": "s-1", "text": "hi", "host_id": "peer-gpu" }),
        ),
        (
            "/api/agent-hub/cancel",
            json!({ "session_id": "s-1", "host_id": "peer-gpu" }),
        ),
        (
            "/api/agent-hub/run-action",
            json!({ "run_id": "run-1", "action": "wake-dag", "host_id": "peer-gpu" }),
        ),
    ] {
        let (st, body) = send_as(&app, sessions_only_ip, Method::POST, path, Some(payload)).await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "SESSIONS-only caller must get 403 on remote {path}, got {st}: {body}"
        );
    }

    // 4. Trusted host peer (has FLEET_READ + FLEET_EXEC) is allowed scope=all, and hit single-hop
    //    400 (not 403) when fleet_hop=1 is set on a remote forward.
    let (st_peer_all, _) = send_as(
        &app,
        host_peer_ip,
        Method::GET,
        "/api/agent-hub?scope=all",
        None,
    )
    .await;
    assert_eq!(st_peer_all, StatusCode::OK);

    let (st_peer_hop, body_peer_hop) = send_as(
        &app,
        host_peer_ip,
        Method::POST,
        "/api/agent-hub/cancel?fleet_hop=1",
        Some(json!({ "session_id": "s-1", "host_id": "peer-gpu" })),
    )
    .await;
    assert_eq!(
        st_peer_hop,
        StatusCode::BAD_REQUEST,
        "expected single-hop 400: {body_peer_hop}"
    );
    assert!(body_peer_hop.contains("hop limit"));
}

#[tokio::test]
async fn local_dag_child_with_host_name_is_classified_as_self_in_json_and_partial() {
    let (app, db, _sessions_only_ip, host_peer_ip) = setup_app().await;
    let self_id = current_host_identity();

    let parent = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-p".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: "/tmp".to_owned(),
            worktree_path: None,
            title: Some("Parent".to_owned()),
            prompt_text: "fanout".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("parent");
    let child = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-c".to_owned(),
            agent_id: "mock".to_owned(),
            cwd: "/tmp".to_owned(),
            worktree_path: None,
            title: Some("Local Child".to_owned()),
            prompt_text: "subtask".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "dag_child".to_owned(),
        },
    )
    .await
    .expect("child");
    park_parent_for_children(
        db.pool(),
        &parent.run_id,
        Some(1),
        DagJoinPolicy::All,
        None,
        None,
        &[NewDagChild {
            child_id: child.run_id.clone(),
            agent_id: "mock".to_owned(),
            role: Some("worker".to_owned()),
            // Mirrors run_dag.rs which stores current_host_identity().host_name
            host_id: Some(self_id.host_name.clone()),
            worktree_path: None,
            blackboard_key: None,
        }],
    )
    .await
    .expect("park");

    let (st, body) = send_as(
        &app,
        host_peer_ip,
        Method::GET,
        "/api/agent-hub?scope=local",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let snap: Value = serde_json::from_str(&body).expect("json");
    let child_node = snap["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["node_id"] == json!(format!("run:{}", child.run_id)))
        .expect("local child node");
    assert_eq!(child_node["host_id"], json!(self_id.host_id));
    assert_eq!(child_node["host_name"], json!(self_id.host_name));

    let (pst, html) = send_as(
        &app,
        host_peer_ip,
        Method::GET,
        "/partials/agent-hub?scope=local&session_id=sess-c",
        None,
    )
    .await;
    assert_eq!(pst, StatusCode::OK);
    assert!(
        html.contains("data-is-self=\"1\""),
        "local DagChild must render as self: {html}"
    );
    assert!(
        !html.contains("data-is-self=\"0\""),
        "local DagChild must not be misclassified as remote: {html}"
    );
}
