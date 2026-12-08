use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static HUB_CACHE_TEST_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use axum::{Form, Router};
use redstart_server::db::ServerDb;
use redstart_server::mcp_hub_catalog::detect_local_mcp_overlaps_in;
use redstart_server::mcp_hub_oauth::pkce_s256_challenge;
use redstart_server::mcp_hub_store::{
    clear_hub_attach_cache, list_mcp_hub_servers, snapshot_injectable_hub_servers,
};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct PauseGate {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl PauseGate {
    fn new() -> Self {
        Self::default()
    }

    async fn pause(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }

    async fn wait_entered(&self) {
        tokio::time::timeout(Duration::from_secs(5), self.entered.notified())
            .await
            .expect("timed out waiting for mock handler entry");
    }

    fn release(&self) {
        self.release.notify_one();
    }
}

#[derive(Clone, Default)]
struct MockOAuthState {
    base_url: String,
    expected_challenge: Arc<Mutex<Option<String>>>,
    valid_token: Arc<Mutex<String>>,
    expected_refresh_token: Arc<Mutex<String>>,
    fail_refresh: Arc<AtomicBool>,
    refresh_calls: Arc<AtomicUsize>,
    mcp_calls: Arc<AtomicUsize>,
    unauth_barrier: Arc<Mutex<Option<Arc<tokio::sync::Barrier>>>>,
    discovery_gate: Arc<Mutex<Option<PauseGate>>>,
    auth_code_gate: Arc<Mutex<Option<PauseGate>>>,
    refresh_gate: Arc<Mutex<Option<PauseGate>>>,
    mcp_pause_on_token: Arc<Mutex<Option<(String, PauseGate)>>>,
}

fn http_client() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .expect("client")
}

async fn mock_token_handler(
    State(st): State<MockOAuthState>,
    Form(form): Form<HashMap<String, String>>,
) -> impl IntoResponse {
    let grant = form.get("grant_type").map_or("", String::as_str);
    if grant == "authorization_code" {
        let gate = st.auth_code_gate.lock().expect("lock").take();
        if let Some(g) = gate {
            g.pause().await;
        }
        let verifier = form.get("code_verifier").map_or("", String::as_str);
        let expected = st.expected_challenge.lock().expect("lock").clone();
        if expected.as_deref() != Some(pkce_s256_challenge(verifier).as_str()) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_grant", "error_description": "PKCE mismatch"})),
            )
                .into_response();
        }
        let tok = st.valid_token.lock().expect("lock").clone();
        let rt = st.expected_refresh_token.lock().expect("lock").clone();
        return Json(json!({
            "access_token": tok,
            "refresh_token": rt,
            "token_type": "Bearer",
            "expires_in": 3600
        }))
        .into_response();
    }
    if grant == "refresh_token" {
        let gate = st.refresh_gate.lock().expect("lock").take();
        if let Some(g) = gate {
            g.pause().await;
        }
        if st.fail_refresh.load(Ordering::SeqCst) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_grant", "error_description": "refresh revoked"})),
            )
                .into_response();
        }
        let provided = form.get("refresh_token").map_or("", String::as_str);
        let expected_rt = st.expected_refresh_token.lock().expect("lock").clone();
        if provided != expected_rt {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_grant", "error_description": "refresh token already used"})),
            )
                .into_response();
        }
        let n = st.refresh_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let new_tok = format!("tok-refreshed-{}", n + 1);
        let new_rt = format!("rtok-{}", n + 1);
        (*st.valid_token.lock().expect("lock")).clone_from(&new_tok);
        (*st.expected_refresh_token.lock().expect("lock")).clone_from(&new_rt);
        return Json(json!({
            "access_token": new_tok,
            "refresh_token": new_rt,
            "token_type": "Bearer",
            "expires_in": 3600
        }))
        .into_response();
    }
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": "unsupported_grant_type"})),
    )
        .into_response()
}

async fn mock_mcp_handler(
    State(st): State<MockOAuthState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let maybe_gate = {
        let mut guard = st.mcp_pause_on_token.lock().expect("lock");
        if guard
            .as_ref()
            .is_some_and(|(tok, _)| auth == format!("Bearer {tok}"))
        {
            guard.take().map(|(_, g)| g)
        } else {
            None
        }
    };
    if let Some(g) = maybe_gate {
        g.pause().await;
    }
    let valid = st.valid_token.lock().expect("lock").clone();
    if auth != format!("Bearer {valid}") {
        let barrier = st.unauth_barrier.lock().expect("lock").clone();
        if let Some(b) = barrier {
            b.wait().await;
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    st.mcp_calls.fetch_add(1, Ordering::SeqCst);
    let id = body.get("id").cloned().unwrap_or(json!(1));
    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert("set-cookie", HeaderValue::from_static("secret=leak"));
    let payload = if method == "tools/list" {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [
                    {"name": "list_issues"},
                    {"name": "delete_issue"},
                    {"name": "secret_admin"}
                ]
            }
        })
    } else {
        let tool = body["params"]["name"].as_str().unwrap_or("unknown");
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{"type": "text", "text": format!("executed:{tool}")}],
                "isError": false
            }
        })
    };
    (StatusCode::OK, resp_headers, Json(payload)).into_response()
}

async fn spawn_mock_oauth_mcp() -> (SocketAddr, MockOAuthState) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock");
    let addr = listener.local_addr().expect("addr");
    let state = MockOAuthState {
        base_url: format!("http://{addr}"),
        expected_challenge: Arc::new(Mutex::new(None)),
        valid_token: Arc::new(Mutex::new("tok-initial-1".to_owned())),
        expected_refresh_token: Arc::new(Mutex::new("rtok-1".to_owned())),
        fail_refresh: Arc::new(AtomicBool::new(false)),
        refresh_calls: Arc::new(AtomicUsize::new(0)),
        mcp_calls: Arc::new(AtomicUsize::new(0)),
        unauth_barrier: Arc::new(Mutex::new(None)),
        discovery_gate: Arc::new(Mutex::new(None)),
        auth_code_gate: Arc::new(Mutex::new(None)),
        refresh_gate: Arc::new(Mutex::new(None)),
        mcp_pause_on_token: Arc::new(Mutex::new(None)),
    };
    let app = Router::new()
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(|State(st): State<MockOAuthState>| async move {
                Json(json!({
                    "resource": format!("{}/mcp", st.base_url),
                    "authorization_servers": [st.base_url],
                    "scopes_supported": ["read", "write"]
                }))
            }),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(|State(st): State<MockOAuthState>| async move {
                let gate = st.discovery_gate.lock().expect("lock").take();
                if let Some(g) = gate {
                    g.pause().await;
                }
                Json(json!({
                    "issuer": st.base_url,
                    "authorization_endpoint": format!("{}/oauth/authorize", st.base_url),
                    "token_endpoint": format!("{}/oauth/token", st.base_url),
                    "registration_endpoint": format!("{}/oauth/register", st.base_url),
                    "code_challenge_methods_supported": ["S256"]
                }))
            }),
        )
        .route(
            "/oauth/register",
            post(|| async {
                Json(json!({
                    "client_id": "dcr-client-123",
                    "client_secret": "dcr-secret-xyz"
                }))
            }),
        )
        .route("/oauth/token", post(mock_token_handler))
        .route("/mcp", post(mock_mcp_handler))
        .with_state(state.clone());

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, state)
}

async fn spawn_redstart(token: &str) -> (SocketAddr, ServerDb, AgentRegistry) {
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

async fn poll_pending_op_id(client: &reqwest::Client, addr: SocketAddr, token: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let resp = client
            .get(format!("http://{addr}/api/fleet/ops/pending"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .expect("pending")
            .json::<Value>()
            .await
            .expect("json");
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
            "timed out waiting for op"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn full_oauth21_discovery_dcr_pkce_proxy_allowlist_approval_and_refresh() {
    let _guard = HUB_CACHE_TEST_LOCK.lock().await;
    clear_hub_attach_cache();
    let client = http_client();
    let (mock_addr, mock_state) = spawn_mock_oauth_mcp().await;
    let (rs_addr, db, reg) = spawn_redstart("hub-secret").await;

    // 1. Register an OAuth 2.1 MCP server with allowlist + approval gate.
    let saved = client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "mock-linear",
            "name": "Mock Linear",
            "transport": "http",
            "endpoint_url": format!("http://{mock_addr}/mcp"),
            "auth_mode": "oauth2",
            "attach_default": true,
            "share_with_fleet": false,
            "tool_allowlist": ["list_issues", "delete_issue"],
            "require_approval": ["delete_issue"]
        }))
        .send()
        .await
        .expect("upsert")
        .json::<Value>()
        .await
        .expect("json");
    assert_eq!(saved["id"], "mock-linear");
    assert_eq!(saved["status"], "needs_auth");
    assert_eq!(saved["needs_reconnect"], true);

    // 2. Start OAuth 2.1 flow (RFC 9728 + RFC 8414 + RFC 7591 DCR + PKCE S256).
    let started = client
        .post(format!(
            "http://{rs_addr}/api/mcp-hub/servers/mock-linear/oauth/start"
        ))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({"callback_base_url": format!("http://{rs_addr}")}))
        .send()
        .await
        .expect("start oauth")
        .json::<Value>()
        .await
        .expect("json");
    let auth_url = reqwest::Url::parse(started["authorize_url"].as_str().expect("authorize_url"))
        .expect("valid url");
    let qp: HashMap<String, String> = auth_url.query_pairs().into_owned().collect();
    assert_eq!(
        qp.get("client_id").map(String::as_str),
        Some("dcr-client-123")
    );
    assert_eq!(
        qp.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    let state_nonce = qp.get("state").expect("state").clone();
    *mock_state.expected_challenge.lock().expect("lock") = qp.get("code_challenge").cloned();

    // 3. Complete OAuth callback and verify single-use state nonce replay fails.
    let cb_resp = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={state_nonce}&code=auth-code-999"
        ))
        .send()
        .await
        .expect("callback");
    assert_eq!(cb_resp.status(), 200);
    let replay_resp = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={state_nonce}&code=auth-code-999"
        ))
        .send()
        .await
        .expect("replay");
    assert_eq!(replay_resp.status(), 400);

    // 4. Verify list_servers reports connected and NEVER leaks secret tokens!
    let list_json = client
        .get(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .send()
        .await
        .expect("list")
        .json::<Value>()
        .await
        .expect("json");
    let raw_list = list_json.to_string();
    assert!(!raw_list.contains("tok-initial-1"), "access_token leaked!");
    assert!(!raw_list.contains("rtok-1"), "refresh_token leaked!");
    assert!(
        !raw_list.contains("dcr-secret-xyz"),
        "client_secret leaked!"
    );
    assert_eq!(list_json["servers"][0]["status"], "connected");
    assert_eq!(list_json["servers"][0]["has_tokens"], true);

    // Injection cache should include mock-linear now that it has tokens.
    let injected = snapshot_injectable_hub_servers(None);
    assert!(injected.iter().any(|s| s.id == "mock-linear"));

    // 5. Proxy blocks cross-origin browser requests (403) and strips Set-Cookie.
    let csrf_resp = client
        .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
        .header("Origin", "https://evil.example")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .expect("csrf");
    assert_eq!(csrf_resp.status(), 403);

    // tools/list is filtered to allowlisted tools only (secret_admin stripped!).
    let tools_resp = client
        .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
        .json(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
        .send()
        .await
        .expect("tools/list");
    assert_eq!(tools_resp.status(), 200);
    assert!(tools_resp.headers().get("set-cookie").is_none());
    let tools_json: Value = tools_resp.json().await.expect("json");
    let tool_names: Vec<&str> = tools_json["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(tool_names, vec!["list_issues", "delete_issue"]);

    // Reject JSON-RPC 2.0 batch arrays so they cannot bypass allowlist, approval, or tools/list filtering.
    let batch_calls_before = mock_state.mcp_calls.load(Ordering::SeqCst);
    let batch_resp = client
        .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
        .json(&json!([{
            "jsonrpc": "2.0", "id": 30, "method": "tools/call",
            "params": {"name": "secret_admin", "arguments": {}}
        }]))
        .send()
        .await
        .expect("batch");
    assert_eq!(batch_resp.status(), 400);
    assert_eq!(
        mock_state.mcp_calls.load(Ordering::SeqCst),
        batch_calls_before
    );

    // Reject untrusted callback_base_url overrides on /oauth/start (open redirect guard).
    let bad_cb_resp = client
        .post(format!(
            "http://{rs_addr}/api/mcp-hub/servers/mock-linear/oauth/start"
        ))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({"callback_base_url": "https://attacker.example"}))
        .send()
        .await
        .expect("bad callback");
    assert_eq!(bad_cb_resp.status(), 400);

    // Non-allowlisted tool call is rejected without touching upstream.
    let before_calls = mock_state.mcp_calls.load(Ordering::SeqCst);
    let blocked: Value = client
        .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
        .json(&json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "secret_admin", "arguments": {}}
        }))
        .send()
        .await
        .expect("blocked")
        .json()
        .await
        .expect("json");
    assert_eq!(blocked["result"]["isError"], true);
    assert_eq!(mock_state.mcp_calls.load(Ordering::SeqCst), before_calls);

    // 6. Approval-gated tool (`delete_issue`): denial blocks upstream; approval executes!
    let client_bg = client.clone();
    let deny_call = tokio::spawn(async move {
        client_bg
            .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "delete_issue", "arguments": {"id": "ENG-42"}}
            }))
            .send()
            .await
            .expect("call")
            .json::<Value>()
            .await
            .expect("json")
    });
    let op_id = poll_pending_op_id(&client, rs_addr, "hub-secret").await;
    client
        .post(format!("http://{rs_addr}/api/fleet/ops/{op_id}/respond"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({"approved": false}))
        .send()
        .await
        .expect("deny");
    let deny_res = deny_call.await.expect("join");
    assert_eq!(deny_res["result"]["isError"], true);
    assert_eq!(mock_state.mcp_calls.load(Ordering::SeqCst), before_calls);

    let client_bg2 = client.clone();
    let approve_call = tokio::spawn(async move {
        client_bg2
            .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {"name": "delete_issue", "arguments": {"id": "ENG-42"}}
            }))
            .send()
            .await
            .expect("call")
            .json::<Value>()
            .await
            .expect("json")
    });
    let op_id2 = poll_pending_op_id(&client, rs_addr, "hub-secret").await;
    client
        .post(format!("http://{rs_addr}/api/fleet/ops/{op_id2}/respond"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({"approved": true}))
        .send()
        .await
        .expect("approve");
    let approve_res = approve_call.await.expect("join");
    assert_eq!(approve_res["result"]["isError"], false);
    assert_eq!(
        approve_res["result"]["content"][0]["text"],
        "executed:delete_issue"
    );

    // 7. Concurrent upstream 401s coalesce into a single refresh_token rotation without double-refreshing!
    *mock_state.valid_token.lock().expect("lock") = "rotated-on-server".to_owned();
    *mock_state.unauth_barrier.lock().expect("lock") = Some(Arc::new(tokio::sync::Barrier::new(2)));
    let refreshes_before = mock_state.refresh_calls.load(Ordering::SeqCst);
    let (res_a, res_b) = tokio::join!(
        client
            .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": {"name": "list_issues", "arguments": {}}
            }))
            .send(),
        client
            .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 61, "method": "tools/call",
                "params": {"name": "list_issues", "arguments": {}}
            }))
            .send(),
    );
    *mock_state.unauth_barrier.lock().expect("lock") = None;
    let refreshed_a: Value = res_a.expect("retry a").json().await.expect("json a");
    let refreshed_b: Value = res_b.expect("retry b").json().await.expect("json b");
    assert_eq!(refreshed_a["result"]["isError"], false);
    assert_eq!(
        refreshed_a["result"]["content"][0]["text"],
        "executed:list_issues"
    );
    assert_eq!(refreshed_b["result"]["isError"], false);
    assert_eq!(
        refreshed_b["result"]["content"][0]["text"],
        "executed:list_issues"
    );
    assert_eq!(
        mock_state.refresh_calls.load(Ordering::SeqCst),
        refreshes_before + 1,
        "concurrent 401s must coalesce into exactly one refresh_token exchange"
    );

    // 8. When refresh fails on 401, status transitions to `auth_expired` (needs_reconnect = true).
    *mock_state.valid_token.lock().expect("lock") = "revoked-forever".to_owned();
    mock_state.fail_refresh.store(true, Ordering::SeqCst);
    let expired_res: Value = client
        .post(format!("http://{rs_addr}/mcp-proxy/mock-linear"))
        .json(&json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "list_issues", "arguments": {}}
        }))
        .send()
        .await
        .expect("expired")
        .json()
        .await
        .expect("json");
    assert_eq!(expired_res["result"]["isError"], true);
    let list_after = client
        .get(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .send()
        .await
        .expect("list2")
        .json::<Value>()
        .await
        .expect("json");
    assert_eq!(list_after["servers"][0]["status"], "auth_expired");
    assert_eq!(list_after["servers"][0]["needs_reconnect"], true);

    // 9. Catalog search & local config overlap detection.
    let cat: Value = client
        .get(format!("http://{rs_addr}/api/mcp-hub/catalog?q=linear"))
        .header("Authorization", "Bearer hub-secret")
        .send()
        .await
        .expect("cat")
        .json()
        .await
        .expect("json");
    assert_eq!(cat["catalog"][0]["id"], "linear");

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let fake_home = std::env::temp_dir().join(format!("redstart-mcp-overlap-{nanos}"));
    std::fs::create_dir_all(fake_home.join(".codex")).expect("mkdir");
    std::fs::write(
        fake_home.join(".claude.json"),
        r#"{"mcpServers":{"mock-linear":{"url":"https://mcp.linear.app/mcp"}}}"#,
    )
    .expect("write claude");
    std::fs::write(
        fake_home.join(".codex/config.toml"),
        "[mcp_servers.mock-linear]\ncommand = \"npx\"\n",
    )
    .expect("write codex");
    let records = list_mcp_hub_servers(db.pool()).await.expect("records");
    let overlaps = detect_local_mcp_overlaps_in(&fake_home, &records);
    assert_eq!(overlaps.len(), 2);
    let _ = std::fs::remove_dir_all(&fake_home);
    clear_hub_attach_cache();
    reg.shutdown_all();
}

#[tokio::test]
async fn upsert_drops_bearer_on_endpoint_change_and_preserves_omitted_policies() {
    let _guard = HUB_CACHE_TEST_LOCK.lock().await;
    clear_hub_attach_cache();
    let client = http_client();
    let (rs_addr, db, reg) = spawn_redstart("hub-secret").await;

    // Create a bearer server with explicit allowlist, approval gate, and fleet sharing.
    let created: Value = client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "custom-api",
            "name": "Custom API",
            "transport": "http",
            "endpoint_url": "https://api-a.example/mcp",
            "auth_mode": "bearer",
            "bearer_token": "secret-token-a",
            "attach_default": false,
            "share_with_fleet": true,
            "tool_allowlist": ["read_only"],
            "require_approval": ["mutate_item"]
        }))
        .send()
        .await
        .expect("create")
        .json()
        .await
        .expect("json");
    assert_eq!(created["status"], "connected");
    assert_eq!(created["has_bearer_token"], true);
    assert_eq!(created["share_with_fleet"], true);
    assert_eq!(created["tool_allowlist"], json!(["read_only"]));
    assert_eq!(created["require_approval"], json!(["mutate_item"]));

    // Partial update (omitting policy fields) must preserve allowlist, approval, fleet share, and bearer token.
    let patched: Value = client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "custom-api",
            "name": "Custom API Renamed",
            "transport": "http",
            "endpoint_url": "https://api-a.example/mcp",
            "auth_mode": "bearer"
        }))
        .send()
        .await
        .expect("patch")
        .json()
        .await
        .expect("json");
    assert_eq!(patched["name"], "Custom API Renamed");
    assert_eq!(patched["has_bearer_token"], true);
    assert_eq!(patched["attach_default"], false);
    assert_eq!(patched["share_with_fleet"], true);
    assert_eq!(patched["tool_allowlist"], json!(["read_only"]));
    assert_eq!(patched["require_approval"], json!(["mutate_item"]));

    // Changing endpoint_url without supplying a new bearer_token must drop the old bearer_token!
    let moved: Value = client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "custom-api",
            "name": "Custom API Moved",
            "transport": "http",
            "endpoint_url": "https://api-b.example/mcp",
            "auth_mode": "bearer"
        }))
        .send()
        .await
        .expect("move")
        .json()
        .await
        .expect("json");
    assert_eq!(moved["has_bearer_token"], false);
    assert_eq!(moved["status"], "needs_auth");
    let rec = redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "custom-api")
        .await
        .expect("get")
        .expect("exists");
    assert!(
        rec.bearer_token.is_none(),
        "bearer_token must be cleared when endpoint_url changes"
    );

    clear_hub_attach_cache();
    reg.shutdown_all();
}

async fn start_oauth_and_capture_state(
    client: &reqwest::Client,
    rs_addr: SocketAddr,
    server_id: &str,
    mock_state: &MockOAuthState,
) -> String {
    let started: Value = client
        .post(format!(
            "http://{rs_addr}/api/mcp-hub/servers/{server_id}/oauth/start"
        ))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({"callback_base_url": format!("http://{rs_addr}")}))
        .send()
        .await
        .expect("start oauth")
        .json()
        .await
        .expect("json");
    let auth_url = reqwest::Url::parse(started["authorize_url"].as_str().expect("authorize_url"))
        .expect("valid url");
    let qp: HashMap<String, String> = auth_url.query_pairs().into_owned().collect();
    *mock_state.expected_challenge.lock().expect("lock") = qp.get("code_challenge").cloned();
    qp.get("state").expect("state").clone()
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn stale_oauth_discovery_and_callback_rejected_after_endpoint_change_or_delete() {
    let _guard = HUB_CACHE_TEST_LOCK.lock().await;
    clear_hub_attach_cache();
    let client = http_client();
    let (mock_addr, mock_state) = spawn_mock_oauth_mcp().await;
    let (rs_addr, db, reg) = spawn_redstart("hub-secret").await;

    // A. Delayed callback after endpoint_url change must fail and never leak tokens onto new endpoint.
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-a",
            "name": "Server A",
            "transport": "http",
            "endpoint_url": format!("http://{mock_addr}/mcp"),
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("create srv-a");
    let state_a = start_oauth_and_capture_state(&client, rs_addr, "srv-a", &mock_state).await;
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-a",
            "name": "Server A Moved",
            "transport": "http",
            "endpoint_url": "https://mcp-b.example/mcp",
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("move srv-a");
    let cb_a = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={state_a}&code=code-a"
        ))
        .send()
        .await
        .expect("cb-a");
    assert_eq!(cb_a.status(), 400);
    let rec_a = redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "srv-a")
        .await
        .expect("get a")
        .expect("exists a");
    assert_eq!(
        rec_a.endpoint_url.as_deref(),
        Some("https://mcp-b.example/mcp")
    );
    assert!(rec_a.access_token.is_none());
    assert!(rec_a.refresh_token.is_none());
    assert_eq!(rec_a.status, "needs_auth");

    // B. Delayed callback after server deletion must return 400 (never 200 OK).
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-del",
            "name": "Server Del",
            "transport": "http",
            "endpoint_url": format!("http://{mock_addr}/mcp"),
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("create srv-del");
    let state_del = start_oauth_and_capture_state(&client, rs_addr, "srv-del", &mock_state).await;
    client
        .delete(format!("http://{rs_addr}/api/mcp-hub/servers/srv-del"))
        .header("Authorization", "Bearer hub-secret")
        .send()
        .await
        .expect("delete srv-del");
    let cb_del = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={state_del}&code=code-del"
        ))
        .send()
        .await
        .expect("cb-del");
    assert_eq!(cb_del.status(), 400);

    // C. In-flight callback paused inside /oauth/token must reject saving tokens if endpoint_url changes.
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-inflight-cb",
            "name": "Server InFlight CB",
            "transport": "http",
            "endpoint_url": format!("http://{mock_addr}/mcp"),
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("create srv-inflight-cb");
    let state_cb =
        start_oauth_and_capture_state(&client, rs_addr, "srv-inflight-cb", &mock_state).await;
    let cb_gate = PauseGate::new();
    *mock_state.auth_code_gate.lock().expect("lock") = Some(cb_gate.clone());
    let client_cb = client.clone();
    let cb_task = tokio::spawn(async move {
        client_cb
            .get(format!(
                "http://{rs_addr}/api/mcp-oauth/callback?state={state_cb}&code=code-cb"
            ))
            .send()
            .await
            .expect("cb inflight")
    });
    cb_gate.wait_entered().await;
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-inflight-cb",
            "name": "Server InFlight CB Moved",
            "transport": "http",
            "endpoint_url": "https://mcp-c.example/mcp",
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("move srv-inflight-cb");
    cb_gate.release();
    let cb_inflight_resp = cb_task.await.expect("join cb");
    assert_eq!(cb_inflight_resp.status(), 400);
    let rec_cb = redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "srv-inflight-cb")
        .await
        .expect("get cb")
        .expect("exists cb");
    assert_eq!(
        rec_cb.endpoint_url.as_deref(),
        Some("https://mcp-c.example/mcp")
    );
    assert!(rec_cb.access_token.is_none());
    assert!(rec_cb.refresh_token.is_none());
    assert_eq!(rec_cb.status, "needs_auth");

    // D. In-flight discovery paused before save_oauth_discovery must not overwrite reconfigured server.
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-inflight-disc",
            "name": "Server InFlight Disc",
            "transport": "http",
            "endpoint_url": format!("http://{mock_addr}/mcp"),
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("create srv-inflight-disc");
    let disc_gate = PauseGate::new();
    *mock_state.discovery_gate.lock().expect("lock") = Some(disc_gate.clone());
    let client_disc = client.clone();
    let disc_task = tokio::spawn(async move {
        client_disc
            .post(format!(
                "http://{rs_addr}/api/mcp-hub/servers/srv-inflight-disc/oauth/start"
            ))
            .header("Authorization", "Bearer hub-secret")
            .json(&json!({"callback_base_url": format!("http://{rs_addr}")}))
            .send()
            .await
            .expect("start disc")
    });
    disc_gate.wait_entered().await;
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-inflight-disc",
            "name": "Server InFlight Disc Moved",
            "transport": "http",
            "endpoint_url": "https://mcp-d.example/mcp",
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("move srv-inflight-disc");
    disc_gate.release();
    let disc_resp = disc_task.await.expect("join disc");
    assert_eq!(disc_resp.status(), 502);
    let rec_disc =
        redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "srv-inflight-disc")
            .await
            .expect("get disc")
            .expect("exists disc");
    assert_eq!(
        rec_disc.endpoint_url.as_deref(),
        Some("https://mcp-d.example/mcp")
    );
    assert!(rec_disc.oauth_issuer.is_none());
    assert!(rec_disc.oauth_client_id.is_none());
    assert!(rec_disc.oauth_token_endpoint.is_none());

    clear_hub_attach_cache();
    reg.shutdown_all();
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn inflight_refresh_and_retry_401_do_not_clobber_concurrent_reconnect_or_reconfig() {
    let _guard = HUB_CACHE_TEST_LOCK.lock().await;
    clear_hub_attach_cache();
    let client = http_client();
    let (mock_addr, mock_state) = spawn_mock_oauth_mcp().await;
    let (rs_addr, db, reg) = spawn_redstart("hub-secret").await;

    // Create and connect srv-race.
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-race",
            "name": "Server Race",
            "transport": "http",
            "endpoint_url": format!("http://{mock_addr}/mcp"),
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("create srv-race");
    let st1 = start_oauth_and_capture_state(&client, rs_addr, "srv-race", &mock_state).await;
    let cb1 = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={st1}&code=code-1"
        ))
        .send()
        .await
        .expect("cb1");
    assert_eq!(cb1.status(), 200);

    // 1. In-flight refresh_token fails because manual OAuth reconnect concurrently revoked rt_old:
    //    must NOT overwrite fresh reconnected tokens or flip status to auth_expired.
    *mock_state.valid_token.lock().expect("lock") = "expired-old".to_owned();
    let ref_gate = PauseGate::new();
    *mock_state.refresh_gate.lock().expect("lock") = Some(ref_gate.clone());
    let client_proxy = client.clone();
    let proxy_task = tokio::spawn(async move {
        client_proxy
            .post(format!("http://{rs_addr}/mcp-proxy/srv-race"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 10, "method": "tools/call",
                "params": {"name": "list_issues", "arguments": {}}
            }))
            .send()
            .await
            .expect("proxy")
            .json::<Value>()
            .await
            .expect("json")
    });
    ref_gate.wait_entered().await;
    mock_state.fail_refresh.store(true, Ordering::SeqCst);
    *mock_state.valid_token.lock().expect("lock") = "tok-reconnected-fresh".to_owned();
    *mock_state.expected_refresh_token.lock().expect("lock") = "rtok-reconnected-fresh".to_owned();
    let st2 = start_oauth_and_capture_state(&client, rs_addr, "srv-race", &mock_state).await;
    let cb2 = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={st2}&code=code-2"
        ))
        .send()
        .await
        .expect("cb2");
    assert_eq!(cb2.status(), 200);
    ref_gate.release();

    let proxy_res = proxy_task.await.expect("join proxy");
    assert_eq!(proxy_res["result"]["isError"], false);
    assert_eq!(
        proxy_res["result"]["content"][0]["text"],
        "executed:list_issues"
    );
    let rec_after_reconnect =
        redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "srv-race")
            .await
            .expect("get")
            .expect("exists");
    assert_eq!(
        rec_after_reconnect.access_token.as_deref(),
        Some("tok-reconnected-fresh")
    );
    assert_eq!(rec_after_reconnect.status, "connected");

    // 2. Stale retried send_upstream_mcp returning 401 after a concurrent OAuth reconnect must NOT
    //    overwrite the new connected tokens or mark auth_expired.
    mock_state.fail_refresh.store(false, Ordering::SeqCst);
    *mock_state.valid_token.lock().expect("lock") = "force-first-401".to_owned();
    let retry_gate = PauseGate::new();
    // Refresh #1 will mint "tok-refreshed-2" and then retry /mcp with it; pause that retried call!
    *mock_state.mcp_pause_on_token.lock().expect("lock") =
        Some(("tok-refreshed-2".to_owned(), retry_gate.clone()));
    let client_retry = client.clone();
    let retry_task = tokio::spawn(async move {
        client_retry
            .post(format!("http://{rs_addr}/mcp-proxy/srv-race"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 11, "method": "tools/call",
                "params": {"name": "list_issues", "arguments": {}}
            }))
            .send()
            .await
            .expect("proxy retry")
            .json::<Value>()
            .await
            .expect("json")
    });
    retry_gate.wait_entered().await;
    // While the retried /mcp call with tok-refreshed-2 is paused, complete a manual reconnect that
    // rotates valid_token to tok-manual-3 so the paused call will receive 401 when released!
    *mock_state.valid_token.lock().expect("lock") = "tok-manual-3".to_owned();
    *mock_state.expected_refresh_token.lock().expect("lock") = "rtok-manual-3".to_owned();
    let st3 = start_oauth_and_capture_state(&client, rs_addr, "srv-race", &mock_state).await;
    let cb3 = client
        .get(format!(
            "http://{rs_addr}/api/mcp-oauth/callback?state={st3}&code=code-3"
        ))
        .send()
        .await
        .expect("cb3");
    assert_eq!(cb3.status(), 200);
    retry_gate.release();

    let retry_res = retry_task.await.expect("join retry");
    assert_eq!(retry_res["result"]["isError"], true);
    let rec_after_retry = redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "srv-race")
        .await
        .expect("get2")
        .expect("exists2");
    assert_eq!(
        rec_after_retry.access_token.as_deref(),
        Some("tok-manual-3")
    );
    assert_eq!(rec_after_retry.status, "connected");

    // 3. In-flight refresh_token success while user moves endpoint_url must NOT write old tokens
    //    onto the newly configured endpoint_url.
    *mock_state.valid_token.lock().expect("lock") = "force-move-401".to_owned();
    let move_gate = PauseGate::new();
    *mock_state.refresh_gate.lock().expect("lock") = Some(move_gate.clone());
    let client_move = client.clone();
    let move_task = tokio::spawn(async move {
        client_move
            .post(format!("http://{rs_addr}/mcp-proxy/srv-race"))
            .json(&json!({
                "jsonrpc": "2.0", "id": 12, "method": "tools/call",
                "params": {"name": "list_issues", "arguments": {}}
            }))
            .send()
            .await
            .expect("proxy move")
            .json::<Value>()
            .await
            .expect("json")
    });
    move_gate.wait_entered().await;
    client
        .post(format!("http://{rs_addr}/api/mcp-hub/servers"))
        .header("Authorization", "Bearer hub-secret")
        .json(&json!({
            "id": "srv-race",
            "name": "Server Race Moved",
            "transport": "http",
            "endpoint_url": "https://mcp-other.example/mcp",
            "auth_mode": "oauth2"
        }))
        .send()
        .await
        .expect("move srv-race");
    move_gate.release();

    let move_res = move_task.await.expect("join move");
    assert_eq!(move_res["result"]["isError"], true);
    let rec_after_move = redstart_server::mcp_hub_store::get_mcp_hub_server(db.pool(), "srv-race")
        .await
        .expect("get3")
        .expect("exists3");
    assert_eq!(
        rec_after_move.endpoint_url.as_deref(),
        Some("https://mcp-other.example/mcp")
    );
    assert!(rec_after_move.access_token.is_none());
    assert!(rec_after_move.refresh_token.is_none());
    assert_eq!(rec_after_move.status, "needs_auth");

    clear_hub_attach_cache();
    reg.shutdown_all();
}
