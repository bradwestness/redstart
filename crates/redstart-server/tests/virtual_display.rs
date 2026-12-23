//! End-to-end integration tests for Redstart's Sandboxed Virtual Browser Viewport,
//! E2EE `/ws/vdisplay` live stream, `CapabilitySet::DESKTOP` authorization, opt-in
//! `--enable-computer-use` guarding, `file://` URL blocking, and human-takeover locks.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use futures_util::{SinkExt, StreamExt};
use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayInputEvent, DisplayPointerAction, MouseButton, VirtualDisplayFrame,
    VirtualDisplayHandshakeKeypair, VirtualDisplayRole, VirtualDisplayServerHello,
};
use redstart_server::auth::{CapabilitySet, TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::auth_types::required_capability_for_mcp_payload;
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::AppState;
use redstart_server::vdisplay_backend::MockVirtualDisplayBackend;
use redstart_server::vdisplay_manager::VirtualDisplayManager;
use redstart_server::vdisplay_routes::build_router_with_db_auth_and_vdisplay;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMsg;

async fn spawn_test_server(
    computer_use_enabled: bool,
) -> (
    SocketAddr,
    Arc<MockVirtualDisplayBackend>,
    Arc<VirtualDisplayManager>,
) {
    redstart_server::install_rustls_provider();
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "dummy".to_owned(),
            label: "Dummy".to_owned(),
            command: "true".to_owned(),
            args: vec![],
            cwd: None,
        }],
        false,
        None,
    );
    let app_state = AppState {
        registry,
        token: Some(Arc::new("test-secret-token".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let mock = Arc::new(MockVirtualDisplayBackend::new());
    let mgr = VirtualDisplayManager::with_backend(Arc::clone(&mock) as _, computer_use_enabled);
    let auth_cfg = TailscaleAuthConfig {
        mode: TailscaleAuthMode::Off,
        ..TailscaleAuthConfig::default()
    };
    let router = build_router_with_db_auth_and_vdisplay(app_state, db, auth_cfg, Arc::clone(&mgr));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, mock, mgr)
}

#[tokio::test]
async fn computer_use_is_disabled_by_default_and_blocks_mcp_tools() {
    let (addr, _mock, mgr) = spawn_test_server(false).await;
    let client = reqwest::Client::new();

    // tools/list must NOT advertise desktop_* when computer use is disabled.
    let list_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .send()
        .await
        .expect("tools/list")
        .json()
        .await
        .expect("json");
    let tools = list_resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .expect("tools array");
    assert!(
        !tools
            .iter()
            .any(|t| t.get("name").and_then(Value::as_str) == Some("desktop_open_url")),
        "desktop_* tools must not be listed when --enable-computer-use is false"
    );

    // Direct tool call must return isError=true.
    let call_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "desktop_open_url",
                "arguments": { "url": "https://example.com" }
            }
        }))
        .send()
        .await
        .expect("tools/call")
        .json()
        .await
        .expect("json");
    assert_eq!(call_resp.pointer("/result/isError"), Some(&json!(true)));
    mgr.shutdown_all().await;
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn e2ee_stream_human_takeover_blocks_agent_mutations_and_rejects_file_urls() {
    let (addr, mock, mgr) = spawn_test_server(true).await;
    let client = reqwest::Client::new();

    // 1. Agent opens a sandboxed URL via MCP (succeeds when computer use enabled).
    let open_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "desktop_open_url",
                "arguments": { "url": "https://example.com/dashboard" }
            }
        }))
        .send()
        .await
        .expect("open")
        .json()
        .await
        .expect("json");
    assert_eq!(open_resp.pointer("/result/isError"), Some(&json!(false)));
    let summary_text = open_resp
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .expect("summary text");
    let summary: Value = serde_json::from_str(summary_text).expect("summary json");
    let display_id = summary
        .get("id")
        .and_then(Value::as_str)
        .expect("display id")
        .to_owned();

    // 2. Agent attempting file:///etc/passwd must be rejected.
    let bad_url: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "desktop_open_url",
                "arguments": { "display_id": display_id, "url": "file:///etc/passwd" }
            }
        }))
        .send()
        .await
        .expect("bad url")
        .json()
        .await
        .expect("json");
    assert_eq!(bad_url.pointer("/result/isError"), Some(&json!(true)));

    // 3. Connect an E2EE WebSocket viewer to /ws/vdisplay.
    let ws_url = format!("ws://{addr}/ws/vdisplay?token=test-secret-token");
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("ws connect");
    let client_kp = VirtualDisplayHandshakeKeypair::generate().expect("kp");
    let client_hello = client_kp.build_client_hello(display_id.clone(), Some(10), Some(75));
    ws.send(WsMsg::Text(
        serde_json::to_string(&client_hello).unwrap().into(),
    ))
    .await
    .expect("send hello");

    let server_hello_msg = ws.next().await.expect("server hello").expect("ok");
    let WsMsg::Text(hello_txt) = server_hello_msg else {
        panic!("expected text server_hello");
    };
    let server_hello: VirtualDisplayServerHello =
        serde_json::from_str(&hello_txt).expect("parse server_hello");
    let (mut cipher, fp) = client_kp
        .finish(
            VirtualDisplayRole::Client,
            &server_hello.pub_key,
            &server_hello.salt,
        )
        .expect("finish ecdh");
    assert_eq!(fp, server_hello.fingerprint);

    // Expect initial encrypted video frame.
    let first_bin = ws.next().await.expect("first frame").expect("ok");
    let WsMsg::Binary(raw) = first_bin else {
        panic!("expected binary video frame");
    };
    let decoded = cipher.open_frame(&raw).expect("decrypt video frame");
    assert!(matches!(decoded, VirtualDisplayFrame::VideoFrame { .. }));

    // 4. Agent clicks while in AgentAutonomous -> viewer receives encrypted Reticle + VideoFrame.
    let click_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "desktop_click",
                "arguments": { "display_id": display_id, "x": 420.0, "y": 190.0, "label": "Sign in" }
            }
        }))
        .send()
        .await
        .expect("click")
        .json()
        .await
        .expect("json");
    assert_eq!(click_resp.pointer("/result/isError"), Some(&json!(false)));

    let mut saw_reticle = false;
    for _ in 0..6 {
        if let Ok(Some(Ok(WsMsg::Binary(bin)))) =
            tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await
            && let Ok(VirtualDisplayFrame::Reticle(r)) = cipher.open_frame(&bin)
        {
            assert_eq!(r.action, "click");
            assert_eq!(r.label.as_deref(), Some("Sign in"));
            saw_reticle = true;
            break;
        }
    }
    assert!(saw_reticle, "viewer must receive encrypted agent reticle");

    // 5. Human sends 1-tap Take Control over E2EE WebSocket.
    let wire_ctrl = cipher
        .seal_frame(&VirtualDisplayFrame::Control {
            mode: DisplayControlMode::HumanControl,
        })
        .expect("seal control");
    ws.send(WsMsg::Binary(wire_ctrl.into()))
        .await
        .expect("send control");

    // Wait for State confirmation showing HumanControl.
    let mut confirmed_human = false;
    for _ in 0..8 {
        if let Ok(Some(Ok(WsMsg::Binary(bin)))) =
            tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await
            && let Ok(VirtualDisplayFrame::State { summary }) = cipher.open_frame(&bin)
            && summary.control_mode == DisplayControlMode::HumanControl
        {
            confirmed_human = true;
            break;
        }
    }
    assert!(
        confirmed_human,
        "server must confirm HumanControl transition"
    );

    // 6. Agent click MUST now be blocked while HumanControl is active!
    let blocked_click: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "desktop_click",
                "arguments": { "display_id": display_id, "x": 10.0, "y": 10.0 }
            }
        }))
        .send()
        .await
        .expect("blocked click")
        .json()
        .await
        .expect("json");
    assert_eq!(blocked_click.pointer("/result/isError"), Some(&json!(true)));

    // 7. Human click succeeds over E2EE WebSocket while in HumanControl!
    let wire_click = cipher
        .seal_frame(&VirtualDisplayFrame::Input(DisplayInputEvent::Pointer {
            action: DisplayPointerAction::Click,
            x: 300.0,
            y: 250.0,
            button: MouseButton::Left,
        }))
        .expect("seal click");
    ws.send(WsMsg::Binary(wire_click.into()))
        .await
        .expect("send human click");

    // Wait for resulting mock VideoFrame confirming input was dispatched.
    let mut saw_human_frame = false;
    for _ in 0..6 {
        if let Ok(Some(Ok(WsMsg::Binary(bin)))) =
            tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await
            && let Ok(VirtualDisplayFrame::VideoFrame { .. }) = cipher.open_frame(&bin)
        {
            saw_human_frame = true;
            break;
        }
    }
    assert!(
        saw_human_frame,
        "human click must produce updated viewport frame"
    );
    assert!(
        mock.events().iter().any(|e| e.contains("300.0")),
        "mock backend must have recorded human click"
    );

    // 8. desktop_screenshot returns native MCP multimodal [text metadata, image] content blocks.
    let shot: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "desktop_screenshot",
                "arguments": { "display_id": display_id }
            }
        }))
        .send()
        .await
        .expect("screenshot")
        .json()
        .await
        .expect("json");
    assert_eq!(shot.pointer("/result/isError"), Some(&json!(false)));
    let content = shot
        .pointer("/result/content")
        .and_then(Value::as_array)
        .expect("content array");
    assert_eq!(content.len(), 2, "expected [text, image] content blocks");
    assert_eq!(content[0]["type"], "text");
    let meta_text = content[0]["text"].as_str().expect("meta json");
    let meta_json: Value = serde_json::from_str(meta_text).expect("valid meta json");
    assert!(
        meta_json.get("image_base64").is_none(),
        "default text metadata must stay compact without inline image_base64"
    );
    assert!(meta_json["bytes"].as_u64().unwrap_or(0) > 0);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], meta_json["mime_type"]);
    assert_eq!(content[1]["mimeType"], "image/png");
    assert_ne!(content[1]["data"].as_str().unwrap_or(""), "");

    // Legacy fallback: include_base64_in_text=true still includes image_base64 in text block.
    let legacy_shot: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "desktop_screenshot",
                "arguments": { "display_id": display_id, "include_base64_in_text": true }
            }
        }))
        .send()
        .await
        .expect("legacy screenshot")
        .json()
        .await
        .expect("json");
    let legacy_meta: Value = serde_json::from_str(
        legacy_shot
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .expect("legacy meta"),
    )
    .expect("legacy json");
    assert_eq!(legacy_meta["image_base64"], content[1]["data"]);

    mgr.shutdown_all().await;
}

#[test]
fn desktop_capability_is_isolated_from_sandbox_and_host_peer_defaults() {
    assert!(CapabilitySet::ALL.contains(CapabilitySet::DESKTOP));
    assert!(!CapabilitySet::SANDBOX_PEER_DEFAULT.contains(CapabilitySet::DESKTOP));
    assert!(!CapabilitySet::HOST_PEER_DEFAULT.contains(CapabilitySet::DESKTOP));
    assert_eq!(
        CapabilitySet::from_names(&["desktop".to_owned()]),
        CapabilitySet::DESKTOP
    );
    assert_eq!(
        required_capability_for_mcp_payload(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "desktop_click", "arguments": {} }
        })),
        CapabilitySet::DESKTOP
    );
    assert_eq!(
        required_capability_for_mcp_payload(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "desktop_request_human_takeover", "arguments": {} }
        })),
        CapabilitySet::DESKTOP.union(CapabilitySet::SESSIONS)
    );
}

#[test]
fn web_ui_renders_vdisplay_button_dialog_and_lucide_controls() {
    let html = redstart_server::web::render_web_ui("workstation", "/repo", "").into_string();
    let doc = scraper::Html::parse_document(&html);
    for css in [
        "#rs-vdisplay-btn",
        "#rs-vdisplay-btn svg",
        "#rs-vdisplay-pane",
        "#rs-vdisplay-resizer",
        "#rs-vdisplay-hide-btn",
        "#rs-vdisplay-max-btn",
        "#rs-vdisplay-close-btn",
        "#rs-vdisplay-canvas",
        "#rs-vdisplay-reticle",
        "#rs-vdisplay-url-form",
        "#rs-vdisplay-take-btn",
        "#rs-vdisplay-pause-btn",
        "#rs-vdisplay-handback-btn",
        "#rs-vdisplay-kill-btn",
    ] {
        let sel = scraper::Selector::parse(css).expect("valid selector");
        assert!(
            doc.select(&sel).next().is_some(),
            "expected Maud Web UI to contain `{css}`"
        );
    }
}
