//! Regression and security hardening tests for Redstart's SVG sanitizer,
//! Mermaid chart/Gantt renderers, and `/api/render/svg` concurrency controls.

use std::sync::mpsc;
use std::time::Duration;

use axum::http::StatusCode;
use redstart_server::render_svg::{
    MAX_RENDER_SOURCE_BYTES, MAX_SVG_OUTPUT_BYTES, acquire_and_run_blocking, render_svg_cached,
};
use redstart_server::render_svg_sanitize::sanitize_raw_svg;
use tokio::sync::Semaphore;

fn assert_no_nan_or_inf(svg: &str, context: &str) {
    assert!(!svg.contains("NaN"), "SVG emitted NaN ({context}): {svg}");
    assert!(!svg.contains("Dinf"), "SVG emitted Dinf ({context}): {svg}");
    assert!(
        !svg.contains("\"inf\"") && !svg.contains("=inf"),
        "SVG emitted inf coordinate ({context}): {svg}"
    );
}

#[test]
fn rejects_unsupported_mermaid_and_escapes_xss_and_xml_nonchars() {
    assert!(render_svg_cached("mermaid", "unknownChart\n  title Demo", true).is_none());
    let xss = render_svg_cached(
        "mermaid",
        "flowchart TD\n  A[\"<script>alert(1)</script>\u{FFFE}\u{FFFF}\"] --> B[Safe]",
        true,
    )
    .expect("escaped flowchart");
    assert!(!xss.contains("<script>"));
    assert!(xss.contains("&lt;script&gt;"));
    assert!(!xss.contains('\u{FFFE}'));
    assert!(!xss.contains('\u{FFFF}'));
}

#[test]
fn handles_deep_delimiter_chain_and_large_math_without_amplification() {
    let big_chain = "\\big".repeat(8_192);
    let _ = render_svg_cached("math", &big_chain, true);

    let repeated_lt = "<".repeat(MAX_RENDER_SOURCE_BYTES);
    if let Some(svg) = render_svg_cached("math", &repeated_lt, true) {
        assert!(svg.len() <= MAX_SVG_OUTPUT_BYTES);
    }
}

#[test]
fn sanitize_raw_svg_blocks_control_char_and_nonchar_smuggling() {
    let payloads = [
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"ur\u{0001}l(https://external.example/p.svg#g)\"/></svg>",
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"u\u{0000}rl(https://external.example/p.svg#g)\"/></svg>",
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"ur\u{FFFE}l(https://external.example/p.svg#g)\"/></svg>",
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"ur\u{FFFF}l(https://external.example/p.svg#g)\"/></svg>",
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"ur\rl(https://external.example/p.svg#g)\"/></svg>",
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"ur\rl(da\rta:image/svg+xml,abc)\"/></svg>",
        "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"ur\rl(#g)\"/></svg>",
    ];
    for payload in payloads {
        assert!(
            sanitize_raw_svg(payload).is_none(),
            "control/nonchar smuggling must be rejected: {payload:?}"
        );
    }

    // Standard CRLF-formatted SVG remains supported.
    let crlf = sanitize_raw_svg(
        "<svg viewBox=\"0 0 10 10\">\r\n  <rect width=\"10\" height=\"10\"/>\r\n</svg>",
    )
    .expect("CRLF SVG should succeed");
    assert!(!crlf.contains('\r'));
}

#[test]
fn sanitize_raw_svg_blocks_entity_css_escape_and_image_set_bypasses() {
    let payloads = [
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="&#117;rl(https://attacker.example/beacon#a)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="&#x75;rl(https://attacker.example/beacon#a)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="&#x0000000000000075;rl(https://attacker.example/beacon#a)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" mask="url&#40;https://external.example/t.png)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="&#x75;rl(&#x64;ata:image/svg+xml,abc)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="\75 rl(https://external.example/p.svg#g)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="&#x5C;75rl(https://external.example/p.svg#g)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" mask="image-set('https://external.example/t.png' 1x)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" mask="-webkit-image-set('x.png' 1x)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" mask="cross-fade(url(#a), 'b.png')"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" mask="src('t.png')"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="url(#bad/id)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="url(#)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" aria-label="url(#g)"/></svg>"#,
    ];
    for payload in payloads {
        assert!(
            sanitize_raw_svg(payload).is_none(),
            "bypass payload must be rejected: {payload}"
        );
    }

    // Valid local fragment paint/clip/marker references continue to pass.
    let valid = sanitize_raw_svg(
        r#"<svg viewBox="0 0 100 40"><rect width="100" height="40" fill="url(#grad_1-a) #fff" clip-path="url('#clip-1')" marker-end="url(#arrow)"/></svg>"#,
    )
    .expect("valid local fragment refs");
    assert!(valid.contains("url(#grad_1-a) #fff"));
    assert!(valid.contains("url(#arrow)"));
}

#[test]
fn sanitize_raw_svg_emits_well_formed_xml_and_androidsvg_compat() {
    let bare_amp = sanitize_raw_svg(
        r#"<svg viewBox="0 0 140 40"><text x="70" y="24">Web & Android</text></svg>"#,
    )
    .expect("bare amp escaped");
    assert!(bare_amp.contains("Web &amp; Android"));

    let existing_amp =
        sanitize_raw_svg(r#"<svg viewBox="0 0 140 40"><text x="70" y="24">R&amp;D</text></svg>"#)
            .expect("existing amp preserved without double escape");
    assert!(existing_amp.contains("R&amp;D"));
    assert!(!existing_amp.contains("&amp;amp;"));

    let cdata_close =
        sanitize_raw_svg(r#"<svg viewBox="0 0 140 40"><text x="70" y="24">a]]>b</text></svg>"#)
            .expect("]]> escaped");
    assert!(!cdata_close.contains("]]>"));
    assert!(cdata_close.contains("a]]&gt;b"));

    let html_entity = sanitize_raw_svg(
        r#"<svg viewBox="0 0 140 40"><text x="70" y="24">a &nbsp; b</text></svg>"#,
    )
    .expect("unknown named entity escaped");
    assert!(html_entity.contains("a &amp;nbsp; b"));

    let attr_amp = sanitize_raw_svg(
        r#"<svg viewBox="0 0 10 10"><rect aria-label="A & B" width="10" height="10"/></svg>"#,
    )
    .expect("attr amp escaped");
    assert!(attr_amp.contains(r#"aria-label="A &amp; B""#));

    // Illegal XML 1.0 numeric character references are rejected.
    for bad in [
        "<svg><text>&#0;</text></svg>",
        "<svg><text>&#1;</text></svg>",
        "<svg><text>&#xD800;</text></svg>",
        "<svg><text>&#xFFFE;</text></svg>",
        r#"<svg><rect aria-label="&#13;" width="10" height="10"/></svg>"#,
    ] {
        assert!(
            sanitize_raw_svg(bad).is_none(),
            "illegal numeric char ref must be rejected: {bad}"
        );
    }

    // Duplicate attributes (exact or case-folded) are rejected.
    for dup in [
        r#"<svg viewBox="0 0 10 10"><rect width="10" width="20" height="10"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect width="10" WIDTH="20" height="10"/></svg>"#,
        r#"<svg viewBox="0 0 10 10" viewbox="0 0 20 20"></svg>"#,
    ] {
        assert!(
            sanitize_raw_svg(dup).is_none(),
            "duplicate attribute must be rejected: {dup}"
        );
    }

    // Untrimmed xmlns and SVG 2 marker orient are normalized cleanly.
    let norm = sanitize_raw_svg(
        r#"<svg xmlns=" http://www.w3.org/2000/svg " viewBox="0 0 10 10"><defs><marker id="m" orient=" auto-start-reverse "><path d="M0 0 L5 5"/></marker></defs></svg>"#,
    )
    .expect("trimmed xmlns and orient");
    assert!(norm.contains(r#"xmlns="http://www.w3.org/2000/svg""#));
    assert!(!norm.contains("auto-start-reverse"));
    assert!(norm.contains(r#"orient="auto""#));

    // SEC-01 / SEC-R2-01 / SEC-R2-02: Chained, inherited, nested, or amplified resource defs
    // are rejected by the sanitizer.
    for dag in [
        r#"<svg viewBox="0 0 10 10"><defs><marker id="m1"><path d="M0 0 L1 1" marker-end="url(#m2)"/></marker></defs></svg>"#,
        r#"<svg viewBox="0 0 10 10"><defs><mask id="k1"><rect width="10" height="10" mask="url(#k2)"/></mask></defs></svg>"#,
        r#"<svg viewBox="0 0 10 10"><defs><clipPath id="c1" clip-path="url(#c2)"><rect width="10" height="10"/></clipPath></defs></svg>"#,
        r#"<svg viewBox="0 0 10 10"><defs><marker id="m1"><marker id="m2"><path d="M0 0 L1 1"/></marker></marker></defs></svg>"#,
        r#"<svg viewBox="0 0 10 10"><g marker-end="url(#m2)"><marker id="m1"><path d="M0 0 L1 1"/></marker></g></svg>"#,
        r#"<svg viewBox="0 0 10 10" marker-start="url(#m1)"><defs><marker id="m1"><path d="M0 0 L1 1"/></marker></defs></svg>"#,
        r#"<svg viewBox="0 0 10 10"><path d="M0 0 L1 1" marker-end="url(#m2)"><marker id="m1"><path d="M0 0 L1 1"/></marker></path></svg>"#,
        r#"<svg viewBox="0 0 10 10"><defs><marker id="m1"><path d="M0 0 L1 1"/></marker></defs><path d="M0 0 L5 5 L10 10" marker-mid="url(#m1)"/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><defs><marker id="m1"><text>boom</text></marker></defs></svg>"#,
        // SEC-R4-02: Extreme/compounded font-size and dangerous stroked <text> rejected.
        r##"<svg viewBox="0 0 100 100"><text x="0" y="50" font-size="1e7" stroke="#000" stroke-width="1e6">O</text></svg>"##,
        r##"<svg viewBox="0 0 100 100"><g font-size="1000%" stroke="#000"><g font-size="1000%"><text>O</text></g></g></svg>"##,
        r##"<svg viewBox="0 0 100 100"><text x="1e7" y="50"><tspan stroke="#000">O</tspan></text></svg>"##,
    ] {
        assert!(
            sanitize_raw_svg(dag).is_none(),
            "nested/chained/inherited resource def must be rejected: {dag}"
        );
    }
}

#[test]
fn gantt_unbounded_durations_never_panic_or_emit_nan() {
    let cases = [
        "gantt\n  T1 : 2025-01-01, 1e19d",
        "gantt\n  T1 : 2025-01-01, 1e308w",
        "gantt\n  A : 1e308w\n  B : 1d",
        "gantt\n  A : 1e300d\n  B : 1e300d",
        "gantt\n  A : 2026-01-01, 1e308h",
    ];
    for src in cases {
        if let Some(svg) = render_svg_cached("mermaid", src, true) {
            assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
            assert_no_nan_or_inf(&svg, src);
            assert!(
                !svg.contains("00000000000000000000"),
                "unbounded tick text in {src}"
            );
        }
    }
}

#[test]
fn xychart_and_pie_extreme_floats_never_emit_nan_or_unbounded_ticks() {
    for src in [
        "xychart-beta\n  y-axis -1e308 --> 1e308\n  bar [1e308]",
        "xychart-beta\n  bar [-1e308, 1e308]",
        "xychart-beta\n  line [-1e308, 1e308]",
        "xychart-beta\n  bar [1.7e308]",
    ] {
        assert!(
            render_svg_cached("mermaid", src, true).is_none(),
            "extreme out-of-range xychart should be rejected cleanly: {src}"
        );
    }

    let valid_with_bad_axis = render_svg_cached(
        "mermaid",
        "xychart-beta\n  y-axis -1e308 --> 1e308\n  bar [10, 20]",
        true,
    )
    .expect("valid bars with out-of-range axis falls back cleanly");
    assert_no_nan_or_inf(&valid_with_bad_axis, "bad axis fallback");

    let large_finite = render_svg_cached("mermaid", "xychart-beta\n  bar [1e15, -1e15]", true)
        .expect("large bounded finite xychart");
    assert_no_nan_or_inf(&large_finite, "large bounded xychart");
    assert!(
        large_finite.contains("e15"),
        "expected compact scientific tick notation: {large_finite}"
    );

    let pie = render_svg_cached(
        "mermaid",
        "pie showData\n  \"Huge\" : 1e308\n  \"Normal\" : 10",
        true,
    )
    .expect("pie ignores extreme out-of-range slice");
    assert_no_nan_or_inf(&pie, "pie extreme value");
    assert!(pie.contains("Normal"));
}

#[tokio::test]
async fn render_permit_stays_held_across_client_disconnect_and_saturates_with_503() {
    static TEST_SEM: Semaphore = Semaphore::const_new(1);

    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();

    let handle = tokio::spawn(async move {
        acquire_and_run_blocking(
            &TEST_SEM,
            Duration::from_secs(2),
            || None,
            move || {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
                None
            },
        )
        .await
    });

    // Wait until the blocking closure is actively running with the permit.
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(2)))
        .await
        .expect("join")
        .expect("blocking task started");

    // Simulate HTTP client disconnect by aborting the handler future.
    handle.abort();
    let _ = handle.await;

    // Permit MUST still be held while the blocking closure has not exited.
    assert_eq!(TEST_SEM.available_permits(), 0);
    let saturated =
        acquire_and_run_blocking(&TEST_SEM, Duration::from_millis(40), || None, || None).await;
    assert_eq!(saturated, Err(StatusCode::SERVICE_UNAVAILABLE));

    // Allow the blocking closure to finish and confirm the permit is released.
    release_tx.send(()).expect("release blocking task");
    let _permit = tokio::time::timeout(Duration::from_secs(2), TEST_SEM.acquire())
        .await
        .expect("permit released after blocking work completes")
        .expect("semaphore open");
}
