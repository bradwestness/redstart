//! End-to-end tests for per-agent account quota endpoints (`/api/agents/quota`,
//! `/partials/agent-quota`) and the `agent_quota` MCP tool.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tower::ServiceExt;

#[cfg(unix)]
fn write_fake_agy_script(dir: &std::path::Path, remaining_fraction: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(dir).expect("create temp dir");
    let script = dir.join("agy");
    let body = format!(
        "#!/bin/sh\nif [ \"$1\" = \"usage\" ]; then\n  printf '%s\\n' '{{\"status\":\"SUCCESS\",\"command\":{{\"name\":\"usage\",\"data\":{{\"description\":\"Shared limits\",\"groups\":[{{\"name\":\"Gemini Models\",\"buckets\":[{{\"id\":\"gemini-5h\",\"name\":\"Five Hour Limit Remaining\",\"window\":\"5h\",\"remaining_fraction\":{remaining_fraction},\"reset_time\":\"2026-12-07T05:24:57Z\"}}]}}]}}}}}}'\n  exit 0\nfi\nwhile IFS= read -r _line; do :; done\n"
    );
    std::fs::write(&script, body).expect("write fake agy script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake agy script");
    script
}

#[cfg(unix)]
async fn assert_quota_mcp_tools(app: axum::Router) {
    let list_req = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let mcp_list = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("Authorization", "Bearer secret-token")
                .header("Content-Type", "application/json")
                .body(Body::from(list_req.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mcp_list.status(), StatusCode::OK);
    let mcp_list_json: Value =
        serde_json::from_slice(&mcp_list.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(
        mcp_list_json["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "agent_quota")
    );

    let call_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "agent_quota",
            "arguments": { "agent_id": "agy", "refresh": true }
        }
    });
    let mcp_call = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("Authorization", "Bearer secret-token")
                .header("Content-Type", "application/json")
                .body(Body::from(call_req.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mcp_call.status(), StatusCode::OK);
    let mcp_call_json: Value =
        serde_json::from_slice(&mcp_call.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(mcp_call_json["result"]["isError"], false);
    let text = mcp_call_json["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("gemini-5h"));
    assert!(text.contains("\"cached\": false"));
}

#[cfg(unix)]
async fn get_authed_bytes(app: &axum::Router, uri: &str) -> Vec<u8> {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("Authorization", "Bearer secret-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    resp.into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

#[cfg(unix)]
#[tokio::test]
async fn quota_http_endpoints_enforce_auth_cache_and_render_partial() {
    let uniq = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("redstart-quota-e2e-{}-{uniq}", std::process::id()));
    let fake_agy = write_fake_agy_script(&dir, "0.82");

    let specs = vec![
        AgentSpec {
            id: "agy".to_owned(),
            label: "Antigravity".to_owned(),
            command: fake_agy.display().to_string(),
            args: vec!["acp".to_owned()],
            cwd: None,
        },
        AgentSpec {
            id: "qwen".to_owned(),
            label: "Qwen Code".to_owned(),
            command: "qwen".to_owned(),
            args: vec!["--acp".to_owned()],
            cwd: None,
        },
    ];
    let registry = AgentRegistry::from_specs(specs, false, None);
    let state = AppState {
        registry: registry.clone(),
        token: Some(Arc::new("secret-token".to_owned())),
        connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let app = build_router_with_db(state, db);

    // 1. Unauthorized requests must be rejected.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/agents/quota")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Authorized JSON probe returns normalized agy quota + unsupported qwen fallback.
    let parsed: Value = serde_json::from_slice(&get_authed_bytes(&app, "/api/agents/quota").await)
        .expect("json body");
    let agents = parsed["agents"].as_array().expect("agents array");
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0]["agent_id"], "agy");
    assert_eq!(agents[0]["status"], "ok");
    assert_eq!(agents[0]["cached"], false);
    assert_eq!(agents[0]["groups"][0]["buckets"][0]["id"], "gemini-5h");
    assert_eq!(agents[1]["agent_id"], "qwen");
    assert_eq!(agents[1]["status"], "unsupported");

    // 3. Second call without refresh=1 hits the 60-second cache.
    let cached_json: Value =
        serde_json::from_slice(&get_authed_bytes(&app, "/api/agents/quota?agent=agy").await)
            .expect("cached json");
    assert_eq!(cached_json["agents"].as_array().unwrap().len(), 1);
    assert_eq!(cached_json["agents"][0]["cached"], true);

    // 4. HTMX partial endpoint renders server HTML with Refresh button and percentage.
    let partial_html =
        String::from_utf8(get_authed_bytes(&app, "/partials/agent-quota?agent=agy").await).unwrap();
    assert!(partial_html.contains("Account Quota"));
    assert!(partial_html.contains("82% left"));
    assert!(partial_html.contains("All agents"));
    assert!(partial_html.contains("hx-sync=\"#rs-usage-quota-host:replace\""));
    assert!(
        partial_html
            .contains("hx-get=\"/partials/agent-quota?agent=agy&amp;refresh=1&amp;active=agy\"")
    );

    // 5. MCP `tools/list` advertises `agent_quota` and `tools/call` executes it.
    assert_quota_mcp_tools(app).await;

    registry.shutdown_all();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn quota_coalesces_concurrent_probes_and_rejects_agy_wrapper_commands() {
    use std::os::unix::fs::PermissionsExt;

    let uniq = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "redstart-quota-coalesce-{}-{uniq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let invocations = dir.join("invocations.log");
    let fake_agy = dir.join("agy");
    let script_body = format!(
        "#!/bin/sh\nif [ \"$1\" = \"usage\" ]; then\n  echo \"$*\" >> \"{}\"\n  sleep 0.15\n  printf '%s\\n' '{{\"status\":\"SUCCESS\",\"command\":{{\"name\":\"usage\",\"data\":{{\"groups\":[{{\"name\":\"Gemini\",\"buckets\":[{{\"id\":\"b1\",\"name\":\"5h\",\"remaining_fraction\":0.9}}]}}]}}}}}}'\n  exit 0\nfi\nwhile IFS= read -r _line; do :; done\n",
        invocations.display()
    );
    std::fs::write(&fake_agy, script_body).expect("write script");
    std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o755))
        .expect("chmod script");

    let specs = vec![
        AgentSpec {
            id: "agy-coalesce".to_owned(),
            label: "Antigravity".to_owned(),
            command: fake_agy.display().to_string(),
            args: vec!["acp".to_owned()],
            cwd: None,
        },
        AgentSpec {
            id: "agy".to_owned(),
            label: "Wrapped Agy".to_owned(),
            command: "/usr/bin/env".to_owned(),
            args: vec!["agy".to_owned(), "acp".to_owned()],
            cwd: None,
        },
    ];
    let registry = AgentRegistry::from_specs(specs, false, None);
    let state = AppState {
        registry: registry.clone(),
        token: None,
        connected_clients: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let app = build_router_with_db(state, db);

    // 1. Concurrent cold requests for the same agy binary must coalesce to a single execution.
    let futs = (0..6).map(|_| {
        let app_clone = app.clone();
        async move {
            let resp = app_clone
                .oneshot(
                    Request::builder()
                        .uri("/api/agents/quota?agent=agy-coalesce")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    });
    let results = futures_util::future::join_all(futs).await;
    for res in &results {
        assert_eq!(res["agents"][0]["status"], "ok");
    }
    let lines = std::fs::read_to_string(&invocations)
        .expect("read invocations")
        .lines()
        .count();
    assert_eq!(
        lines, 1,
        "concurrent cold probes must coalesce into one CLI execution"
    );

    // 2. A wrapper command aliased as id='agy' must NOT run `<wrapper> usage --json`.
    let wrapper_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/agents/quota?agent=agy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrapper_resp.status(), StatusCode::OK);
    let wrapper_json: Value =
        serde_json::from_slice(&wrapper_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(wrapper_json["agents"][0]["status"], "unsupported");

    registry.shutdown_all();
    let _ = std::fs::remove_dir_all(&dir);
}
