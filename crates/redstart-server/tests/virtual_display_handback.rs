//! Integration tests for Virtual Browser automatic Hand Back agent wake-up callbacks,
//! session correlation authorization, `Paused` protection, and closed-session safety.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use redstart_protocol::virtual_display::DisplayControlMode;
use redstart_server::auth::{TailscaleAuthConfig, TailscaleAuthMode};
use redstart_server::db::ServerDb;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::AppState;
use redstart_server::vdisplay_backend::MockVirtualDisplayBackend;
use redstart_server::vdisplay_handback::format_handback_prompt;
use redstart_server::vdisplay_manager::VirtualDisplayManager;
use redstart_server::vdisplay_routes::build_router_with_db_auth_and_vdisplay;
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn spawn_handback_server() -> (SocketAddr, Arc<VirtualDisplayManager>, ServerDb) {
    redstart_server::install_rustls_provider();
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let db_handle = db.clone();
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
    let mgr = VirtualDisplayManager::with_backend(mock, true);
    let router = build_router_with_db_auth_and_vdisplay(
        app_state,
        db,
        TailscaleAuthConfig {
            mode: TailscaleAuthMode::Off,
            ..TailscaleAuthConfig::default()
        },
        Arc::clone(&mgr),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, mgr, db_handle)
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn takeover_handback_resolves_active_session_rejects_spoofing_and_ignores_manual_control() {
    let (addr, mgr, db) = spawn_handback_server().await;
    db.update_client_state(Some("dummy"), Some("sess-takeover"), Some("/repo"), None)
        .await
        .expect("seed active session");
    let (handback_tx, mut handback_rx) = tokio::sync::mpsc::channel(8);
    mgr.attach_handback_tx(handback_tx);
    let client = reqwest::Client::new();

    let open_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "tools/call",
            "params": {
                "name": "desktop_open_url",
                "arguments": { "url": "https://example.com/auth?code=topsecret" }
            }
        }))
        .send()
        .await
        .expect("open")
        .json()
        .await
        .expect("json");
    let summary: Value = serde_json::from_str(
        open_resp
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .expect("summary"),
    )
    .expect("parse summary");
    let display_id = summary["id"].as_str().expect("display id").to_owned();

    // Unknown explicit session_id must be rejected on pooled `/mcp`.
    let bad_session_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "tools/call",
            "params": {
                "name": "desktop_request_human_takeover",
                "arguments": {
                    "display_id": display_id,
                    "reason": "Spoofed target",
                    "session_id": "sess-nonexistent"
                }
            }
        }))
        .send()
        .await
        .expect("bad takeover")
        .json()
        .await
        .expect("json");
    assert_eq!(
        bad_session_resp.pointer("/result/isError"),
        Some(&json!(true))
    );

    // Omitting session_id resolves client_state.active_session_id (requires mcp_request_needs_db).
    let takeover_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 102,
            "method": "tools/call",
            "params": {
                "name": "desktop_request_human_takeover",
                "arguments": {
                    "display_id": display_id,
                    "reason": "Complete 2FA login"
                }
            }
        }))
        .send()
        .await
        .expect("takeover")
        .json()
        .await
        .expect("json");
    assert_eq!(
        takeover_resp.pointer("/result/isError"),
        Some(&json!(false))
    );

    // Hand Back triggers exactly one wake-up callback worded with "user" (never "human")
    // and strips sensitive query params from the URL.
    let handback_resp = client
        .post(format!(
            "http://{addr}/api/vdisplay/sessions/{display_id}/control"
        ))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({ "mode": "agent_autonomous" }))
        .send()
        .await
        .expect("handback");
    assert!(handback_resp.status().is_success());

    let ev = tokio::time::timeout(std::time::Duration::from_secs(2), handback_rx.recv())
        .await
        .expect("handback event delivered")
        .expect("channel open");
    assert_eq!(ev.display_id, display_id);
    assert_eq!(ev.target.session_id, "sess-takeover");
    assert_eq!(ev.reason.as_deref(), Some("Complete 2FA login"));
    let prompt = format_handback_prompt(&ev);
    assert!(prompt.contains("user finished takeover"));
    assert!(prompt.contains("Complete 2FA login"));
    assert!(!prompt.contains("topsecret"));
    assert!(!prompt.to_ascii_lowercase().contains("human"));

    // Duplicate Hand Back and manual Take Control -> Hand Back must NOT emit callbacks.
    let _ = mgr
        .set_control_mode(&display_id, DisplayControlMode::AgentAutonomous, None)
        .await
        .expect("idempotent handback");
    let _ = mgr
        .set_control_mode(&display_id, DisplayControlMode::HumanControl, None)
        .await
        .expect("manual takeover");
    let _ = mgr
        .set_control_mode(&display_id, DisplayControlMode::AgentAutonomous, None)
        .await
        .expect("manual handback");
    assert!(
        handback_rx.try_recv().is_err(),
        "manual takeover/handback must not fire an agent takeover callback"
    );

    // Paused display must reject takeover request.
    let _ = mgr
        .set_control_mode(&display_id, DisplayControlMode::Paused, None)
        .await
        .expect("pause");
    let paused_resp: Value = client
        .post(format!("http://{addr}/mcp"))
        .header("Authorization", "Bearer test-secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 103,
            "method": "tools/call",
            "params": {
                "name": "desktop_request_human_takeover",
                "arguments": {
                    "display_id": display_id,
                    "reason": "Should fail while paused"
                }
            }
        }))
        .send()
        .await
        .expect("paused takeover")
        .json()
        .await
        .expect("json");
    assert_eq!(paused_resp.pointer("/result/isError"), Some(&json!(true)));

    // Closing a display with a pending takeover must never emit a handback callback.
    let _ = mgr
        .set_control_mode(&display_id, DisplayControlMode::AgentAutonomous, None)
        .await
        .expect("resume");
    let _ = mgr
        .agent_request_human_takeover(
            &display_id,
            "Pending before close",
            Some(
                redstart_server::vdisplay_handback::TakeoverCallbackContext {
                    session_id: "sess-takeover".to_owned(),
                    agent_id: None,
                    cwd: None,
                },
            ),
        )
        .await
        .expect("arm takeover");
    assert!(mgr.close_session(&display_id, "closed by user").await);
    assert!(
        mgr.set_control_mode(&display_id, DisplayControlMode::AgentAutonomous, None)
            .await
            .is_err()
    );
    assert!(handback_rx.try_recv().is_err());

    mgr.shutdown_all().await;
}
