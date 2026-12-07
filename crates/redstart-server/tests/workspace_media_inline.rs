use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::workspace_media::{
    ParsedByteRange, is_raw_media_fetch_allowed, parse_byte_range_rfc9110, parse_single_byte_range,
};
use tower::ServiceExt;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()))
}

async fn test_router(token: Option<&str>) -> axum::Router {
    let agent = AgentHandle::spawn("cat".to_owned(), Vec::new(), None);
    let state = AppState {
        registry: AgentRegistry::single("test", "Test", agent),
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    build_router_with_db(state, db)
}

#[test]
fn parses_single_rfc9110_byte_ranges_and_rejects_malformed() {
    assert_eq!(parse_single_byte_range("bytes=0-3", 10), Some((0, 3)));
    assert_eq!(parse_single_byte_range("Bytes=0-3", 10), Some((0, 3)));
    assert_eq!(parse_single_byte_range("bytes=4-", 10), Some((4, 9)));
    assert_eq!(parse_single_byte_range("bytes=-3", 10), Some((7, 9)));
    assert_eq!(parse_single_byte_range("bytes=-50", 10), Some((0, 9)));
    assert_eq!(parse_single_byte_range("bytes=2-999", 10), Some((2, 9)));

    // RFC 9110: unknown units, multi-range, reversed/malformed syntax -> Ignore (200 OK)
    assert_eq!(
        parse_byte_range_rfc9110("bytes=0-1, 3-4", 10),
        ParsedByteRange::Ignore
    );
    assert_eq!(
        parse_byte_range_rfc9110("items=0-3", 10),
        ParsedByteRange::Ignore
    );
    assert_eq!(
        parse_byte_range_rfc9110("bytes=5-2", 10),
        ParsedByteRange::Ignore
    );
    assert_eq!(
        parse_byte_range_rfc9110("bytes=+0-+3", 10),
        ParsedByteRange::Ignore
    );
    assert_eq!(
        parse_byte_range_rfc9110("bytes=abc", 10),
        ParsedByteRange::Ignore
    );

    // Valid single bytes= ranges with no overlap -> Unsatisfiable (416)
    assert_eq!(
        parse_byte_range_rfc9110("bytes=10-12", 10),
        ParsedByteRange::Unsatisfiable
    );
    assert_eq!(
        parse_byte_range_rfc9110("bytes=-0", 10),
        ParsedByteRange::Unsatisfiable
    );
    assert_eq!(
        parse_byte_range_rfc9110("bytes=0-0", 0),
        ParsedByteRange::Unsatisfiable
    );

    // Fetch Metadata guard blocks same-site cross-port and cross-site subresource embeds
    let mut hdrs = axum::http::HeaderMap::new();
    assert!(is_raw_media_fetch_allowed(&hdrs));
    hdrs.insert("sec-fetch-site", "same-origin".parse().expect("hdr"));
    assert!(is_raw_media_fetch_allowed(&hdrs));
    hdrs.insert("sec-fetch-site", "none".parse().expect("hdr"));
    assert!(is_raw_media_fetch_allowed(&hdrs));
    hdrs.insert("sec-fetch-site", "same-site".parse().expect("hdr"));
    assert!(!is_raw_media_fetch_allowed(&hdrs));
    hdrs.insert("sec-fetch-site", "cross-site".parse().expect("hdr"));
    assert!(!is_raw_media_fetch_allowed(&hdrs));
}

async fn send_raw(
    app: &axum::Router,
    method: Method,
    uri: String,
    token: Option<&str>,
    extra: &[(&str, &str)],
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:9123");
    if let Some(tok) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    for &(k, v) in extra {
        builder = builder.header(k, v);
    }
    app.clone()
        .oneshot(builder.body(Body::empty()).expect("req"))
        .await
        .expect("resp")
}

fn setup_media_fixture(prefix: &str) -> PathBuf {
    let dir = unique_temp_dir(prefix);
    let media_dir = dir.join("media");
    std::fs::create_dir_all(&media_dir).expect("mkdir");
    std::fs::write(media_dir.join("clip.mp4"), b"0123456789ABCDEF").expect("write clip");
    let safe_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><rect x="4" y="4" width="92" height="32" fill="#f05a28"/></svg>"##;
    std::fs::write(media_dir.join("icon.svg"), safe_svg).expect("write safe svg");
    let unsafe_svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><rect width="10" height="10"/></svg>"#;
    std::fs::write(media_dir.join("evil.svg"), unsafe_svg).expect("write evil svg");
    std::fs::write(media_dir.join("dot.png"), b"\x89PNG\r\n\x1a\n").expect("write png");
    dir
}

#[tokio::test]
async fn workspace_raw_supports_head_range_streaming_and_fetch_metadata() {
    let dir = setup_media_fixture("rs-ws-media-range");
    let app = test_router(Some("media-secret")).await;
    let cwd_q = dir.to_string_lossy();
    let clip_uri = format!("/workspace/raw?cwd={cwd_q}&path=media/clip.mp4");

    // 1. Unauthorized & cross-port same-site blocked
    let unauth = send_raw(&app, Method::GET, clip_uri.clone(), None, &[]).await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let cross_port = send_raw(
        &app,
        Method::GET,
        clip_uri.clone(),
        Some("media-secret"),
        &[("sec-fetch-site", "same-site")],
    )
    .await;
    assert_eq!(cross_port.status(), StatusCode::FORBIDDEN);

    // 2. HEAD ignores Range per RFC 9110 §14.2 and returns full Content-Length + CORP
    let head = send_raw(
        &app,
        Method::HEAD,
        format!("/acp/workspace/raw?cwd={cwd_q}&path=media/clip.mp4"),
        Some("media-secret"),
        &[("range", "bytes=0-1")],
    )
    .await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(
        head.headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some("16")
    );
    assert_eq!(
        head.headers()
            .get("cross-origin-resource-policy")
            .and_then(|v| v.to_str().ok()),
        Some("same-origin")
    );
    assert!(
        to_bytes(head.into_body(), 1024)
            .await
            .expect("head body")
            .is_empty()
    );

    // 3. Partial Content (bytes=4-9 and mixed-case Bytes=0-3)
    let partial = send_raw(
        &app,
        Method::GET,
        clip_uri.clone(),
        Some("media-secret"),
        &[("range", "bytes=4-9")],
    )
    .await;
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        partial
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        Some("bytes 4-9/16")
    );
    assert_eq!(
        &to_bytes(partial.into_body(), 1024).await.expect("body")[..],
        b"456789"
    );
    let mixed = send_raw(
        &app,
        Method::GET,
        clip_uri.clone(),
        Some("media-secret"),
        &[("range", "Bytes=0-3")],
    )
    .await;
    assert_eq!(mixed.status(), StatusCode::PARTIAL_CONTENT);

    // 4. Unsatisfiable range -> 416; unknown unit / multi-range / malformed -> ignored (200 OK)
    let bad = send_raw(
        &app,
        Method::GET,
        clip_uri.clone(),
        Some("media-secret"),
        &[("range", "bytes=99-120")],
    )
    .await;
    assert_eq!(bad.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        bad.headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        Some("bytes */16")
    );
    for ignored in ["bytes=0-1, 3-4", "items=0-3", "bytes=5-2", "bytes=+0-+3"] {
        let resp = send_raw(
            &app,
            Method::GET,
            clip_uri.clone(),
            Some("media-secret"),
            &[("range", ignored)],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK, "ignored range {ignored}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn workspace_raw_sanitizes_svg_enforces_containment_and_handles_bursts() {
    let dir = setup_media_fixture("rs-ws-media-svg");
    let app = test_router(Some("media-secret")).await;
    let cwd_q = dir.to_string_lossy();

    // Raw SVG without sanitize=1 stays octet-stream
    let raw_svg = send_raw(
        &app,
        Method::GET,
        format!("/workspace/raw?cwd={cwd_q}&path=media/icon.svg"),
        Some("media-secret"),
        &[],
    )
    .await;
    assert_eq!(raw_svg.status(), StatusCode::OK);
    assert_eq!(
        raw_svg
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream")
    );

    // Sanitized safe SVG returns image/svg+xml
    let clean = send_raw(
        &app,
        Method::GET,
        format!("/workspace/raw?cwd={cwd_q}&path=media/icon.svg&sanitize=1"),
        Some("media-secret"),
        &[],
    )
    .await;
    assert_eq!(clean.status(), StatusCode::OK);
    assert_eq!(
        clean
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/svg+xml; charset=utf-8")
    );
    let clean_body = to_bytes(clean.into_body(), 64 * 1024).await.expect("svg");
    let clean_str = String::from_utf8_lossy(&clean_body);
    assert!(clean_str.contains("<svg") && clean_str.contains("<rect"));

    // Unsafe SVG never leaks <script>
    let evil = send_raw(
        &app,
        Method::GET,
        format!("/workspace/raw?cwd={cwd_q}&path=media/evil.svg&sanitize=1"),
        Some("media-secret"),
        &[],
    )
    .await;
    let evil_body = to_bytes(evil.into_body(), 64 * 1024).await.expect("evil");
    assert!(
        !String::from_utf8_lossy(&evil_body)
            .to_ascii_lowercase()
            .contains("<script")
    );

    // Traversal rejected
    let escape = send_raw(
        &app,
        Method::GET,
        format!("/workspace/raw?cwd={cwd_q}&path=../etc/passwd"),
        Some("media-secret"),
        &[],
    )
    .await;
    assert_eq!(escape.status(), StatusCode::BAD_REQUEST);

    // Burst of >16 concurrent image + sanitized SVG requests all succeed without 503
    let mut handles = Vec::new();
    for idx in 0..20 {
        let app_c = app.clone();
        let uri = if idx % 4 == 0 {
            format!("/workspace/raw?cwd={cwd_q}&path=media/icon.svg&sanitize=1")
        } else {
            format!("/workspace/raw?cwd={cwd_q}&path=media/dot.png")
        };
        handles.push(tokio::spawn(async move {
            let resp = send_raw(&app_c, Method::GET, uri, Some("media-secret"), &[]).await;
            let status = resp.status();
            let _ = to_bytes(resp.into_body(), 64 * 1024).await;
            status
        }));
    }
    for h in handles {
        assert_eq!(h.await.expect("join"), StatusCode::OK);
    }

    let _ = std::fs::remove_dir_all(&dir);
}
