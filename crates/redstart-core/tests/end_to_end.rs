use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use redstart_core::{RedstartClient, RedstartEvent, RedstartEventListener, parse_pairing_uri};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use tokio::net::TcpListener;

struct RecordingListener {
    events: Arc<Mutex<Vec<RedstartEvent>>>,
}

impl RedstartEventListener for RecordingListener {
    fn on_event(&self, event: RedstartEvent) {
        self.events.lock().expect("lock events").push(event);
    }
}

#[test]
fn parses_pairing_uri_across_uniffi_export() {
    let parsed = parse_pairing_uri(
        "redstart://connect?url=wss%3A%2F%2Fmy-host.ts.net%2Facp&name=my-host&cwd=%2Frepos",
    )
    .expect("valid pairing uri");
    assert_eq!(parsed.url, "wss://my-host.ts.net/acp");
    assert_eq!(parsed.name.as_deref(), Some("my-host"));
    assert_eq!(parsed.cwd.as_deref(), Some("/repos"));
}

const MOCK_ACP_SCRIPT: &str = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "Mock ACP", "version": "0.2.0"}
            }
        }), flush=True)
    elif method == "session/list":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessions": [{"sessionId": "sess-1", "title": "Blog work", "cwd": "/repos"}]
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-42"}
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [{"name": "/plan", "description": "Create a plan"}]
                }
            }
        }), flush=True)
    elif method == "session/prompt":
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "plan",
                    "entries": [{"content": "Run tests", "status": "in_progress"}]
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-1",
                    "title": "cargo test",
                    "kind": "execute",
                    "status": "in_progress"
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": 777,
            "method": "session/request_permission",
            "params": {
                "sessionId": "sess-42",
                "toolCall": {"title": "Run cargo test"},
                "options": [{"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"}]
            }
        }), flush=True)
        perm_reply = json.loads(sys.stdin.readline())
        assert perm_reply["id"] == 777
        assert perm_reply["result"]["outcome"]["optionId"] == "allow_once"
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-42",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "All tests passed!"}
                }
            }
        }), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }), flush=True)
"#;

#[tokio::test]
async fn client_handles_sessions_tools_plans_commands_and_permissions() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), MOCK_ACP_SCRIPT.to_owned()],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("mock", "Mock ACP", agent.clone()),
        token: Some(Arc::new("top-secret".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        Some("top-secret".to_owned()),
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );

    client.connect().await.expect("connect");
    client.send_ping().await.expect("ping");
    let _ = client.initialize().await.expect("initialize");

    let sessions = client.list_sessions_parsed().await.expect("list sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "sess-1");

    let session_id = client
        .new_session("/repos".to_owned())
        .await
        .expect("new_session");
    assert_eq!(session_id, "sess-42");

    // Kick off prompt concurrently and reply to permission request when it arrives.
    let client_for_prompt = Arc::clone(&client);
    let prompt_task = tokio::spawn(async move {
        client_for_prompt
            .send_prompt(session_id, "run tests".to_owned())
            .await
    });

    // Wait briefly for PermissionRequest event, then approve it.
    let mut approved = false;
    for _ in 0..40 {
        let maybe_req_id = {
            let guard = events.lock().expect("lock");
            guard.iter().find_map(|e| match e {
                RedstartEvent::PermissionRequest { request_id, .. } => Some(*request_id),
                _ => None,
            })
        };
        if let Some(req_id) = maybe_req_id {
            client
                .respond_permission(req_id, Some("allow_once".to_owned()))
                .await
                .expect("respond permission");
            approved = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(approved, "should have received permission request");

    let _ = prompt_task.await.expect("join").expect("prompt ok");
    client
        .cancel_turn("sess-42".to_owned())
        .await
        .expect("cancel");

    client.disconnect().await;
    agent.shutdown();

    let recorded = events.lock().expect("events");
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::AvailableCommands { commands, .. }
        if commands.iter().any(|c| c.name == "/plan")
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::PlanUpdate { steps, .. }
        if steps.len() == 1 && steps[0].content == "Run tests"
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::ToolCall { tool_call_id, title, .. }
        if tool_call_id == "tc-1" && title == "cargo test"
    )));
    assert!(recorded.iter().any(|e| matches!(
        e,
        RedstartEvent::TextDelta { text, .. } if text == "All tests passed!"
    )));
}

const STRICT_INIT_ACP_SCRIPT: &str = r#"
import sys, json
initialized = False
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        if initialized:
            print(json.dumps({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32000, "message": "already initialized"}
            }), flush=True)
        else:
            initialized = True
            print(json.dumps({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": {"name": "Strict ACP", "version": "1.0.0"}
                }
            }), flush=True)
"#;

#[tokio::test]
async fn server_caches_initialize_for_strict_single_init_agents() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            STRICT_INIT_ACP_SCRIPT.to_owned(),
        ],
        None,
    );

    let state = AppState {
        registry: AgentRegistry::single("strict", "Strict ACP", agent.clone()),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    // First client initializes the strict agent.
    let events1 = Arc::new(Mutex::new(Vec::new()));
    let client1 = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events1),
        }),
    );
    client1.connect().await.expect("client1 connect");
    let info1 = client1.initialize().await.expect("client1 initialize");
    assert!(info1.contains("Strict ACP"));
    client1.disconnect().await;

    // Second client reconnects and calls initialize again; server serves cached result
    // without re-sending initialize to the strict child process.
    let events2 = Arc::new(Mutex::new(Vec::new()));
    let client2 = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events2),
        }),
    );
    client2.connect().await.expect("client2 connect");
    let info2 = client2.initialize().await.expect("client2 initialize");
    assert!(info2.contains("Strict ACP"));
    assert!(info2.contains("1.0.0"));

    client2.disconnect().await;
    agent.shutdown();
}

const HANGING_PROMPT_ACP_SCRIPT: &str = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": msg["id"],
            "result": {"protocolVersion": 1, "agentInfo": {"name": "Slow", "version": "1.0"}}
        }), flush=True)
    # Intentionally never reply to session/new so caller stays in-flight
"#;

#[tokio::test]
async fn disconnect_unblocks_inflight_rpc_without_deadlock() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            HANGING_PROMPT_ACP_SCRIPT.to_owned(),
        ],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("slow", "Slow", agent.clone()),
        token: None,
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        None,
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");
    let _ = client.initialize().await.expect("initialize");

    let client_for_rpc = Arc::clone(&client);
    let rpc_task = tokio::spawn(async move { client_for_rpc.new_session("/tmp".to_owned()).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    client.disconnect().await;

    let res = tokio::time::timeout(std::time::Duration::from_secs(2), rpc_task)
        .await
        .expect("in-flight RPC must not deadlock after disconnect")
        .expect("join rpc task");
    assert!(res.is_err());

    agent.shutdown();
}

#[tokio::test]
async fn refuses_bearer_token_over_cleartext_non_loopback_ws() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        "ws://example.com:9123/acp".to_owned(),
        Some("super-secret-token".to_owned()),
        Box::new(RecordingListener { events }),
    );
    let err = client
        .connect()
        .await
        .expect_err("must refuse cleartext ws:// token to non-loopback host");
    assert!(err.to_string().contains("unencrypted ws://"));
}

async fn raw_http(addr: std::net::SocketAddr, request: &str) -> String {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    stream.flush().await.expect("flush request");
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let wait = if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            Duration::from_millis(50)
        } else {
            Duration::from_secs(15)
        };
        match tokio::time::timeout(wait, stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
            Ok(Err(err)) => panic!("read response: {err}"),
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn server_enforces_auth_on_pair_mcp_and_ws_origin() {
    use redstart_protocol::PairingUri;

    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            STRICT_INIT_ACP_SCRIPT.to_owned(),
        ],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("strict", "Strict", agent.clone()),
        token: Some(Arc::new("top-secret".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: Some(PairingUri {
            url: "wss://box.ts.net/acp".to_owned(),
            name: Some("box".to_owned()),
            cwd: Some("/tmp".to_owned()),
            token: Some("top-secret".to_owned()),
            host_id: Some("rs-box-test".to_owned()),
        }),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    // 1. /pair and /pair.svg MUST require auth when token is configured.
    let resp = raw_http(
        addr,
        "GET /pair HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 401"),
        "expected 401 on /pair, got: {resp}"
    );

    let resp = raw_http(
        addr,
        "GET /pair.svg HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 401"),
        "expected 401 on /pair.svg, got: {resp}"
    );

    let resp = raw_http(
        addr,
        "GET /pair HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer top-secret\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 200"),
        "expected 200 on auth /pair, got: {resp}"
    );
    assert!(
        resp.to_ascii_lowercase()
            .contains("cache-control: no-store")
    );

    // 2. /mcp rejects Host spoofing (`localhost.attacker.tld`), browser Origin, and proxy headers.
    let mcp_body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let len = mcp_body.len();
    let resp = raw_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost.attacker.tld\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{mcp_body}"
        ),
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 401"),
        "expected 401 on spoofed host, got: {resp}"
    );

    let resp = raw_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{mcp_body}",
            addr.port()
        ),
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 403"),
        "expected 403 on cross-origin /mcp, got: {resp}"
    );

    let resp = raw_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Forwarded-For: 100.64.0.2\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{mcp_body}",
            addr.port()
        ),
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 401"),
        "expected 401 on proxied /mcp, got: {resp}"
    );

    // Direct local agent without Origin/proxy headers succeeds.
    let resp = raw_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{mcp_body}",
            addr.port()
        ),
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 200"),
        "expected 200 on local /mcp, got: {resp}"
    );

    // 3. Cross-origin WebSocket upgrade (CSWSH) must be rejected with 403.
    let resp = raw_http(
        addr,
        &format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nAuthorization: Bearer top-secret\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(
        resp.starts_with("HTTP/1.1 403"),
        "expected 403 on cross-origin WS, got: {resp}"
    );

    agent.shutdown();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn server_serves_fingerprinted_assets_and_htmx_partials() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec![
            "-u".to_owned(),
            "-c".to_owned(),
            STRICT_INIT_ACP_SCRIPT.to_owned(),
        ],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("strict", "Strict", agent.clone()),
        token: Some(Arc::new("secret-token".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    // 1. Unauthenticated /ui shows the Unlock screen (with fingerprinted CSS, no app scripts).
    let unlock_resp = raw_http(
        addr,
        "GET /ui HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(unlock_resp.starts_with("HTTP/1.1 200"));
    assert!(unlock_resp.contains("Unlock Redstart"));
    let urls = redstart_server::web_assets::urls("");
    assert!(unlock_resp.contains(&urls.web_css));
    assert!(unlock_resp.contains(&urls.pico_css));

    // 1b. Visiting /ui?token=<valid> sets an HMAC-signed HttpOnly session cookie (never raw token)
    // and 303-redirects cleanly.
    let exchange_resp = raw_http(
        addr,
        "GET /ui?token=secret-token HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(exchange_resp.starts_with("HTTP/1.1 303"));
    assert!(exchange_resp.contains("HttpOnly"));
    assert!(!exchange_resp.contains("redstart_session=secret-token"));
    let cookie_pair = exchange_resp
        .lines()
        .find_map(|line| {
            let lower = line.to_ascii_lowercase();
            lower.starts_with("set-cookie:").then(|| {
                line.split_once(':')
                    .map_or_default(|(_, v)| v.trim().split(';').next().unwrap_or("").to_owned())
            })
        })
        .expect("expected Set-Cookie header");
    assert!(cookie_pair.starts_with("redstart_session=v1."));

    // 1c. Authenticated /ui via signed session cookie renders the full Web UI with all assets.
    let ui_resp = raw_http(
        addr,
        &format!(
            "GET /ui HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: {cookie_pair}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(ui_resp.starts_with("HTTP/1.1 200"));
    assert!(ui_resp.contains(&urls.web_css));
    assert!(ui_resp.contains(&urls.pico_css));
    assert!(ui_resp.contains(&urls.htmx_js));
    assert!(ui_resp.contains(&urls.entry_module_js));
    for script in &urls.ts_module_scripts {
        assert!(
            ui_resp.contains(script),
            "missing TS module script {script}"
        );
    }

    // 1d. Cross-port same-site CSRF POST with session cookie is blocked with 403 Forbidden.
    let csrf_resp = raw_http(
        addr,
        &format!(
            "POST /partials/schedules HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:3000\r\nSec-Fetch-Site: same-site\r\nCookie: {cookie_pair}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            addr.port()
        ),
    )
    .await;
    assert!(
        csrf_resp.starts_with("HTTP/1.1 403"),
        "expected 403 for cross-port CSRF, got: {csrf_resp}"
    );

    // 2. Fingerprinted CSS/JS assets are served with immutable cache headers; unknown returns 404.
    let css_resp = raw_http(
        addr,
        &format!(
            "GET {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            urls.web_css
        ),
    )
    .await;
    assert!(css_resp.starts_with("HTTP/1.1 200"));
    assert!(
        css_resp
            .to_ascii_lowercase()
            .contains("cache-control: public, max-age=31536000, immutable")
    );

    let missing_resp = raw_http(
        addr,
        "GET /assets/nonexistent.000000000000.js HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(missing_resp.starts_with("HTTP/1.1 404"));

    // 3. HTMX partials require auth and render Maud HTML + OOB swaps.
    let unauth_host = raw_http(
        addr,
        "GET /partials/host HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(unauth_host.starts_with("HTTP/1.1 401"));

    let host_resp = raw_http(
        addr,
        "GET /partials/host HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-token\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        host_resp.starts_with("HTTP/1.1 200"),
        "expected 200 on /partials/host, got: {host_resp}"
    );
    assert!(host_resp.contains("rs-stat-card"));

    let isolated_dir =
        std::env::temp_dir().join(format!("redstart-e2e-partials-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&isolated_dir);
    let cwd_param = isolated_dir.to_string_lossy();
    let git_resp = raw_http(
        addr,
        &format!(
            "GET /partials/git-changes?cwd={cwd_param} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-token\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(
        git_resp.starts_with("HTTP/1.1 200"),
        "expected 200 on /partials/git-changes, got: {git_resp}"
    );
    assert!(git_resp.contains(r#"id="rs-branch-pill""#));
    assert!(git_resp.contains(r#"hx-swap-oob="outerHTML""#));

    let dirs_resp = raw_http(
        addr,
        &format!(
            "GET /partials/dirs?cwd={cwd_param} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-token\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(
        dirs_resp.starts_with("HTTP/1.1 200"),
        "expected 200 on /partials/dirs, got: {dirs_resp}"
    );
    assert!(dirs_resp.contains(r#"id="rs-dir-current""#));

    let _ = std::fs::remove_dir_all(&isolated_dir);
    agent.shutdown();
}

#[tokio::test]
async fn server_handshake_advertised_on_initialize_and_authenticated_healthz() {
    let agent = AgentHandle::spawn(
        "python3".to_owned(),
        vec!["-u".to_owned(), "-c".to_owned(), MOCK_ACP_SCRIPT.to_owned()],
        None,
    );
    let state = AppState {
        registry: AgentRegistry::single("mock", "Mock", agent.clone()),
        token: Some(Arc::new("handshake-secret".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let db = ServerDb::open_in_memory().await.expect("test db");
    tokio::spawn(async move {
        let _ = axum::serve(listener, build_router_with_db(state, db)).await;
    });

    // 1. Unauthenticated /healthz must omit version/capabilities/host_os metadata.
    let unauth = raw_http(
        addr,
        "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(unauth.starts_with("HTTP/1.1 200"));
    let unauth_body = unauth.split("\r\n\r\n").nth(1).unwrap_or("");
    assert!(!unauth_body.contains("server_version"));
    assert!(!unauth_body.contains("api_version"));
    assert!(!unauth_body.contains("host_os"));

    // 2. Authenticated /healthz advertises version/API/capabilities/host_os and evaluates compatible.
    let auth = raw_http(
        addr,
        "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer handshake-secret\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(auth.starts_with("HTTP/1.1 200"));
    let auth_body = auth.split("\r\n\r\n").nth(1).unwrap_or("");
    let health_report =
        redstart_core::evaluate_healthz_compatibility(auth_body).expect("parsed healthz handshake");
    assert_eq!(
        health_report.compatibility,
        redstart_core::ServerCompatibilityKind::Compatible
    );
    assert_eq!(health_report.server_api_version, 1);
    assert!(
        health_report
            .capabilities
            .iter()
            .any(|c| c == "version_handshake")
    );
    assert!(health_report.host_os.is_some());

    // 3. WebSocket initialize emits ServerHandshakeUpdated with Compatible status.
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = RedstartClient::new(
        format!("ws://{addr}/acp"),
        Some("handshake-secret".to_owned()),
        Box::new(RecordingListener {
            events: Arc::clone(&events),
        }),
    );
    client.connect().await.expect("connect");
    let _ = client.initialize().await.expect("initialize");

    let hs = {
        let recorded = events.lock().expect("events lock");
        recorded
            .iter()
            .find_map(|ev| match ev {
                RedstartEvent::ServerHandshakeUpdated { handshake } => Some(handshake.clone()),
                _ => None,
            })
            .expect("ServerHandshakeUpdated must be emitted on initialize")
    };
    assert_eq!(
        hs.compatibility,
        redstart_core::ServerCompatibilityKind::Compatible
    );
    assert_eq!(
        hs.server_version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(hs.server_api_version, 1);
    assert_eq!(hs.min_client_api_version, 1);
    assert!(!hs.legacy_unversioned);
    assert!(hs.capabilities.iter().any(|c| c == "version_handshake"));

    client.disconnect().await;
    agent.shutdown();
}
