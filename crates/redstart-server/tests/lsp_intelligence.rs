//! End-to-end integration tests for Host-Side Pooled LSP Code Intelligence using a deterministic
//! mock JSON-RPC 2.0 (`Content-Length`) LSP child server.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use redstart_protocol::lsp::LspSeverity;
use redstart_server::agent::AgentHandle;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::lsp_catalog::LspServerSpec;
use redstart_server::lsp_manager::LspManager;
use redstart_server::lsp_routes::build_router_with_db_auth_and_lsp;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::AppState;
use redstart_server::tailscale_whois::{
    BoxFuture, TailscaleAclGrant, TailscaleSelfInfo, TailscaleWhoIs, WhoIsProvider,
};
use serde_json::{Value, json};
use tower::ServiceExt;

const MOCK_LSP_PY: &str = r#"
import json, os, sys

spawn_log = sys.argv[1] if len(sys.argv) > 1 else None
if spawn_log:
    with open(spawn_log, "a", encoding="utf-8") as f:
        f.write(f"{os.getpid()}\n")

root_uri = ""

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    sys.stdout.buffer.write(header + body)
    sys.stdout.buffer.flush()

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        if b":" in line:
            k, v = line.decode("ascii", "ignore").split(":", 1)
            headers[k.strip().lower()] = v.strip()
    length = int(headers.get("content-length", "0"))
    if length <= 0:
        return None
    raw = sys.stdin.buffer.read(length)
    if len(raw) < length:
        return None
    return json.loads(raw.decode("utf-8"))

def publish_for(uri, text):
    diags = []
    if "BROKEN" in text:
        diags.append({
            "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 10}},
            "severity": 1,
            "code": "E0308",
            "source": "mock-ra",
            "message": "mismatched types: expected `i32`, found `&str`"
        })
    if "WARN" in text:
        diags.append({
            "range": {"start": {"line": 4, "character": 0}, "end": {"line": 4, "character": 6}},
            "severity": 2,
            "code": "unused",
            "source": "mock-ra",
            "message": "unused variable: `tmp`"
        })
    send({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {"uri": uri, "diagnostics": diags}
    })

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        root_uri = params.get("rootUri", "")
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "capabilities": {
                    "textDocumentSync": 1,
                    "hoverProvider": True,
                    "definitionProvider": True,
                    "referencesProvider": True,
                    "documentSymbolProvider": True,
                    "workspaceSymbolProvider": True
                }
            }
        })
    elif method == "initialized":
        send({
            "jsonrpc": "2.0",
            "id": 9001,
            "method": "workspace/configuration",
            "params": {"items": [{"section": "rust-analyzer"}]}
        })
    elif method == "textDocument/didOpen":
        td = params.get("textDocument", {})
        publish_for(td.get("uri", ""), td.get("text", ""))
    elif method == "textDocument/didChange":
        td = params.get("textDocument", {})
        changes = params.get("contentChanges") or []
        text = changes[-1].get("text", "") if changes else ""
        publish_for(td.get("uri", ""), text)
    elif method == "textDocument/hover":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "contents": {"kind": "markdown", "value": "```rust\nfn add(a: i32, b: i32) -> i32\n```"},
                "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}
            }
        })
    elif method == "textDocument/definition":
        uri = params.get("textDocument", {}).get("uri", "")
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": [{
                "targetUri": uri,
                "targetSelectionRange": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 6}}
            }]
        })
    elif method == "textDocument/references":
        uri = params.get("textDocument", {}).get("uri", "")
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": [
                {"uri": uri, "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}},
                {"uri": root_uri + "/src/main.rs", "range": {"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 7}}}
            ]
        })
    elif method == "textDocument/documentSymbol":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": [{
                "name": "Calculator",
                "kind": 23,
                "selectionRange": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 10}},
                "children": [{
                    "name": "add",
                    "kind": 6,
                    "detail": "fn(i32, i32) -> i32",
                    "selectionRange": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}}
                }]
            }]
        })
    elif method == "workspace/symbol":
        q = (params.get("query") or "").lower()
        syms = [
            {"name": "add", "kind": 12, "containerName": "Calculator", "location": {"uri": root_uri + "/src/lib.rs", "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}}}},
            {"name": "subtract", "kind": 12, "containerName": "Calculator", "location": {"uri": root_uri + "/src/lib.rs", "range": {"start": {"line": 5, "character": 4}, "end": {"line": 5, "character": 12}}}}
        ]
        filtered = [s for s in syms if not q or q in s["name"].lower()]
        send({"jsonrpc": "2.0", "id": req_id, "result": filtered})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        break
"#;

static TMP_SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{seq}", std::process::id()));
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

struct LspTestWhoIs {
    peers: HashMap<IpAddr, TailscaleWhoIs>,
}

impl WhoIsProvider for LspTestWhoIs {
    fn whois(&self, ip: IpAddr) -> BoxFuture<'_, Option<TailscaleWhoIs>> {
        let found = self.peers.get(&ip).cloned();
        Box::pin(async move { found })
    }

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
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn write_mock_lsp_script(dir: &Path) -> (PathBuf, PathBuf) {
    let script = dir.join("mock_lsp.py");
    let spawn_log = dir.join("spawns.log");
    std::fs::write(&script, MOCK_LSP_PY).expect("write mock lsp");
    (script, spawn_log)
}

fn mock_lsp_manager(script: PathBuf, spawn_log: PathBuf, max_servers: usize) -> Arc<LspManager> {
    Arc::new(LspManager::with_config(
        max_servers,
        Duration::from_secs(60),
        Arc::new(move |lang, _root| {
            if lang == "rust" {
                Some(LspServerSpec {
                    language: "rust",
                    name: "mock-ra".to_owned(),
                    command: "python3".to_owned(),
                    args: vec![
                        script.to_string_lossy().into_owned(),
                        spawn_log.to_string_lossy().into_owned(),
                    ],
                })
            } else {
                None
            }
        }),
    ))
}

fn create_rust_workspace(dir: &Path, lib_src: &str) {
    std::fs::create_dir_all(dir.join("src")).expect("src dir");
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").expect("Cargo.toml");
    std::fs::write(dir.join("src/lib.rs"), lib_src).expect("lib.rs");
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").expect("main.rs");
}

fn test_registry() -> AgentRegistry {
    let handle = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    AgentRegistry::single("mock", "Mock", handle)
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    peer_ip: Option<IpAddr>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header("authorization", format!("Bearer {tok}"));
    }
    let req_body = if let Some(json_body) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(json_body.to_string())
    } else {
        Body::empty()
    };
    let mut req = builder.body(req_body).expect("req");
    if let Some(ip) = peer_ip {
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(ip, 44321)));
    }
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("read body");
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val)
}

fn mcp_tool_result(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], json!(false), "resp={resp}");
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).expect("parse tool json")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn mcp_http_and_live_panel_lsp_intelligence_end_to_end() {
    let tmp = TempDirGuard::create("rs-lsp-e2e");
    let (script, spawn_log) = write_mock_lsp_script(tmp.path());
    let ws = tmp.path().join("repo");
    create_rust_workspace(
        &ws,
        "fn add(a: i32, b: i32) -> i32 {\n    // BROKEN\n    // WARN\n    a + b\n}\n",
    );

    let lsp = mock_lsp_manager(script, spawn_log, 4);
    let db = ServerDb::open_in_memory().await.expect("mem db");
    let token = "admin-tok";
    let app = build_router_with_db_auth_and_lsp(
        AppState {
            registry: test_registry(),
            token: Some(Arc::new(token.to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
        TailscaleAuthConfig::default(),
        Arc::clone(&lsp),
    );

    // 1. tools/list advertises all 5 LSP tools.
    let (status, list_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tool_names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "lsp_diagnostics",
        "lsp_hover",
        "lsp_definition",
        "lsp_references",
        "lsp_symbols",
    ] {
        assert!(
            tool_names.contains(&expected),
            "missing MCP tool {expected}"
        );
    }

    let cwd_str = ws.to_string_lossy().into_owned();

    // 2. MCP lsp_diagnostics returns both error and warning, and severity filter narrows to error.
    let (_, diag_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "lsp_diagnostics", "arguments": {"cwd": cwd_str, "path": "src/lib.rs"}}
        })),
    )
    .await;
    let diag = mcp_tool_result(&diag_resp);
    assert_eq!(diag["available"], json!(true));
    assert_eq!(diag["total_errors"], json!(1));
    assert_eq!(diag["total_warnings"], json!(1));
    assert_eq!(diag["files"][0]["path"], json!("src/lib.rs"));

    let (_, err_only_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "lsp_diagnostics", "arguments": {"cwd": cwd_str, "path": "src/lib.rs", "severity": "error"}}
        })),
    )
    .await;
    let err_only = mcp_tool_result(&err_only_resp);
    assert_eq!(err_only["total_errors"], json!(1));
    assert_eq!(err_only["total_warnings"], json!(0));

    // 3. MCP hover, definition, references, document symbols, workspace symbols.
    let (_, hover_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": {"name": "lsp_hover", "arguments": {"cwd": cwd_str, "path": "src/lib.rs", "line": 1, "col": 4}}
        })),
    )
    .await;
    let hover = mcp_tool_result(&hover_resp);
    assert_eq!(hover["found"], json!(true));
    assert!(
        hover["hover"]["contents"]
            .as_str()
            .unwrap_or("")
            .contains("fn add")
    );

    let (_, def_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": "lsp_definition", "arguments": {"cwd": cwd_str, "path": "src/lib.rs", "line": 1, "col": 4}}
        })),
    )
    .await;
    let def = mcp_tool_result(&def_resp);
    assert_eq!(def["count"], json!(1));
    assert_eq!(def["locations"][0]["path"], json!("src/lib.rs"));

    let (_, refs_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": {"name": "lsp_references", "arguments": {"cwd": cwd_str, "path": "src/lib.rs", "line": 1, "col": 4}}
        })),
    )
    .await;
    let refs = mcp_tool_result(&refs_resp);
    assert_eq!(refs["count"], json!(2));

    let (_, doc_sym_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "lsp_symbols", "arguments": {"cwd": cwd_str, "path": "src/lib.rs"}}
        })),
    )
    .await;
    let doc_syms = mcp_tool_result(&doc_sym_resp);
    assert_eq!(doc_syms["count"], json!(2));

    let (_, ws_sym_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 8, "method": "tools/call",
            "params": {"name": "lsp_symbols", "arguments": {"cwd": cwd_str, "query": "sub"}}
        })),
    )
    .await;
    let ws_syms = mcp_tool_result(&ws_sym_resp);
    assert_eq!(ws_syms["count"], json!(1));
    assert_eq!(ws_syms["symbols"][0]["name"], json!("subtract"));

    // 4. HTTP /api/workspace/diagnostics and /api/workspace/lsp/status.
    let encoded_cwd = percent_encode_query(&cwd_str);
    let (diag_status, http_diag) = send_json(
        &app,
        Method::GET,
        &format!("/api/workspace/diagnostics?cwd={encoded_cwd}"),
        Some(token),
        None,
        None,
    )
    .await;
    assert_eq!(diag_status, StatusCode::OK);
    assert_eq!(http_diag["total_errors"], json!(1));
    assert_eq!(http_diag["total_warnings"], json!(1));

    let (lsp_st_code, lsp_st) = send_json(
        &app,
        Method::GET,
        &format!("/api/workspace/lsp/status?cwd={encoded_cwd}"),
        Some(token),
        None,
        None,
    )
    .await;
    assert_eq!(lsp_st_code, StatusCode::OK);
    assert_eq!(lsp_st["detected_language"], json!("rust"));
    assert_eq!(lsp_st["available_server"], json!("mock-ra"));
    assert_eq!(lsp_st["active_servers"][0]["alive"], json!(true));

    // 5. Dynamic Agent Panel with live_binding.source = "lsp_diagnostics" resolves live blocks!
    let (_, upsert_resp) = send_json(
        &app,
        Method::POST,
        "/mcp",
        Some(token),
        None,
        Some(json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {
                "name": "upsert_panel",
                "arguments": {
                    "session_id": "sess-lsp",
                    "panel_id": "live-diag",
                    "title": "Compiler Health",
                    "live_binding": { "source": "lsp_diagnostics", "refresh_secs": 15 }
                }
            }
        })),
    )
    .await;
    let _ = mcp_tool_result(&upsert_resp);

    let (panel_status, panels_json) = send_json(
        &app,
        Method::GET,
        &format!("/api/sessions/sess-lsp/panels?cwd={encoded_cwd}"),
        Some(token),
        None,
        None,
    )
    .await;
    assert_eq!(panel_status, StatusCode::OK);
    let live_blocks = panels_json["panels"][0]["live_blocks"]
        .as_array()
        .expect("live_blocks");
    assert_eq!(live_blocks.len(), 2, "expected metrics + diagnostics table");
    assert_eq!(live_blocks[0]["type"], json!("metrics"));
    assert_eq!(live_blocks[0]["items"][0]["value"], json!("1"));
    assert_eq!(live_blocks[1]["type"], json!("table"));

    lsp.shutdown_all().await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn lsp_enforces_workspace_containment_and_capability_auth() {
    let tmp = TempDirGuard::create("rs-lsp-sec");
    let (script, spawn_log) = write_mock_lsp_script(tmp.path());
    let ws = tmp.path().join("repo");
    create_rust_workspace(&ws, "fn main() {}\n");
    let outside = tmp.path().join("secret.rs");
    std::fs::write(&outside, "const SECRET: &str = \"nope\";\n").expect("secret");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, ws.join("src/escape.rs")).expect("symlink");

    let fleet_only_ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 21));
    let whois = Arc::new(LspTestWhoIs {
        peers: HashMap::from([(
            fleet_only_ip,
            TailscaleWhoIs {
                stable_id: "nFleetOnly".to_owned(),
                node_name: "viewer.tail99.ts.net".to_owned(),
                host_name: "viewer".to_owned(),
                user_id: Some(77),
                login_name: Some("viewer@example.com".to_owned()),
                display_name: Some("Viewer".to_owned()),
                tags: Vec::new(),
                redstart_grants: vec![TailscaleAclGrant {
                    role: None,
                    capabilities: vec!["fleet_read".to_owned()],
                }],
            },
        )]),
    });

    let lsp = mock_lsp_manager(script, spawn_log, 2);
    let db = ServerDb::open_in_memory().await.expect("mem db");
    let auth_cfg = TailscaleAuthConfig {
        mode: TailscaleAuthMode::On,
        provider: whois,
        ..TailscaleAuthConfig::default()
    };
    let app = build_router_with_db_auth_and_lsp(
        AppState {
            registry: test_registry(),
            token: Some(Arc::new("admin-tok".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db,
        auth_cfg,
        Arc::clone(&lsp),
    );

    let cwd_str = ws.to_string_lossy().into_owned();
    let encoded_cwd = percent_encode_query(&cwd_str);

    // Peer granted only `fleet_read` (no `workspace`) is rejected on HTTP & MCP LSP routes.
    let (st1, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/workspace/diagnostics?cwd={encoded_cwd}"),
        None,
        Some(fleet_only_ip),
        None,
    )
    .await;
    assert_eq!(st1, StatusCode::FORBIDDEN);

    let (st2, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/workspace/lsp/status?cwd={encoded_cwd}"),
        None,
        Some(fleet_only_ip),
        None,
    )
    .await;
    assert_eq!(st2, StatusCode::FORBIDDEN);

    let (st3, _) = send_json(
        &app,
        Method::POST,
        "/mcp",
        None,
        Some(fleet_only_ip),
        Some(json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "lsp_diagnostics", "arguments": {"cwd": cwd_str}}
        })),
    )
    .await;
    assert_eq!(st3, StatusCode::FORBIDDEN);

    // Path traversal is rejected with 400.
    let (st4, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/workspace/diagnostics?cwd={encoded_cwd}&path=../../etc/passwd"),
        Some("admin-tok"),
        None,
        None,
    )
    .await;
    assert_eq!(st4, StatusCode::BAD_REQUEST);

    // Symlink escape is rejected by MCP lsp_hover.
    #[cfg(unix)]
    {
        let (_, esc_resp) = send_json(
            &app,
            Method::POST,
            "/mcp",
            Some("admin-tok"),
            None,
            Some(json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "lsp_hover", "arguments": {"cwd": cwd_str, "path": "src/escape.rs", "line": 1, "col": 1}}
            })),
        )
        .await;
        assert_eq!(esc_resp["result"]["isError"], json!(true));
    }

    lsp.shutdown_all().await;
}

#[tokio::test]
async fn lsp_manager_single_flight_did_change_and_lru_eviction() {
    let tmp = TempDirGuard::create("rs-lsp-pool");
    let (script, spawn_log) = write_mock_lsp_script(tmp.path());
    let ws1 = tmp.path().join("repo1");
    let ws2 = tmp.path().join("repo2");
    create_rust_workspace(&ws1, "fn a() { /* BROKEN */ }\n");
    create_rust_workspace(&ws2, "fn b() { /* WARN */ }\n");

    let lsp = mock_lsp_manager(script, spawn_log.clone(), 1);

    // 4 concurrent calls on ws1 must spawn exactly 1 LSP child process (single-flight).
    let (r1, r2, r3, r4) = tokio::join!(
        lsp.diagnostics(&ws1, Some("src/lib.rs"), None, None),
        lsp.diagnostics(&ws1, Some("src/lib.rs"), None, None),
        lsp.diagnostics(&ws1, Some("src/lib.rs"), None, None),
        lsp.diagnostics(&ws1, Some("src/lib.rs"), None, None),
    );
    assert_eq!(r1.expect("r1").total_errors, 1);
    assert_eq!(r2.expect("r2").total_errors, 1);
    assert_eq!(r3.expect("r3").total_errors, 1);
    assert_eq!(r4.expect("r4").total_errors, 1);

    let spawn_count = std::fs::read_to_string(&spawn_log)
        .expect("spawn log")
        .lines()
        .count();
    assert_eq!(
        spawn_count, 1,
        "concurrent calls must share one spawned server"
    );

    // Editing file on disk triggers didChange and clears the error.
    std::fs::write(ws1.join("src/lib.rs"), "fn a() -> i32 { 42 }\n").expect("clean edit");
    let clean = lsp
        .diagnostics(&ws1, Some("src/lib.rs"), None, Some(LspSeverity::Error))
        .await
        .expect("clean diag");
    assert_eq!(clean.total_errors, 0);

    // Querying ws2 with max_servers=1 evicts ws1 via LRU.
    let ws2_diag = lsp
        .diagnostics(&ws2, Some("src/lib.rs"), None, None)
        .await
        .expect("ws2 diag");
    assert_eq!(ws2_diag.total_warnings, 1);
    assert!(lsp.workspace_status(&ws1).active_servers.is_empty());
    assert_eq!(lsp.workspace_status(&ws2).active_servers.len(), 1);

    lsp.shutdown_all().await;
}

#[tokio::test]
async fn single_file_diagnostics_sync_error_does_not_leak_other_files() {
    let tmp = TempDirGuard::create("rs-lsp-sync-err");
    let (script, spawn_log) = write_mock_lsp_script(tmp.path());
    let ws = tmp.path().join("repo");
    create_rust_workspace(&ws, "fn broken() { /* BROKEN */ }\n");
    // Non-UTF-8 file triggers a sync_document error.
    std::fs::write(ws.join("src/invalid_utf8.rs"), [0xFFu8, 0xFE, 0x00, 0xFF]).expect("bad utf8");

    let lsp = mock_lsp_manager(script, spawn_log, 2);
    let seeded = lsp
        .diagnostics(&ws, Some("src/lib.rs"), None, None)
        .await
        .expect("seed lib.rs diagnostics");
    assert_eq!(seeded.total_errors, 1);

    let err = lsp
        .diagnostics(&ws, Some("src/invalid_utf8.rs"), None, None)
        .await
        .expect_err("sync failure for explicit file must return error instead of workspace cache");
    assert!(
        err.contains("UTF-8"),
        "expected UTF-8 sync error, got: {err}"
    );

    lsp.shutdown_all().await;
}

const DELAYED_NOISY_LSP_PY: &str = r#"
import json, sys, threading, time

send_lock = threading.Lock()

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    with send_lock:
        sys.stdout.buffer.write(header + body)
        sys.stdout.buffer.flush()

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        if b":" in line:
            k, v = line.decode("ascii", "ignore").split(":", 1)
            headers[k.strip().lower()] = v.strip()
    length = int(headers.get("content-length", "0"))
    if length <= 0:
        return None
    raw = sys.stdin.buffer.read(length)
    if len(raw) < length:
        return None
    return json.loads(raw.decode("utf-8"))

root_uri = ""

def emit_noise_then_target(uri, text):
    # First publish unrelated diagnostics for another file (must NOT satisfy target wait).
    send({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": root_uri + "/src/noise.rs",
            "diagnostics": [{
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                "severity": 2,
                "message": "noise warning"
            }]
        }
    })
    time.sleep(0.1)
    diags = []
    if "BROKEN" in text:
        diags.append({
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}},
            "severity": 1,
            "message": "broken marker"
        })
    send({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {"uri": uri, "diagnostics": diags}
    })

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        root_uri = params.get("rootUri", "")
        send({"jsonrpc": "2.0", "id": req_id, "result": {"capabilities": {"textDocumentSync": 1, "hoverProvider": True}}})
    elif method == "textDocument/didOpen":
        td = params.get("textDocument", {})
        threading.Thread(
            target=emit_noise_then_target,
            args=(td.get("uri", ""), td.get("text", "")),
            daemon=True,
        ).start()
    elif method == "textDocument/didChange":
        td = params.get("textDocument", {})
        changes = params.get("contentChanges") or []
        text = changes[-1].get("text", "") if changes else ""
        # Publish asynchronously so an immediate hover replies BEFORE post-edit diagnostics arrive.
        threading.Thread(
            target=emit_noise_then_target,
            args=(td.get("uri", ""), text),
            daemon=True,
        ).start()
    elif method == "textDocument/hover":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"contents": "ok"}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        break
"#;

#[tokio::test]
async fn diagnostics_waits_for_target_file_despite_cross_file_publish_and_prior_hover_sync() {
    let tmp = TempDirGuard::create("rs-lsp-freshness");
    let script = tmp.path().join("delayed_lsp.py");
    std::fs::write(&script, DELAYED_NOISY_LSP_PY).expect("write delayed lsp");
    let ws = tmp.path().join("repo");
    create_rust_workspace(&ws, "fn a() { /* BROKEN */ }\n");

    let script_clone = script.clone();
    let lsp = Arc::new(LspManager::with_config(
        2,
        Duration::from_secs(60),
        Arc::new(move |lang, _| {
            (lang == "rust").then(|| LspServerSpec {
                language: "rust",
                name: "delayed-ra".to_owned(),
                command: "python3".to_owned(),
                args: vec![script_clone.to_string_lossy().into_owned()],
            })
        }),
    ));

    // Initial diagnostics must ignore noise.rs notification and wait for src/lib.rs error.
    let initial = lsp
        .diagnostics(&ws, Some("src/lib.rs"), None, None)
        .await
        .expect("initial diag");
    assert_eq!(initial.total_errors, 1);

    // Edit file cleanly, trigger sync via hover first, then query diagnostics immediately.
    std::fs::write(ws.join("src/lib.rs"), "fn a() -> i32 { 7 }\n").expect("clean edit");
    let hover = lsp
        .hover(&ws, "src/lib.rs", 1, 1)
        .await
        .expect("hover after edit");
    assert!(hover.is_some());

    let after = lsp
        .diagnostics(&ws, Some("src/lib.rs"), None, None)
        .await
        .expect("post-edit diag");
    assert_eq!(
        after.total_errors, 0,
        "diagnostics must wait for post-edit publish even after hover already synced document"
    );

    lsp.shutdown_all().await;
}

#[cfg(unix)]
const PROCESS_GROUP_LSP_PY: &str = r#"
import json, os, subprocess, sys, time

pid_file = sys.argv[1]
init_delay = float(sys.argv[2]) if len(sys.argv) > 2 else 0.0
child = subprocess.Popen(["sleep", "60"])
with open(pid_file, "w", encoding="utf-8") as f:
    f.write(f"{os.getpid()}\n{child.pid}\n")

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    sys.stdout.buffer.write(header + body)
    sys.stdout.buffer.flush()

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        if b":" in line:
            k, v = line.decode("ascii", "ignore").split(":", 1)
            headers[k.strip().lower()] = v.strip()
    length = int(headers.get("content-length", "0"))
    if length <= 0:
        return None
    raw = sys.stdin.buffer.read(length)
    if len(raw) < length:
        return None
    return json.loads(raw.decode("utf-8"))

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        if init_delay > 0:
            time.sleep(init_delay)
        send({"jsonrpc": "2.0", "id": req_id, "result": {"capabilities": {"textDocumentSync": 1}}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        # Deliberately exit WITHOUT terminating grandchild to verify host process-group cleanup.
        break
"#;

#[cfg(unix)]
fn unix_pid_alive(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let status_path = format!("/proc/{pid}/status");
        if let Ok(contents) = std::fs::read_to_string(&status_path) {
            for line in contents.lines() {
                if let Some(state) = line.strip_prefix("State:") {
                    return !state.trim_start().starts_with('Z');
                }
            }
            return true;
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        rustix::process::Pid::from_raw(pid)
            .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
    }
}

#[cfg(unix)]
async fn wait_for_pids_gone(pids: &[i32], timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if pids.iter().all(|&pid| !unix_pid_alive(pid)) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected PIDs {pids:?} to terminate within {timeout:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_lsp_manager_reaps_child_and_process_group_grandchild() {
    let tmp = TempDirGuard::create("rs-lsp-drop-pgid");
    let script = tmp.path().join("pgid_lsp.py");
    let pid_file = tmp.path().join("pids.txt");
    std::fs::write(&script, PROCESS_GROUP_LSP_PY).expect("write pgid lsp");
    let ws = tmp.path().join("repo");
    create_rust_workspace(&ws, "fn main() {}\n");

    let script_clone = script.clone();
    let pid_file_clone = pid_file.clone();
    let lsp = LspManager::with_config(
        2,
        Duration::from_secs(600),
        Arc::new(move |lang, _| {
            (lang == "rust").then(|| LspServerSpec {
                language: "rust",
                name: "pgid-ra".to_owned(),
                command: "python3".to_owned(),
                args: vec![
                    script_clone.to_string_lossy().into_owned(),
                    pid_file_clone.to_string_lossy().into_owned(),
                ],
            })
        }),
    );

    let snap = lsp
        .diagnostics(&ws, Some("src/lib.rs"), None, None)
        .await
        .expect("spawn pgid lsp");
    assert!(snap.available);

    let pids: Vec<i32> = std::fs::read_to_string(&pid_file)
        .expect("read pid file")
        .lines()
        .filter_map(|l| l.trim().parse::<i32>().ok())
        .collect();
    assert_eq!(pids.len(), 2, "expected child and grandchild PIDs");

    // Drop LspManager WITHOUT calling shutdown_all(): sweeper must not retain PoolState,
    // and both child and grandchild must be terminated via process-group cleanup.
    drop(lsp);
    wait_for_pids_gone(&pids, Duration::from_secs(4)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_all_racing_with_slow_spawn_leaves_no_orphaned_server() {
    let tmp = TempDirGuard::create("rs-lsp-shutdown-race");
    let script = tmp.path().join("slow_init_lsp.py");
    let pid_file = tmp.path().join("pids.txt");
    std::fs::write(&script, PROCESS_GROUP_LSP_PY).expect("write slow lsp");
    let ws = tmp.path().join("repo");
    create_rust_workspace(&ws, "fn main() {}\n");

    let script_clone = script.clone();
    let pid_file_clone = pid_file.clone();
    let lsp = Arc::new(LspManager::with_config(
        2,
        Duration::from_secs(600),
        Arc::new(move |lang, _| {
            (lang == "rust").then(|| LspServerSpec {
                language: "rust",
                name: "slow-ra".to_owned(),
                command: "python3".to_owned(),
                args: vec![
                    script_clone.to_string_lossy().into_owned(),
                    pid_file_clone.to_string_lossy().into_owned(),
                    "0.25".to_owned(),
                ],
            })
        }),
    ));

    let lsp_spawn = Arc::clone(&lsp);
    let ws_spawn = ws.clone();
    let spawn_task = tokio::spawn(async move {
        lsp_spawn
            .diagnostics(&ws_spawn, Some("src/lib.rs"), None, None)
            .await
    });

    // Wait deterministically until the child process has started and written its PIDs.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    let pids = loop {
        if let Ok(raw) = std::fs::read_to_string(&pid_file) {
            let parsed: Vec<i32> = raw
                .lines()
                .filter_map(|l| l.trim().parse::<i32>().ok())
                .collect();
            if parsed.len() == 2 {
                break parsed;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for slow LSP spawn"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    // Trigger shutdown_all while initialize is still in flight.
    lsp.shutdown_all().await;
    let res = spawn_task.await.expect("join spawn task").expect("diag ok");
    assert!(
        !res.available,
        "diagnostics during shutdown_all must report unavailable"
    );
    assert!(
        lsp.workspace_status(&ws).active_servers.is_empty(),
        "pool must remain empty after shutdown_all"
    );
    wait_for_pids_gone(&pids, Duration::from_secs(4)).await;
}
