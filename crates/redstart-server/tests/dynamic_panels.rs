//! End-to-end tests for Dynamic Agent Panels: MCP tools, SQLite persistence, live host bindings,
//! JSON API, action callbacks, Private Shell suggestions, and Maud/HTMX partial rendering.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use redstart_server::agent::AgentHandle;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::prompt_queue_store::{
    EnqueuePromptInput, enqueue_prompt, list_queued_prompts,
};
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db, build_router_with_db_and_auth};
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleAclGrant, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use scraper::{Html, Selector};
use serde_json::{Value, json};
use tower::ServiceExt;

fn sel(css: &str) -> Selector {
    Selector::parse(css).expect("valid CSS selector")
}

async fn test_app() -> (axum::Router, ServerDb) {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let handle = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let registry = AgentRegistry::single("mock", "Mock", handle);
    let state = AppState {
        registry,
        token: Some(Arc::new("test-secret".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let router = build_router_with_db(state, db.clone());
    (router, db)
}

async fn json_request(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, "Bearer test-secret");
    let req_body = if let Some(payload) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(payload.to_string())
    } else {
        Body::empty()
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).expect("request"))
        .await
        .expect("response");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn mcp_upsert_panel_persists_renders_htmx_and_handles_actions() {
    let (app, db) = test_app().await;

    // 1. Verify MCP tools/list exposes panel tools.
    let (st, list_res) = json_request(
        &app,
        Method::POST,
        "/mcp",
        Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tool_names: Vec<&str> = list_res["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"upsert_panel"));
    assert!(tool_names.contains(&"remove_panel"));
    assert!(tool_names.contains(&"list_panels"));

    // 2. Upsert a rich panel containing XSS probes, sparklines, checklist, Mermaid, and actions.
    let (st, upsert_res) = json_request(
        &app,
        Method::POST,
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "upsert_panel",
                "arguments": {
                    "session_id": "sess-1",
                    "panel_id": "bench-board",
                    "title": "Bench <script>alert(1)</script>",
                    "subtitle": "Live suite",
                    "icon": "gauge",
                    "live_binding": { "source": "host_stats", "refresh_secs": 15 },
                    "blocks": [
                        {
                            "type": "metrics",
                            "title": "Latency",
                            "items": [
                                { "label": "p99", "value": "14ms", "delta": "-2ms", "tone": "ok", "sparkline": [20.0, 18.0, 14.0] }
                            ]
                        },
                        {
                            "type": "key_values",
                            "items": [
                                { "key": "Coverage", "value": "93%", "tone": "info", "copyable": true, "progress_pct": 93 }
                            ]
                        },
                        {
                            "type": "table",
                            "columns": ["Crate", "Pass"],
                            "rows": [["protocol", "100%"]]
                        },
                        {
                            "type": "checklist",
                            "id": "review",
                            "title": "Checks",
                            "notify_on_toggle": true,
                            "items": [
                                { "id": "c1", "label": "Auth verified", "checked": false }
                            ]
                        },
                        {
                            "type": "mermaid",
                            "title": "Flow",
                            "diagram": "flowchart LR\nA[Client] --> B[Core]"
                        },
                        {
                            "type": "actions",
                            "title": "Controls",
                            "items": [
                                { "id": "rerun", "label": "Re-run", "kind": "button", "tone": "warn" },
                                {
                                    "id": "env",
                                    "label": "Environment",
                                    "kind": "pick",
                                    "options": [
                                        { "value": "dev", "label": "Dev" },
                                        { "value": "prod", "label": "Prod" }
                                    ]
                                },
                                {
                                    "id": "shell_cmd",
                                    "label": "Open Logs",
                                    "kind": "button",
                                    "suggest_command": "journalctl --user -u redstart-server"
                                }
                            ]
                        }
                    ]
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upsert_res["result"]["isError"], Value::Bool(false));

    // 3. GET /api/sessions/sess-1/panels returns persisted + live-resolved host_stats blocks.
    let (st, api_res) = json_request(&app, Method::GET, "/api/sessions/sess-1/panels", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(api_res["count"], json!(1));
    let panel = &api_res["panels"][0];
    assert_eq!(panel["panel_id"], json!("bench-board"));
    assert_eq!(panel["revision"], json!(1));
    assert!(
        !panel["live_blocks"]
            .as_array()
            .expect("live_blocks")
            .is_empty(),
        "expected resolved live host_stats blocks"
    );

    // 4. GET /partials/panels renders escaped HTML, sparkline SVG, Mermaid SVG, and controls.
    let partial_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/partials/panels?session_id=sess-1&theme=dark")
                .header(header::AUTHORIZATION, "Bearer test-secret")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("partial resp");
    assert_eq!(partial_resp.status(), StatusCode::OK);
    let html_str = String::from_utf8(
        partial_resp
            .into_body()
            .collect()
            .await
            .expect("bytes")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");
    assert!(!html_str.contains("<script>alert(1)</script>"));
    let doc = Html::parse_fragment(&html_str);
    assert_eq!(doc.select(&sel(".rs-panel-card")).count(), 1);
    assert_eq!(doc.select(&sel("svg.rs-panel-sparkline")).count(), 1);
    assert_eq!(doc.select(&sel(".rs-panel-mermaid-svg svg")).count(), 1);
    assert_eq!(doc.select(&sel("input.rs-panel-check-input")).count(), 1);
    assert_eq!(doc.select(&sel(".rs-panel-pick-btn")).count(), 2);

    // 5. Toggle checklist persists checked=true, bumps rev to 2, and enqueues prompt callback.
    let (st, toggle_res) = json_request(
        &app,
        Method::POST,
        "/api/sessions/sess-1/panels/bench-board/action",
        Some(json!({
            "kind": "toggle_checklist",
            "checklist_id": "review",
            "item_id": "c1",
            "checked": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(toggle_res["revision"], json!(2));
    assert_eq!(toggle_res["mode"], json!("enqueued"));

    // 6. Pick rejects undeclared option and accepts declared option.
    let (st, _) = json_request(
        &app,
        Method::POST,
        "/api/sessions/sess-1/panels/bench-board/action",
        Some(json!({
            "kind": "invoke_action",
            "action_id": "env",
            "value": "evil-undeclared"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, pick_res) = json_request(
        &app,
        Method::POST,
        "/api/sessions/sess-1/panels/bench-board/action",
        Some(json!({
            "kind": "invoke_action",
            "action_id": "env",
            "value": "prod"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pick_res["mode"], json!("enqueued"));

    // 7. suggest_command routes strictly to suggest_terminal mode.
    let (st, cmd_res) = json_request(
        &app,
        Method::POST,
        "/api/sessions/sess-1/panels/bench-board/action",
        Some(json!({
            "kind": "invoke_action",
            "action_id": "shell_cmd"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cmd_res["mode"], json!("suggest_terminal"));

    // 8. Undeclared action_id returns 404.
    let (st, _) = json_request(
        &app,
        Method::POST,
        "/api/sessions/sess-1/panels/bench-board/action",
        Some(json!({
            "kind": "invoke_action",
            "action_id": "nonexistent"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    assert!(
        toggle_res["prompt"]
            .as_str()
            .unwrap_or_default()
            .contains("is now checked")
    );
    assert!(
        pick_res["prompt"]
            .as_str()
            .unwrap_or_default()
            .contains("Selected/submitted value: prod")
    );

    // Confirm persisted checklist update is visible to MCP `list_panels`.
    let (st, mcp_list) = json_request(
        &app,
        Method::POST,
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "list_panels",
                "arguments": { "session_id": "sess-1" }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let listed_text = mcp_list["result"]["content"][0]["text"]
        .as_str()
        .expect("list_panels text");
    assert!(listed_text.contains("\"checked\": true"));
    let _ = &db;

    // 9. DELETE removes panel cleanly.
    let (st, del_res) = json_request(
        &app,
        Method::DELETE,
        "/api/sessions/sess-1/panels/bench-board",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_res["removed"], json!(true));
}

#[tokio::test]
async fn notify_on_toggle_checklist_rolls_back_atomically_when_prompt_queue_is_full() {
    let (app, db) = test_app().await;

    // 1. Upsert a panel with a `notify_on_toggle: true` checklist.
    let (st, upsert_res) = json_request(
        &app,
        Method::POST,
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "upsert_panel",
                "arguments": {
                    "session_id": "sess-full",
                    "panel_id": "release-check",
                    "title": "Release Checklist",
                    "blocks": [
                        {
                            "type": "checklist",
                            "id": "gate",
                            "notify_on_toggle": true,
                            "items": [
                                { "id": "item-1", "label": "Approve deploy", "checked": false }
                            ]
                        }
                    ]
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upsert_res["result"]["isError"], Value::Bool(false));

    // 2. Fill the session prompt queue to its 50-item cap.
    for i in 0..50 {
        let label = format!("queued item {i}");
        enqueue_prompt(
            db.pool(),
            &EnqueuePromptInput {
                session_id: "sess-full",
                agent_id: "mock",
                cwd: ".",
                text: &label,
                blocks_json: "[]",
                display_label: &label,
                attachment_count: 0,
            },
        )
        .await
        .expect("fill queue");
    }

    // 3. Attempting to toggle a notify_on_toggle item must fail with 429 and roll back the DB row.
    let (st, err_res) = json_request(
        &app,
        Method::POST,
        "/api/sessions/sess-full/panels/release-check/action",
        Some(json!({
            "kind": "toggle_checklist",
            "checklist_id": "gate",
            "item_id": "item-1",
            "checked": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        err_res["error"]
            .as_str()
            .unwrap_or_default()
            .contains("limit")
    );

    // 4. Verify SQLite panel row was rolled back cleanly (still revision 1, checked = false).
    let (st, panels_res) =
        json_request(&app, Method::GET, "/api/sessions/sess-full/panels", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(panels_res["panels"][0]["revision"], json!(1));
    assert_eq!(
        panels_res["panels"][0]["blocks"][0]["items"][0]["checked"],
        json!(false)
    );
    let queued = list_queued_prompts(db.pool(), Some("sess-full"))
        .await
        .expect("list");
    assert_eq!(queued.len(), 50);
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn init_git_repo(dir: &Path, filename: &str) {
    std::fs::create_dir_all(dir).expect("mkdir repo");
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .expect("git init");
    assert!(status.success(), "git init failed in {}", dir.display());
    std::fs::write(dir.join(filename), "content\n").expect("write marker file");
}

async fn upsert_live_panel(
    app: &axum::Router,
    session_id: &str,
    panel_id: &str,
    source: &str,
    cwd: Option<&str>,
) -> Value {
    let mut binding = json!({ "source": source, "refresh_secs": 15 });
    if let Some(c) = cwd {
        binding["cwd"] = json!(c);
    }
    let (st, res) = json_request(
        app,
        Method::POST,
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "upsert_panel",
                "arguments": {
                    "session_id": session_id,
                    "panel_id": panel_id,
                    "title": format!("Live {panel_id}"),
                    "live_binding": binding
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    res
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn live_binding_cwd_enforces_workspace_containment_without_existence_oracle() {
    let (app, _db) = test_app().await;
    let root = TempDirGuard::create("rs-panel-sec01");
    let workspace = root.path().join("workspace");
    let subrepo = workspace.join("subrepo");
    let outside_repo = root.path().join("workspace-outside");
    init_git_repo(&subrepo, "inside-marker.txt");
    init_git_repo(&outside_repo, "secret-outside.txt");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_repo, workspace.join("escape-link"))
            .expect("create escaping symlink");
    }

    // 1. Parent-dir traversal is rejected immediately at upsert validation.
    let bad = upsert_live_panel(
        &app,
        "sess-sec01",
        "bad-traversal",
        "git_status",
        Some("../workspace-outside"),
    )
    .await;
    assert_eq!(bad["result"]["isError"], Value::Bool(true));

    // 2. Upsert absolute outside path, nonexistent outside path, symlink escape, valid relative
    //    subdir, and host_stats with outside path.
    let outside_str = outside_repo.to_string_lossy().into_owned();
    let nonexistent_str = root
        .path()
        .join("definitely-missing-dir-xyz")
        .to_string_lossy()
        .into_owned();
    for (id, src, cwd) in [
        ("git-outside", "git_status", outside_str.as_str()),
        ("git-missing", "git_status", nonexistent_str.as_str()),
        ("git-symlink", "git_status", "escape-link"),
        ("git-subrepo", "git_status", "subrepo"),
        ("host-outside", "host_stats", outside_str.as_str()),
    ] {
        let res = upsert_live_panel(&app, "sess-sec01", id, src, Some(cwd)).await;
        assert_eq!(res["result"]["isError"], Value::Bool(false), "upsert {id}");
    }

    let uri = format!(
        "/api/sessions/sess-sec01/panels?cwd={}",
        workspace.display()
    );
    let (st, api_res) = json_request(&app, Method::GET, &uri, None).await;
    assert_eq!(st, StatusCode::OK);
    let panels = api_res["panels"].as_array().expect("panels array");
    let by_id = |id: &str| {
        panels
            .iter()
            .find(|p| p["panel_id"] == json!(id))
            .unwrap_or_else(|| panic!("missing panel {id}"))
    };

    // Outside existing dir & nonexistent dir return empty live_blocks and the EXACT SAME error.
    let p_outside = by_id("git-outside");
    let p_missing = by_id("git-missing");
    assert!(
        p_outside["live_blocks"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert!(
        p_missing["live_blocks"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let err_outside = p_outside["live_error"].as_str().expect("outside error");
    let err_missing = p_missing["live_error"].as_str().expect("missing error");
    assert_eq!(err_outside, err_missing);
    assert!(!err_outside.contains("workspace-outside"));
    assert!(!api_res.to_string().contains("secret-outside.txt"));

    // Symlink escaping workspace is rejected with the same error.
    #[cfg(unix)]
    {
        let p_sym = by_id("git-symlink");
        assert!(p_sym["live_blocks"].as_array().is_none_or(Vec::is_empty));
        assert_eq!(p_sym["live_error"].as_str(), Some(err_outside));
    }

    // host_stats with outside cwd is also blocked.
    let p_host_out = by_id("host-outside");
    assert!(
        p_host_out["live_blocks"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert_eq!(p_host_out["live_error"].as_str(), Some(err_outside));

    // Relative subdirectory inside workspace resolves cleanly and reports git status.
    let p_sub = by_id("git-subrepo");
    assert!(p_sub["live_error"].is_null());
    assert!(
        p_sub["live_blocks"]
            .to_string()
            .contains("inside-marker.txt"),
        "expected subrepo git status in live_blocks, got: {}",
        p_sub["live_blocks"]
    );
}

struct PanelTestWhoIs {
    peers: HashMap<IpAddr, TailscaleWhoIs>,
}

impl WhoIsProvider for PanelTestWhoIs {
    fn self_info(&self) -> BoxFuture<'_, TailscaleSelfInfo> {
        Box::pin(async {
            TailscaleSelfInfo {
                available: true,
                dns_name: Some("host.tail99.ts.net".to_owned()),
                tailnet_suffix: Some("tail99.ts.net".to_owned()),
                user_id: Some(7),
                login_name: Some("owner@example.com".to_owned()),
                tags: vec!["tag:redstart".to_owned()],
            }
        })
    }

    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        let entry = self.peers.get(&ip).cloned();
        Box::pin(async move { entry })
    }
}

fn find_panel<'a>(list: &'a [Value], id: &str) -> &'a Value {
    list.iter()
        .find(|p| p["panel_id"] == json!(id))
        .unwrap_or_else(|| panic!("missing {id}"))
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn panel_routes_enforce_per_source_tailscale_capabilities() {
    let host_peer_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 10));
    let sessions_only_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 11));
    let whois = Arc::new(PanelTestWhoIs {
        peers: HashMap::from([
            (
                host_peer_ip,
                TailscaleWhoIs {
                    stable_id: "nHostPeer".to_owned(),
                    node_name: "peer-host.tail99.ts.net".to_owned(),
                    host_name: "peer-host".to_owned(),
                    user_id: None,
                    login_name: None,
                    display_name: None,
                    tags: vec!["tag:redstart".to_owned()],
                    redstart_grants: Vec::new(),
                },
            ),
            (
                sessions_only_ip,
                TailscaleWhoIs {
                    stable_id: "nSessOnly".to_owned(),
                    node_name: "peer-sess.tail99.ts.net".to_owned(),
                    host_name: "peer-sess".to_owned(),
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
        ]),
    });

    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let handle = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let registry = AgentRegistry::single("mock", "Mock", handle);
    let state = AppState {
        registry,
        token: Some(Arc::new("test-secret".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let ts_cfg = TailscaleAuthConfig {
        mode: TailscaleAuthMode::On,
        provider: whois,
        ..TailscaleAuthConfig::default()
    };
    let app = build_router_with_db_and_auth(state, db, ts_cfg);

    let repo_dir = TempDirGuard::create("rs-panel-sec02");
    init_git_repo(repo_dir.path(), "tracked.txt");

    // Owner creates one panel for each live source.
    for (id, src) in [
        ("p-homelab", "homelab_services"),
        ("p-gpu", "gpu_processes"),
        ("p-git", "git_status"),
        ("p-host", "host_stats"),
        ("p-dag", "run_dag"),
    ] {
        let res = upsert_live_panel(&app, "sess-cap", id, src, None).await;
        assert_eq!(res["result"]["isError"], Value::Bool(false), "upsert {id}");
    }

    let get_as_peer = |peer_ip: IpAddr, uri: String| {
        let app = app.clone();
        async move {
            let mut req = Request::builder()
                .method(Method::GET)
                .uri(&uri)
                .body(Body::empty())
                .expect("req");
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::new(peer_ip, 44321)));
            let resp = app.oneshot(req).await.expect("resp");
            let status = resp.status();
            let bytes = resp.into_body().collect().await.expect("body").to_bytes();
            (status, bytes)
        }
    };

    // 1. HOST_PEER_DEFAULT (`tag:redstart`): lacks HOST_OPS, has SESSIONS + WORKSPACE + FLEET_READ.
    let api_uri = format!(
        "/api/sessions/sess-cap/panels?cwd={}",
        repo_dir.path().display()
    );
    let (st, bytes) = get_as_peer(host_peer_ip, api_uri.clone()).await;
    assert_eq!(st, StatusCode::OK);
    let host_json: Value = serde_json::from_slice(&bytes).expect("json");
    let panels = host_json["panels"].as_array().expect("panels");

    for denied_id in ["p-homelab", "p-gpu"] {
        let p = find_panel(panels, denied_id);
        assert!(p["live_blocks"].as_array().is_none_or(Vec::is_empty));
        assert!(
            p["live_error"]
                .as_str()
                .unwrap_or_default()
                .contains("Insufficient capability"),
            "{denied_id} must be denied without HOST_OPS: {p}"
        );
    }
    for allowed_id in ["p-git", "p-host", "p-dag"] {
        let p = find_panel(panels, allowed_id);
        assert!(
            p["live_error"].is_null(),
            "{allowed_id} should succeed for HOST_PEER_DEFAULT: {p}"
        );
        assert!(
            !p["live_blocks"].as_array().expect("live_blocks").is_empty(),
            "{allowed_id} should resolve live_blocks"
        );
    }

    // Partial HTML route also enforces per-source capabilities for HOST_PEER_DEFAULT.
    let partial_uri = format!(
        "/partials/panels?session_id=sess-cap&cwd={}",
        repo_dir.path().display()
    );
    let (st, partial_bytes) = get_as_peer(host_peer_ip, partial_uri).await;
    assert_eq!(st, StatusCode::OK);
    let partial_html = String::from_utf8(partial_bytes.to_vec()).expect("utf8");
    assert!(partial_html.contains("Insufficient capability for live source `homelab_services`"));
    assert!(partial_html.contains("Insufficient capability for live source `gpu_processes`"));
    assert!(!partial_html.contains("Homelab Services (Live)"));
    assert!(!partial_html.contains("GPU Processes (Live)"));

    // 2. Sessions-only peer: denied HOST_OPS, WORKSPACE, and FLEET_READ; allowed RunDag only.
    let (st, bytes) = get_as_peer(sessions_only_ip, api_uri).await;
    assert_eq!(st, StatusCode::OK);
    let sess_json: Value = serde_json::from_slice(&bytes).expect("json");
    let sess_panels = sess_json["panels"].as_array().expect("panels");
    for denied_id in ["p-homelab", "p-gpu", "p-git", "p-host"] {
        let p = find_panel(sess_panels, denied_id);
        assert!(p["live_blocks"].as_array().is_none_or(Vec::is_empty));
        assert!(
            p["live_error"]
                .as_str()
                .unwrap_or_default()
                .contains("Insufficient capability"),
            "{denied_id} must be denied for sessions-only peer: {p}"
        );
    }
    let p_dag = find_panel(sess_panels, "p-dag");
    assert!(p_dag["live_error"].is_null());
    assert_ne!(p_dag["live_blocks"].as_array().expect("dag").len(), 0);
}
