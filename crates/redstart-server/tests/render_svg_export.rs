//! End-to-end tests for pure-Rust server-side multi-format SVG/WebP/PNG/JPG export.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use image::GenericImageView;
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::render_svg_export::{
    ExportBackground, ExportFormat, ExportOptions, export_svg_bytes,
};
use redstart_server::server::{AppState, build_router_with_db};
use tower::ServiceExt;

async fn test_router(token: Option<&str>) -> axum::Router {
    let agent = AgentHandle::spawn("true".to_owned(), Vec::new(), None);
    let registry = AgentRegistry::single("agy", "Mock", agent);
    let state = AppState {
        registry,
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let db = ServerDb::open_in_memory().await.unwrap();
    build_router_with_db(state, db)
}

async fn post_render(
    app: &axum::Router,
    uri: &str,
    token: Option<&str>,
    payload: serde_json::Value,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(tok) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(payload.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

#[tokio::test]
async fn render_svg_endpoint_exports_vector_and_transparent_rasters() {
    let app = test_router(Some("secret-token")).await;
    let flow = "flowchart LR\n  A[Client] --> B[Host]";

    // 1. Default omitted format remains inline image/svg+xml without attachment disposition.
    let (status, headers, body) = post_render(
        &app,
        "/api/render/svg",
        Some("secret-token"),
        serde_json::json!({ "kind": "mermaid", "source": flow, "theme": "dark" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap(),
        "image/svg+xml; charset=utf-8"
    );
    assert!(headers.get(header::CONTENT_DISPOSITION).is_none());
    let xml = String::from_utf8(body).unwrap();
    assert!(xml.starts_with("<svg"));
    assert!(!xml.contains(r##"width="100%" height="100%" fill="#0b1220""##));

    // 2. Explicit SVG with solid theme backdrop injects full-bleed theme rect & attachment header.
    let (status, headers, body) = post_render(
        &app,
        "/acp/api/render/svg",
        Some("secret-token"),
        serde_json::json!({
            "kind": "mermaid",
            "source": flow,
            "theme": "dark",
            "format": "svg",
            "background": "theme"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_DISPOSITION).unwrap(),
        r#"attachment; filename="redstart-mermaid.svg""#
    );
    let themed_xml = String::from_utf8(body).unwrap();
    assert!(themed_xml.contains(r##"<rect width="100%" height="100%" fill="#0b1220"/>"##));

    // 3. PNG transparent export preserves alpha == 0 on outer padding corners.
    let (status, headers, body) = post_render(
        &app,
        "/api/render/svg",
        Some("secret-token"),
        serde_json::json!({
            "kind": "mermaid",
            "source": flow,
            "theme": "dark",
            "format": "png",
            "background": "transparent",
            "scale": 2,
            "padding": 16
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/png");
    assert_eq!(
        headers.get(header::CONTENT_DISPOSITION).unwrap(),
        r#"attachment; filename="redstart-mermaid.png""#
    );
    assert_eq!(
        headers.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    let png_img = image::load_from_memory_with_format(&body, image::ImageFormat::Png).unwrap();
    assert!(png_img.width() >= 64 && png_img.height() >= 64);
    assert_eq!(
        png_img.get_pixel(0, 0)[3],
        0,
        "PNG transparent export must keep alpha=0 in padding"
    );

    // 4. WebP transparent export preserves lossless RGBA alpha == 0 on padding corners.
    let (status, headers, body) = post_render(
        &app,
        "/api/render/svg",
        Some("secret-token"),
        serde_json::json!({
            "kind": "math",
            "source": r"\frac{a^2 + b^2}{c}",
            "theme": "light",
            "format": "webp",
            "background": "transparent",
            "scale": 2,
            "padding": 16
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/webp");
    assert_eq!(
        headers.get(header::CONTENT_DISPOSITION).unwrap(),
        r#"attachment; filename="redstart-math.webp""#
    );
    let webp_img = image::load_from_memory_with_format(&body, image::ImageFormat::WebP).unwrap();
    assert_eq!(
        webp_img.get_pixel(0, 0)[3],
        0,
        "WebP transparent export must keep alpha=0 in padding"
    );
}

#[tokio::test]
async fn render_svg_endpoint_applies_theme_backdrop_for_png_and_jpg() {
    let app = test_router(Some("secret-token")).await;
    let circle_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 80 40"><circle cx="40" cy="20" r="14" fill="#f05a28"/></svg>"##;

    // 1. PNG solid theme backdrop fills corner with exact dark (#0b1220) RGB.
    let (status, _, body) = post_render(
        &app,
        "/api/render/svg",
        Some("secret-token"),
        serde_json::json!({
            "kind": "svg",
            "source": circle_svg,
            "theme": "dark",
            "format": "png",
            "background": "theme",
            "scale": 2,
            "padding": 16
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let solid_png = image::load_from_memory_with_format(&body, image::ImageFormat::Png).unwrap();
    let corner = solid_png.get_pixel(0, 0);
    assert_eq!(
        [corner[0], corner[1], corner[2], corner[3]],
        [11, 18, 32, 255]
    );

    // 2. JPG always composites onto solid theme backdrop even when transparent is requested.
    let (status, headers, body) = post_render(
        &app,
        "/api/render/svg",
        Some("secret-token"),
        serde_json::json!({
            "kind": "svg",
            "source": circle_svg,
            "theme": "light",
            "format": "jpg",
            "background": "transparent",
            "scale": 2,
            "padding": 16
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/jpeg");
    assert_eq!(
        headers.get(header::CONTENT_DISPOSITION).unwrap(),
        r#"attachment; filename="redstart-svg.jpg""#
    );
    let jpg_img = image::load_from_memory_with_format(&body, image::ImageFormat::Jpeg).unwrap();
    let jpg_corner = jpg_img.get_pixel(0, 0);
    assert!(
        jpg_corner[0] >= 250 && jpg_corner[1] >= 250 && jpg_corner[2] >= 250,
        "Light JPG corner must composite onto white backdrop, got {jpg_corner:?}"
    );
}

#[tokio::test]
async fn render_svg_endpoint_rejects_invalid_export_parameters_and_clamps_giant_svgs() {
    let app = test_router(Some("tok")).await;

    // Invalid format -> 400
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": "<svg/>", "format": "bmp" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Invalid background -> 400
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": "<svg/>", "background": "rainbow" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Non-positive scale -> 400
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": "<svg/>", "format": "png", "scale": 0.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Oversized SVG dimensions clamp safely within MAX_RASTER_DIM (3200) and MAX_RASTER_PIXELS (6M).
    let huge_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="12000" height="9000" viewBox="0 0 12000 9000"><rect x="100" y="100" width="1000" height="1000" fill="#f05a28"/></svg>"##;
    let opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 3.0,
        padding: 32,
        dark: true,
    };
    let png_bytes = export_svg_bytes(huge_svg, opts).expect("huge SVG should scale down safely");
    let img = image::load_from_memory_with_format(&png_bytes, image::ImageFormat::Png).unwrap();
    assert!(img.width() <= 3200 && img.height() <= 3200);
    assert!(u64::from(img.width()) * u64::from(img.height()) <= 6_000_000);
}

#[tokio::test]
async fn render_svg_blocks_dag_bombs_isolated_layer_bombs_and_image_resolvers() {
    let app = test_router(Some("tok")).await;

    // SEC-01: Chained <marker> DAG (5^15 expansion) must be rejected cleanly before usvg expands it.
    let mut marker_defs = String::new();
    for i in 1..=15 {
        let next = i + 1;
        let _ = write!(
            marker_defs,
            r#"<marker id="m{i}" markerWidth="4" markerHeight="4"><path d="M0 0 L1 1 L2 2 L3 3 L4 4" marker-start="url(#m{next})" marker-mid="url(#m{next})" marker-end="url(#m{next})"/></marker>"#
        );
    }
    let marker_bomb = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><defs>{marker_defs}</defs><path d="M0 0 L10 10" marker-end="url(#m1)"/></svg>"#
    );
    let png_opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 1.0,
        padding: 0,
        dark: true,
    };
    assert!(
        export_svg_bytes(&marker_bomb, png_opts).is_none(),
        "chained marker DAG must be rejected"
    );
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": marker_bomb, "format": "png" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // SEC-01: Chained <mask> and <clipPath> DAGs must also be rejected.
    let mask_bomb = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><mask id="m1"><rect width="100" height="100" mask="url(#m2)"/></mask><mask id="m2"><rect width="100" height="100" fill="#fff"/></mask></defs><rect width="100" height="100" mask="url(#m1)"/></svg>"##;
    assert!(export_svg_bytes(mask_bomb, png_opts).is_none());
    let clip_bomb = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="c1" clip-path="url(#c2)"><rect width="100" height="100"/></clipPath><clipPath id="c2"><rect width="50" height="50"/></clipPath></defs><rect width="100" height="100" clip-path="url(#c1)"/></svg>"#;
    assert!(export_svg_bytes(clip_bomb, png_opts).is_none());

    // SEC-02: Nested isolated-group pixmap bomb (25x canvas per level) must be rejected cleanly.
    let mut layer_bomb = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2400 2400" width="2400" height="2400">"#,
    );
    for _ in 0..20 {
        layer_bomb.push_str(r#"<g opacity="0.9">"#);
    }
    layer_bomb
        .push_str(r##"<rect x="-5000" y="-5000" width="15000" height="15000" fill="#f05a28"/>"##);
    for _ in 0..20 {
        layer_bomb.push_str("</g>");
    }
    layer_bomb.push_str("</svg>");
    assert!(
        export_svg_bytes(&layer_bomb, png_opts).is_none(),
        "nested isolated-group pixmap bomb must be rejected"
    );
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({
            "kind": "svg",
            "source": layer_bomb,
            "format": "png",
            "scale": 1,
            "padding": 0
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Legitimate modest translucent group still rasterizes cleanly.
    let valid_translucent = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60" viewBox="0 0 120 60"><g opacity="0.8"><rect x="10" y="10" width="100" height="40" fill="#f05a28"/></g></svg>"##;
    assert!(export_svg_bytes(valid_translucent, png_opts).is_some());

    // SEC-03: Direct export_svg_bytes rejects <image> hrefs, empty, and oversized payloads.
    let local_img = r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="60"><image href="/etc/hosts" width="60" height="60"/></svg>"#;
    let data_img = r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="60"><image href="data:image/svg+xml;base64,PHN2Zy8+" width="60" height="60"/></svg>"#;
    assert!(export_svg_bytes(local_img, png_opts).is_none());
    assert!(export_svg_bytes(data_img, png_opts).is_none());
    assert!(export_svg_bytes("", png_opts).is_none());
    let oversized = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><!-- {} --></svg>",
        "a".repeat(300 * 1024)
    );
    assert!(export_svg_bytes(&oversized, png_opts).is_none());
}

#[test]
fn svg_theme_backdrop_handles_self_closing_root_and_offset_viewbox() {
    let svg_theme_opts = ExportOptions {
        format: ExportFormat::Svg,
        background: ExportBackground::Theme,
        scale: 1.0,
        padding: 0,
        dark: true,
    };
    let png_transparent_opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 1.0,
        padding: 0,
        dark: true,
    };

    // XPLAT-01a: Self-closing <svg .../> becomes valid XML with backdrop inside <svg>...</svg>.
    let self_closing = r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"/>"#;
    let themed_bytes = export_svg_bytes(self_closing, svg_theme_opts).expect("self-closing svg");
    let themed_xml = String::from_utf8(themed_bytes).unwrap();
    assert_eq!(
        themed_xml,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="100%" height="100%" fill="#0b1220"/></svg>"##
    );
    // Must parse and rasterize cleanly with dark backdrop on corner pixel.
    let raster = export_svg_bytes(&themed_xml, png_transparent_opts).expect("valid xml raster");
    let img = image::load_from_memory_with_format(&raster, image::ImageFormat::Png).unwrap();
    let px = img.get_pixel(0, 0);
    assert_eq!([px[0], px[1], px[2], px[3]], [11, 18, 32, 255]);

    // XPLAT-01b: Centered / offset viewBox receives matching x, y, width, height backdrop rect.
    let centered = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="-50 -50 100 100"><circle cx="0" cy="0" r="10" fill="#f05a28"/></svg>"##;
    let centered_xml =
        String::from_utf8(export_svg_bytes(centered, svg_theme_opts).expect("centered svg"))
            .unwrap();
    assert!(
        centered_xml
            .contains(r##"<rect x="-50" y="-50" width="100" height="100" fill="#0b1220"/>"##),
        "unexpected backdrop rect: {centered_xml}"
    );
    let centered_png = export_svg_bytes(&centered_xml, png_transparent_opts).unwrap();
    let centered_img =
        image::load_from_memory_with_format(&centered_png, image::ImageFormat::Png).unwrap();
    // Top-left pixel corresponds to (-50, -50), which would be transparent without offset x/y.
    let top_left = centered_img.get_pixel(0, 0);
    assert_eq!(
        [top_left[0], top_left[1], top_left[2], top_left[3]],
        [11, 18, 32, 255]
    );
}

#[tokio::test]
async fn render_svg_blocks_r2_ancestor_markers_expansion_bombs_shift_bypass_and_font_io() {
    let app = test_router(Some("tok")).await;
    let png_opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 1.0,
        padding: 0,
        dark: true,
    };

    // SEC-R2-01: Inherited marker-* on ancestor <g> wrapping <marker> must be rejected.
    let mut inherited_defs = String::new();
    for k in 1..=20 {
        let next = k + 1;
        let _ = write!(
            inherited_defs,
            r#"<g marker-start="url(#m{next})" marker-end="url(#m{next})"><marker id="m{k}"><path d="M0 0 L5 5 L10 10"/></marker></g>"#
        );
    }
    let inherited_bomb = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><defs>{inherited_defs}</defs><path d="M0 0 L10 10" marker-end="url(#m1)"/></svg>"#
    );
    assert!(export_svg_bytes(&inherited_bomb, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": inherited_bomb, "format": "png" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // SEC-R2-01b: Resource def nested inside a shape carrying marker-end must be rejected.
    let shape_wrapped_marker = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path d="M0 0 L5 5" marker-end="url(#m2)"><marker id="m1"><path d="M0 0 L5 5"/></marker></path></svg>"#;
    assert!(export_svg_bytes(shape_wrapped_marker, png_opts).is_none());

    // SEC-R2-02: Non-chained marker-mid expansion and objectBoundingBox mask fan-out bombs.
    let marker_mid_bomb = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><marker id="m"><path d="M0 0h1"/></marker></defs><path d="M0 0{}" marker-mid="url(#m)"/></svg>"#,
        "h1".repeat(512)
    );
    assert!(export_svg_bytes(&marker_mid_bomb, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": marker_mid_bomb, "format": "png" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let big_marker = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><marker id="m">{}</marker></defs><path d="M0 0 L10 10" marker-end="url(#m)"/></svg>"#,
        r#"<path d="M0 0h1"/>"#.repeat(40)
    );
    assert!(export_svg_bytes(&big_marker, png_opts).is_none());

    let mask_fanout = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><mask id="m"><rect width="10" height="10" fill="#fff"/></mask></defs>{}</svg>"##,
        r#"<rect width="10" height="10" mask="url(#m)"/>"#.repeat(40)
    );
    assert!(export_svg_bytes(&mask_fanout, png_opts).is_none());

    let clip_fanout = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="c"><rect width="10" height="10"/></clipPath></defs>{}</svg>"#,
        r#"<rect width="10" height="10" clip-path="url(#c)"/>"#.repeat(40)
    );
    assert!(export_svg_bytes(&clip_fanout, png_opts).is_none());

    // SEC-R2-03a: Isolated group inside <mask> shifted into max_bbox via resvg shift_ts.
    let mask_shift_bomb = r##"<svg xmlns="http://www.w3.org/2000/svg" width="2400" height="2400" viewBox="0 0 2400 2400"><defs><mask id="m"><g opacity="0.5"><rect x="7210" y="7210" width="20000" height="20000" fill="#fff"/></g></mask></defs><g mask="url(#m)"><rect x="7150" y="7150" width="40" height="40" fill="#fff"/></g></svg>"##;
    assert!(export_svg_bytes(mask_shift_bomb, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({
            "kind": "svg",
            "source": mask_shift_bomb,
            "format": "png",
            "scale": 1,
            "padding": 0
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // SEC-R2-03b: Non-mask nested isolated group shifted into max_bbox via outer layer shift_ts.
    let nested_shift_bomb = r##"<svg xmlns="http://www.w3.org/2000/svg" width="2400" height="2400" viewBox="0 0 2400 2400"><g opacity="0.9"><rect x="7150" y="7150" width="40" height="40" fill="#fff"/><g opacity="0.9"><rect x="7210" y="7210" width="20000" height="20000" fill="#fff"/></g></g></svg>"##;
    assert!(export_svg_bytes(nested_shift_bomb, png_opts).is_none());

    // Legitimate simple <mask> (no nested isolated groups inside mask) still renders cleanly.
    let valid_mask = r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 80 40"><defs><mask id="m"><rect width="80" height="40" fill="#fff"/></mask></defs><g mask="url(#m)"><circle cx="40" cy="20" r="14" fill="#f05a28"/></g></svg>"##;
    assert!(export_svg_bytes(valid_mask, png_opts).is_some());

    // SEC-R2-04: 1,000 unmapped PUA <text> elements must complete cleanly without disk font-scan I/O.
    let mut pua_svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40" viewBox="0 0 120 40">"#,
    );
    for _ in 0..1_000 {
        pua_svg.push_str("<text x=\"4\" y=\"20\">&#xE000;</text>");
    }
    pua_svg.push_str("</svg>");
    let pua_png = export_svg_bytes(&pua_svg, png_opts).expect("PUA text rasterizes cleanly");
    assert!(image::load_from_memory_with_format(&pua_png, image::ImageFormat::Png).is_ok());
}

#[tokio::test]
async fn render_svg_blocks_r3_dash_bombs() {
    let app = test_router(Some("tok")).await;
    let png_opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 2.0,
        padding: 12,
        dark: true,
    };

    // SEC-R3-01a: Huge-coordinate cubic Bezier dashed path (ContourMeasureIter OOM bomb).
    let cubic_coord_bomb = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><path d="M0 0{}" fill="none" stroke="#000" stroke-dasharray="1 1"/></svg>"##,
        " C1e15 0 0 1e15 1e15 1e15".repeat(20)
    );
    assert!(export_svg_bytes(&cubic_coord_bomb, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": cubic_coord_bomb, "format": "png" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // SEC-R3-01b: Ordinary 0..10 cubic curve under extreme scale transform (tiny tolerance OOM).
    let scaled_curve_bomb = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><g transform="scale(1e12)"><path d="M0 0 C10 0 0 10 10 10" fill="none" stroke="#000" stroke-dasharray="1 1"/></g></svg>"##;
    assert!(export_svg_bytes(scaled_curve_bomb, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": scaled_curve_bomb, "format": "webp" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // SEC-R3-01c: Single-path and multi-path tiny-dasharray CPU bombs + oversized dasharray.
    let tiny_dash_bomb = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20"><path d="M0 10 H100" fill="none" stroke="#000" stroke-width="4" stroke-linecap="round" stroke-dasharray="0.0001 0.0001"/></svg>"##;
    assert!(export_svg_bytes(tiny_dash_bomb, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": tiny_dash_bomb, "format": "png" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let cumulative_dash_bomb = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{}</svg>"#,
        r##"<path d="M0 10 H100" fill="none" stroke="#000" stroke-dasharray="0.2 0.2"/>"##
            .repeat(200)
    );
    assert!(export_svg_bytes(&cumulative_dash_bomb, png_opts).is_none());

    let long_dasharray = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20"><path d="M0 10 H100" fill="none" stroke="#000" stroke-dasharray="{}"/></svg>"##,
        "2 2 ".repeat(20).trim()
    );
    assert!(export_svg_bytes(&long_dasharray, png_opts).is_none());

    // Legitimate dashed Bezier curve still rasterizes cleanly.
    let valid_dashed = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="60" viewBox="0 0 100 60"><path d="M10 30 C30 5 70 55 90 30" fill="none" stroke="#f05a28" stroke-width="2" stroke-dasharray="5 4"/></svg>"##;
    let dashed_png =
        export_svg_bytes(valid_dashed, png_opts).expect("valid dashed Bezier exports cleanly");
    assert!(image::load_from_memory_with_format(&dashed_png, image::ImageFormat::Png).is_ok());
}

#[tokio::test]
async fn render_svg_preserves_large_mermaid_exports_while_capping_general_layers() {
    let app = test_router(Some("tok")).await;
    let png_opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 2.0,
        padding: 12,
        dark: true,
    };

    // SEC-R3-02a: 40-edge Mermaid flowchart (>32 arrowhead markers) exports cleanly to PNG/WebP/JPG.
    let mut big_flow = String::from("flowchart TD\n");
    for i in 0..40 {
        let _ = writeln!(big_flow, "  N{i}[Step {i}] --> N{}[Step {}]", i + 1, i + 1);
    }
    for (fmt, img_fmt) in [
        ("png", image::ImageFormat::Png),
        ("webp", image::ImageFormat::WebP),
        ("jpg", image::ImageFormat::Jpeg),
    ] {
        let (status, _, body) = post_render(
            &app,
            "/api/render/svg",
            Some("tok"),
            serde_json::json!({
                "kind": "mermaid",
                "source": big_flow,
                "theme": "dark",
                "format": fmt,
                "scale": 2
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "40-edge flowchart must export as {fmt}"
        );
        assert!(image::load_from_memory_with_format(&body, img_fmt).is_ok());
    }

    // SEC-R3-02b: 50-message Mermaid sequence diagram (dashed lifelines + >32 arrows) exports cleanly.
    let mut big_seq = String::from("sequenceDiagram\n");
    for i in 0..50 {
        let arrow = if i % 2 == 0 { "->>" } else { "-->>" };
        let _ = writeln!(big_seq, "  Alice{arrow}Bob: Msg {i}");
    }
    let (status, _, body) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({
            "kind": "mermaid",
            "source": big_seq,
            "theme": "light",
            "format": "png",
            "scale": 2
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(image::load_from_memory_with_format(&body, image::ImageFormat::Png).is_ok());

    // SEC-R3-02c: General non-marker isolated-group bomb (>32 translucent groups) stays rejected.
    let many_opacity_groups = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">{}</svg>"#,
        r##"<g opacity="0.9"><rect x="10" y="10" width="180" height="180" fill="#f05a28"/></g>"##
            .repeat(35)
    );
    assert!(export_svg_bytes(&many_opacity_groups, png_opts).is_none());
}

#[tokio::test]
async fn render_svg_blocks_r4_non_dashed_stroker_and_stroked_text_bombs() {
    let app = test_router(Some("tok")).await;
    let png_opts = ExportOptions {
        format: ExportFormat::Png,
        background: ExportBackground::Transparent,
        scale: 2.0,
        padding: 8,
        dark: true,
    };

    // SEC-R4-01a: Non-dashed stroked Bezier under extreme scale transform.
    let scaled_quad = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><g transform="scale(1e10)"><path d="M0 0 Q5 10 10 0" fill="none" stroke="#000" stroke-width="2"/></g></svg>"##;
    assert!(export_svg_bytes(scaled_quad, png_opts).is_none());
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({ "kind": "svg", "source": scaled_quad, "format": "png" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // SEC-R4-01b: Huge stroke-width on non-dashed and dashed curves, high-offset ULP exhaustion,
    // and pre-validation isolated-group layer_bounding_box() trap.
    let r4_01_payloads = [
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path d="M0 0 Q5 10 10 0" fill="none" stroke="#000" stroke-width="1e7"/></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path d="M0 0 Q5 10 10 0" fill="none" stroke="#000" stroke-width="1e7" stroke-dasharray="10 10"/></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g transform="scale(1000)"><path d="M900000 0 Q900005 10 900010 0" fill="none" stroke="#000" stroke-width="1"/></g></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g transform="scale(500)"><path d="M600 0 Q605 10 610 0" fill="none" stroke="#000" stroke-width="1"/></g></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g opacity="0.5"><path d="M0 0 Q5 10 10 0" fill="none" stroke="#000" stroke-width="1e7"/></g></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g opacity="0.5"><g transform="scale(1e10)"><path d="M0 0 C5 10 10 0 15 10" fill="none" stroke="#000" stroke-width="2"/></g></g></svg>"##,
    ];
    for payload in r4_01_payloads {
        assert!(
            export_svg_bytes(payload, png_opts).is_none(),
            "SEC-R4-01 payload must be rejected: {payload}"
        );
    }

    // SEC-R4-02a: Stroked <text> with extreme font-size / stroke-width, compounded relative
    // font-size, viewBox-percent stroke-width, inherited em stroke-width, high offsets, and
    // entity-encoded font-size must be rejected BEFORE usvg::Tree::from_str runs.
    let nested_xx_large = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{}<text stroke="#000">O</text>{}</svg>"##,
        r#"<g font-size="xx-large">"#.repeat(10),
        "</g>".repeat(10)
    );
    let stroked_text_flood = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text stroke="#000">{}</text></svg>"##,
        "@".repeat(1_000)
    );
    let unstroked_text_flood = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text>{}</text></svg>"#,
        "@".repeat(5_000)
    );
    let r4_02_payloads: Vec<&str> = vec![
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="0" y="50" font-size="1e7" stroke="#000" stroke-width="1e6">OOOOOOOOOO</text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g font-size="1000%" stroke="#000"><g font-size="1000%"><text x="0" y="50">OOOO</text></g></g></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 1e7 1e7"><text x="0" y="50" stroke="#000" stroke-width="1%">O</text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g stroke-width="10em"><text font-size="200" stroke="#000">O</text></g></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="1e7" y="50" stroke="#000">O</text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="1e7" y="50"><tspan stroke="#000">O</tspan></text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="0" y="50" dx="1e7" stroke="#000">OO</text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="0" y="50" letter-spacing="1e7" stroke="#000">OO</text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text font-size="&#49;e7" stroke="#000">O</text></svg>"##,
        &nested_xx_large,
        &stroked_text_flood,
        &unstroked_text_flood,
    ];
    for payload in r4_02_payloads {
        assert!(
            export_svg_bytes(payload, png_opts).is_none(),
            "SEC-R4-02 payload must be rejected: {}",
            &payload[..payload.len().min(160)]
        );
    }
    let (status, _, _) = post_render(
        &app,
        "/api/render/svg",
        Some("tok"),
        serde_json::json!({
            "kind": "svg",
            "source": r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text x="0" y="50" font-size="1e7" stroke="#000" stroke-width="1e6">OOOO</text></svg>"##,
            "format": "png"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Legitimate non-dashed curved stroke in translucent group, modest stroked <text>, and
    // percentage-centered unstroked <text> all continue to rasterize cleanly.
    for valid in [
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="60" viewBox="0 0 100 60"><g opacity="0.8"><path d="M10 30 Q50 5 90 30" fill="none" stroke="#f05a28" stroke-width="3"/></g></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40" viewBox="0 0 120 40"><text x="12" y="28" font-size="20" fill="#fff" stroke="#000" stroke-width="1">Halo</text></svg>"##,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40" viewBox="0 0 120 40"><text x="50%" y="50%" font-size="120%" text-anchor="middle" fill="#fff">Centered</text></svg>"##,
    ] {
        let png = export_svg_bytes(valid, png_opts).expect("valid SVG exports cleanly");
        assert!(image::load_from_memory_with_format(&png, image::ImageFormat::Png).is_ok());
    }
}
