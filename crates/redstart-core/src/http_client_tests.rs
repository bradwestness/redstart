use super::*;

#[test]
fn derives_root_and_subpath_http_candidates_and_rejects_traversal_and_userinfo() {
    assert_eq!(
        candidate_http_endpoints("wss://box.ts.net:8444/acp", "/workspace/git"),
        vec![
            "https://box.ts.net:8444/acp/workspace/git",
            "https://box.ts.net:8444/workspace/git",
        ]
    );
    assert_eq!(
        candidate_http_endpoints("wss://box.ts.net/dev/acp/claude", "/api/state"),
        vec![
            "https://box.ts.net/dev/acp/api/state",
            "https://box.ts.net/dev/api/state",
        ]
    );
    for unsafe_url in [
        "https://box.ts.net/acp",
        "ws://user:pass@localhost/acp",
        "wss://@evil.ts.net/acp",
        "wss://evil.ts.net/acp/../../admin",
        "wss://evil.ts.net/acp/%2e%2e/admin",
        "wss://evil.ts.net/acp \u{202E}txt",
    ] {
        assert!(
            candidate_http_endpoints(unsafe_url, "/api/state").is_empty(),
            "must reject unsafe URL: {unsafe_url}"
        );
        assert!(
            !is_valid_ws_url(unsafe_url),
            "is_valid_ws_url must reject: {unsafe_url}"
        );
    }
    assert_eq!(encode_path_segment(""), None);
    assert_eq!(encode_path_segment("   "), None);
    assert_eq!(encode_path_segment("."), None);
    assert_eq!(encode_path_segment(".."), None);
    assert_eq!(encode_path_segment("s/1").as_deref(), Some("s%2F1"));
}

#[test]
fn shared_client_uses_bundled_webpki_roots_not_the_android_platform_verifier() {
    let config = bundled_roots_tls_config();
    assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
    assert!(
        !config.client_auth_cert_resolver.has_certs(),
        "no client auth identity"
    );
    assert!(
        webpki_roots::TLS_SERVER_ROOTS.len() > 100,
        "bundled Mozilla root store must be populated"
    );
    crate::ensure_rustls_provider();
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .build()
        .expect("client builds from preconfigured bundled-root TLS config");
    let _ = shared_http_client();
}

#[test]
fn rejects_bearer_token_over_non_loopback_plaintext_ws() {
    let err = core_http_post_json_checked(
        "ws://10.0.0.5:9123/acp",
        Some("secret-token".to_owned()),
        "/api/state",
        "{}",
        500,
    )
    .expect_err("must reject bearer token over non-loopback ws://");
    assert!(
        matches!(err, RedstartError::RequestFailed { ref reason } if reason.contains("unencrypted ws://")),
        "unexpected error: {err:?}"
    );
    assert!(
        core_http_get_json(
            "ws://10.0.0.5:9123/acp",
            Some("secret-token".to_owned()),
            "/api/state",
            "",
            500,
        )
        .is_none(),
        "GET must refuse bearer token over non-loopback ws://"
    );
    assert!(
        !core_http_delete(
            "WS://localhost.evil.com:9123/acp",
            Some("secret-token".to_owned()),
            "/api/state",
        ),
        "DELETE must refuse bearer token over non-loopback ws:// including localhost.evil.com"
    );
}
