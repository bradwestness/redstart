use super::*;
use serde_json::json;

#[test]
fn parses_full_initialize_handshake_and_evaluates_compatible() {
    let resp = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "protocolVersion": 1,
            "_meta": {
                "redstart": {
                    "canonicalVersion": 1,
                    "serverVersion": "0.1.0",
                    "apiVersion": 1,
                    "minClientApiVersion": 1,
                    "hostOs": "linux",
                    "hostId": "rs-host-001",
                    "hostName": "workstation",
                    "tailnetDnsName": "workstation.tail123.ts.net",
                    "capabilities": ["version_handshake", "prompt_queue", "prompt_queue", "self_update"]
                }
            }
        }
    })
    .to_string();

    let info = parse_server_handshake(&resp);
    assert!(!info.legacy_unversioned);
    assert_eq!(info.server_version.as_deref(), Some("0.1.0"));
    assert_eq!(info.api_version, 1);
    assert_eq!(info.min_client_api_version, 1);
    assert_eq!(info.host_os.as_deref(), Some("linux"));
    assert_eq!(info.host_id.as_deref(), Some("rs-host-001"));
    assert_eq!(info.host_name.as_deref(), Some("workstation"));
    assert_eq!(
        info.tailnet_dns_name.as_deref(),
        Some("workstation.tail123.ts.net")
    );
    assert_eq!(
        info.capabilities,
        vec!["version_handshake", "prompt_queue", "self_update"]
    );

    let report = evaluate_server_compatibility(&info, 1, 1);
    assert_eq!(report.status, ServerCompatibilityStatus::Compatible);
    assert!(!report.is_hard_incompatible());
    assert!(report.supports_self_update);
    assert!(report.message.is_none());
}

#[test]
fn classifies_legacy_server_soft_vs_hard_incompatibility() {
    let legacy = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "protocolVersion": 1,
            "_meta": { "redstart": { "canonicalVersion": 1 } }
        }
    })
    .to_string();
    let info = parse_server_handshake(&legacy);
    assert!(info.legacy_unversioned);
    assert_eq!(info.api_version, 0);

    let soft = evaluate_server_compatibility(&info, 1, 1);
    assert_eq!(
        soft.status,
        ServerCompatibilityStatus::ServerUpdateRecommended
    );
    assert!(!soft.is_hard_incompatible());

    let hard = evaluate_server_compatibility(&info, 2, 2);
    assert_eq!(hard.status, ServerCompatibilityStatus::ServerTooOld);
    assert!(hard.is_hard_incompatible());
}

#[test]
fn classifies_server_too_old_client_too_old_and_soft_mismatches() {
    let server_v1 = ServerHandshakeInfo {
        server_version: Some("0.1.0".to_owned()),
        api_version: 1,
        min_client_api_version: 1,
        capabilities: vec!["version_handshake".to_owned()],
        host_os: Some("macos".to_owned()),
        legacy_unversioned: false,
        host_id: None,
        host_name: None,
        tailnet_dns_name: None,
    };
    assert_eq!(
        evaluate_server_compatibility(&server_v1, 2, 2).status,
        ServerCompatibilityStatus::ServerTooOld
    );
    assert_eq!(
        evaluate_server_compatibility(&server_v1, 2, 1).status,
        ServerCompatibilityStatus::ServerUpdateRecommended
    );

    let server_v3_min2 = ServerHandshakeInfo {
        server_version: Some("0.3.0".to_owned()),
        api_version: 3,
        min_client_api_version: 2,
        capabilities: vec!["version_handshake".to_owned()],
        host_os: Some("windows".to_owned()),
        legacy_unversioned: false,
        host_id: None,
        host_name: None,
        tailnet_dns_name: None,
    };
    assert_eq!(
        evaluate_server_compatibility(&server_v3_min2, 1, 1).status,
        ServerCompatibilityStatus::ClientTooOld
    );
    assert_eq!(
        evaluate_server_compatibility(&server_v3_min2, 2, 1).status,
        ServerCompatibilityStatus::ClientUpdateRecommended
    );
}

#[test]
fn parses_authenticated_healthz_and_sanitizes_control_chars_and_bounds() {
    let healthz = json!({
        "status": "ok",
        "agent_running": true,
        "connected_clients": 2,
        "agents": ["agy"],
        "server_version": "0.2.0",
        "api_version": 2,
        "min_client_api_version": 1,
        "host_os": "Windows",
        "host_id": "rs-win-1",
        "host_name": "winbox",
        "capabilities": ["version_handshake", "bad\ncap", "\u{202E}spoof", "\u{200F}rlm", "\u{061C}alm", "host_charts"]
    })
    .to_string();

    let info = parse_healthz_handshake(&healthz).expect("valid healthz");
    assert_eq!(info.server_version.as_deref(), Some("0.2.0"));
    assert_eq!(info.api_version, 2);
    assert_eq!(info.host_os.as_deref(), Some("windows"));
    assert_eq!(info.host_id.as_deref(), Some("rs-win-1"));
    assert_eq!(info.host_name.as_deref(), Some("winbox"));
    assert_eq!(info.capabilities, vec!["version_handshake", "host_charts"]);

    assert!(parse_healthz_handshake(r#"{"status":"error"}"#).is_none());
    assert!(SERVER_CAPABILITIES.contains(&"push_notifications"));
    assert!(SERVER_CAPABILITIES.contains(&"durable_runs"));
    assert!(SERVER_CAPABILITIES.contains(&"durable_waits"));
    assert!(SERVER_CAPABILITIES.contains(&"durable_dags"));
    assert!(SERVER_CAPABILITIES.contains(&"client_session_lease"));
}

#[test]
fn builds_viewing_session_lease_notifications() {
    let leased: Value =
        serde_json::from_str(&build_viewing_session_notification(Some(" s-42 "))).expect("json");
    assert_eq!(leased["method"], "_redstart/viewing_session");
    assert_eq!(leased["params"]["sessionId"], "s-42");

    let cleared: Value =
        serde_json::from_str(&build_viewing_session_notification(None)).expect("json");
    assert_eq!(cleared["method"], "_redstart/viewing_session");
    assert!(cleared["params"]["sessionId"].is_null());

    let blank: Value =
        serde_json::from_str(&build_viewing_session_notification(Some("   "))).expect("json");
    assert!(blank["params"]["sessionId"].is_null());

    let overlong = "x".repeat(257);
    let dropped: Value =
        serde_json::from_str(&build_viewing_session_notification(Some(&overlong))).expect("json");
    assert!(dropped["params"]["sessionId"].is_null());
}

#[test]
fn mixed_0_12_and_1_0_semver_handshake_stays_compatible() {
    let server_1_0 = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "protocolVersion": 1,
            "_meta": {
                "redstart": {
                    "serverVersion": "1.0.0",
                    "apiVersion": CURRENT_SERVER_API_VERSION,
                    "minClientApiVersion": CURRENT_MIN_CLIENT_API_VERSION,
                    "hostOs": "linux",
                    "capabilities": ["version_handshake", "fleet", "future_additive_cap"]
                }
            }
        }
    });
    let info = parse_server_handshake(&server_1_0.to_string());
    let report =
        evaluate_server_compatibility(&info, CLIENT_API_VERSION, CLIENT_MIN_SERVER_API_VERSION);
    assert_eq!(report.status, ServerCompatibilityStatus::Compatible);
    assert!(!report.is_hard_incompatible());
    assert_eq!(report.server_version.as_deref(), Some("1.0.0"));
    assert!(
        report
            .capabilities
            .iter()
            .any(|c| c == "future_additive_cap")
    );

    let server_0_12 = json!({
        "status": "ok",
        "serverVersion": "0.12.1",
        "apiVersion": 1,
        "minClientApiVersion": 1,
        "capabilities": ["version_handshake", "session_snapshot"]
    });
    let old_info = parse_healthz_handshake(&server_0_12.to_string()).expect("0.12.1 healthz");
    let old_report =
        evaluate_server_compatibility(&old_info, CLIENT_API_VERSION, CLIENT_MIN_SERVER_API_VERSION);
    assert_eq!(old_report.status, ServerCompatibilityStatus::Compatible);
    assert!(!old_report.is_hard_incompatible());
}
