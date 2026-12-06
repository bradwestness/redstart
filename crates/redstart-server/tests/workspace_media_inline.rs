use std::path::PathBuf;
use std::process::Command;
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

const WORKSPACE_MEDIA_JS_TEST: &str = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');
const dir = process.env.RS_JS_DIR;

const downloads = [];
const fetchedUrls = [];
const ctx = vm.createContext({
  console,
  Map,
  Set,
  Promise,
  basePrefix: '/acp',
  token: '',
  state: { cwd: '/var/home/dev/repo' },
  authHeaders: () => ({}),
  escapeHtml: (s) => String(s || '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;'),
  lucideSvg: (name) => `<svg data-icon="${name}"></svg>`,
  safeEncodeURIComponent: (s) => encodeURIComponent(String(s || '')),
  downloadWorkspaceFile: (p, c) => downloads.push([p, c]),
  URL: { createObjectURL: () => 'blob:mock-1', revokeObjectURL: () => {} },
  fetch: async (url) => {
    fetchedUrls.push(url);
    if (url.includes('sanitize=1')) {
      return {
        ok: true,
        headers: { get: () => 'image/svg+xml; charset=utf-8' },
        text: async () => '<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>',
      };
    }
    return { ok: true, blob: async () => ({ size: 128 }) };
  },
});

vm.runInContext(fs.readFileSync(path.join(dir, 'tool_media.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'workspace_media.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'markdown.js'), 'utf8'), ctx);

// 1. Resolution across file://, relative, absolute, and rejections
const relImg = ctx.resolveMarkdownWorkspaceMedia('./screenshots/demo.png');
assert.strictEqual(relImg.mediaKind, 'image');
assert.strictEqual(relImg.fetchCwd, '/var/home/dev/repo');
assert.strictEqual(relImg.fetchPath, 'screenshots/demo.png');

const fileUriAudio = ctx.resolveMarkdownWorkspaceMedia('file:///home/dev/repo/audio/note.mp3');
assert.strictEqual(fileUriAudio.mediaKind, 'audio');
assert.strictEqual(fileUriAudio.fetchCwd, '/var/home/dev/repo');
assert.strictEqual(fileUriAudio.fetchPath, 'audio/note.mp3');

const absVideo = ctx.resolveMarkdownWorkspaceMedia('/var/home/dev/repo/out/clip.mp4');
assert.strictEqual(absVideo.mediaKind, 'video');
assert.strictEqual(absVideo.fetchPath, 'out/clip.mp4');

const localSvg = ctx.resolveMarkdownWorkspaceMedia('assets/logo.svg');
assert.strictEqual(localSvg.mediaKind, 'svg');

// Reject external, traversal, javascript:, and non-media extensions
assert.strictEqual(ctx.resolveMarkdownWorkspaceMedia('https://example.com/a.png'), null);
assert.strictEqual(ctx.resolveMarkdownWorkspaceMedia('javascript:alert(1).png'), null);
assert.strictEqual(ctx.resolveMarkdownWorkspaceMedia('../secret.png'), null);
assert.strictEqual(ctx.resolveMarkdownWorkspaceMedia('./README.md'), null);

// 2. Markdown rendering emits workspace media cards and preserves external https images
const mdHtml = ctx.renderMarkdown([
  '![Demo Shot](./screenshots/demo.png)',
  '![Voice Clip](file:///home/dev/repo/audio/note.mp3)',
  '![External](https://example.com/pic.png)',
].join('\n\n'));
assert.ok(mdHtml.includes('rs-ws-media-card'), 'should emit workspace media card');
assert.ok(mdHtml.includes('data-media-kind="image"'));
assert.ok(mdHtml.includes('data-media-kind="audio"'));
assert.ok(mdHtml.includes('https://example.com/pic.png'), 'external image should still render');

// 3. Direct streaming audio in cookie mode + sanitized SVG data URI hydration
const createdEls = [];
ctx.document = {
  createElement: (tag) => {
    const el = { tagName: tag.toUpperCase(), style: {}, children: [], appendChild(c) { this.children.push(c); } };
    createdEls.push(el);
    return el;
  },
  querySelectorAll: () => [],
};
const stage = { innerHTML: '', children: [], appendChild(c) { this.children.push(c); } };
const dlBtn = {};
const audioCard = {
  isConnected: true,
  classList: { contains: (c) => c === 'rs-ws-media-card' },
  dataset: {
    mediaKey: encodeURIComponent(fileUriAudio.key),
    mediaKind: 'audio',
    mediaCwd: encodeURIComponent(fileUriAudio.fetchCwd),
    mediaPath: encodeURIComponent(fileUriAudio.fetchPath),
    mediaName: 'note.mp3',
    mediaMime: 'audio/mpeg',
    mediaBadge: 'MP3',
    mediaAlt: 'Voice Clip',
  },
  querySelector: (sel) => (sel === '.rs-ws-media-stage' ? stage : (sel === '.rs-ws-media-dl' ? dlBtn : null)),
};
ctx.hydrateWorkspaceMediaCard(audioCard);
assert.strictEqual(stage.children.length, 1);
assert.strictEqual(stage.children[0].tagName, 'AUDIO');
assert.ok(stage.children[0].src.includes('/acp/workspace/raw?cwd='), 'cookie mode streams directly for Range scrubbing');
dlBtn.onclick();
assert.deepStrictEqual(downloads, [['audio/note.mp3', '/var/home/dev/repo']]);

(async () => {
  const svgStage = { innerHTML: '', children: [], appendChild(c) { this.children.push(c); } };
  const svgCard = {
    isConnected: true,
    classList: { contains: (c) => c === 'rs-ws-media-card' },
    dataset: {
      mediaKey: encodeURIComponent(localSvg.key),
      mediaKind: 'svg',
      mediaCwd: encodeURIComponent(localSvg.fetchCwd),
      mediaPath: encodeURIComponent(localSvg.fetchPath),
      mediaName: 'logo.svg',
      mediaMime: 'image/svg+xml',
      mediaBadge: 'SVG',
      mediaAlt: 'Logo',
    },
    querySelector: (sel) => (sel === '.rs-ws-media-stage' ? svgStage : null),
  };
  ctx.hydrateWorkspaceMediaCard(svgCard);
  for (let i = 0; i < 20 && svgStage.children.length === 0; i++) {
    await new Promise((r) => setImmediate(r));
  }
  assert.strictEqual(svgStage.children.length, 1);
  assert.strictEqual(svgStage.children[0].tagName, 'IMG');
  assert.ok(svgStage.children[0].src.startsWith('data:image/svg+xml;charset=utf-8,'));
  assert.ok(fetchedUrls.some((u) => u.includes('sanitize=1')));

  // 4. Angle-bracket paths with spaces/parentheses & linked workspace media (F3/P3)
  const spaced = ctx.resolveMarkdownWorkspaceMedia('<screenshots/my demo (1).png>');
  assert.strictEqual(spaced.fetchPath, 'screenshots/my demo (1).png');
  assert.strictEqual(ctx.resolveMarkdownWorkspaceMedia('screenshots/my demo.png'), null);
  const linkedMd = ctx.renderMarkdown('[![Clip](./clips/demo.mp4)](file:///home/dev/repo/clips/demo.mp4)');
  assert.ok(linkedMd.includes('rs-ws-media-card'));
  assert.ok(!linkedMd.includes('rs-file-link'), 'linked workspace media must not be wrapped in conflicting anchor');
  const inlineMd = ctx.renderMarkdown('See ![Shot](<screenshots/my demo (1).png>) for details.');
  assert.ok(inlineMd.includes('<span class="rs-ws-media-card"'), 'inline media inside <p> must use phrasing <span>');
  assert.ok(inlineMd.includes('for details.'), 'trailing paragraph text must be preserved');
  assert.ok(!inlineMd.includes('<div class="rs-ws-media-card"'), 'inline media must not inject <div> into <p>');
  const extBracket = ctx.renderMarkdown('![Logo](<https://example.com/logo.png>)');
  assert.ok(extBracket.includes('src="https://example.com/logo.png"'));

  // 5. Standalone media line following text breaks paragraph cleanly (F2)
  const afterText = ctx.renderMarkdown('Look below:\n![Demo](./screenshots/demo.png)');
  assert.ok(afterText.startsWith('<p>Look below:</p><div class="rs-ws-media-card"'));

  // 6. teardownMediaElements pauses/clears <audio> and <video> (R1-WEB-MEDIA-TEARDOWN-LEAK)
  let paused = 0, removedSrc = 0, loaded = 0;
  const mockAudio = {
    tagName: 'AUDIO',
    pause() { paused++; },
    removeAttribute(a) { if (a === 'src') removedSrc++; },
    load() { loaded++; },
  };
  ctx.teardownMediaElements({ querySelectorAll: (sel) => (sel === 'audio, video' ? [mockAudio] : []) });
  assert.strictEqual(paused, 1);
  assert.strictEqual(removedSrc, 1);
  assert.strictEqual(loaded, 1);

  // 7. toolMediaBlobCache mount grace prevents TOCTOU eviction before DOM mount (R1-BLOB-EVICT-TOCTOU)
  const revoked = [];
  let blobSeq = 0;
  ctx.URL = {
    createObjectURL: () => `blob:grace-${++blobSeq}`,
    revokeObjectURL: (u) => revoked.push(u),
  };
  const b1 = ctx.putToolMediaBlob('k1', { size: 15 * 1024 * 1024 });
  const b2 = ctx.putToolMediaBlob('k2', { size: 15 * 1024 * 1024 });
  const b3 = ctx.putToolMediaBlob('k3', { size: 15 * 1024 * 1024 });
  assert.ok(b1 && b2 && b3);
  assert.strictEqual(revoked.length, 0, 'freshly created blobs inside grace window must not be evicted before DOM mount');

  // 8. replaceInnerHtmlPreservingMedia preserves already-hydrated cards during streaming patch
  let swapped = false;
  const preservedCard = {
    isConnected: true,
    _rsMediaKey: fileUriAudio.key,
    classList: { contains: (c) => c === 'rs-ws-media-card' },
    dataset: {
      mediaKey: encodeURIComponent(fileUriAudio.key),
      mediaCwd: encodeURIComponent(fileUriAudio.fetchCwd),
      mediaPath: encodeURIComponent(fileUriAudio.fetchPath),
    },
    querySelector: () => null,
  };
  const placeholderCard = {
    dataset: { mediaKey: encodeURIComponent(fileUriAudio.key) },
    replaceWith(node) { if (node === preservedCard) swapped = true; },
  };
  let phase = 0;
  const container = {
    set innerHTML(_) { phase = 1; },
    querySelectorAll: (sel) => {
      if (sel !== '.rs-ws-media-card') return [];
      return phase === 0 ? [preservedCard] : [placeholderCard];
    },
  };
  ctx.replaceInnerHtmlPreservingMedia(container, '<span class="rs-ws-media-card"></span> more text');
  assert.strictEqual(swapped, true, 'already-hydrated inline card must be preserved across innerHTML patch');

  // 9. Prototype property names as file extensions must never match MIME maps or throw (R3)
  for (const protoExt of ['constructor', '__proto__', 'toString', 'valueOf', 'hasOwnProperty']) {
    const file = `foo.${protoExt}`;
    assert.strictEqual(ctx.wsMediaMimeFromExt(file), null, `wsMediaMimeFromExt must reject .${protoExt}`);
    assert.strictEqual(ctx.resolveMarkdownWorkspaceMedia(file), null, `resolveMarkdownWorkspaceMedia must reject .${protoExt}`);
    const standalone = ctx.renderMarkdown(`![diagram](${file})`);
    assert.ok(!standalone.includes('rs-ws-media-card'), `standalone .${protoExt} must not emit media card`);
    const inline = ctx.renderMarkdown(`See ![diagram](${file}) here.`);
    assert.ok(!inline.includes('rs-ws-media-card'), `inline .${protoExt} must not emit media card`);
    assert.strictEqual(ctx.mediaMimeFromExt(file), null, `mediaMimeFromExt must reject .${protoExt}`);
    assert.strictEqual(
      ctx.resolveToolMediaTarget(`Read ${file}`, 'read', '', '/var/home/dev/repo'),
      null,
      `resolveToolMediaTarget must reject .${protoExt}`,
    );
  }
})().catch((err) => { console.error(err); process.exit(1); });
"#;

#[test]
fn web_ui_workspace_media_js_resolves_renders_and_hydrates_media_cards() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js");
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(WORKSPACE_MEDIA_JS_TEST)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "Node workspace_media.js test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

const WORKSPACE_MEDIA_R2_JS_TEST: &str = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');

const dir = process.env.RS_JS_DIR;

// 1. R2-WEB-SESSION-TEARDOWN-BYPASS + R2-TIMELINE-TRIM-MEDIA-TEARDOWN:
//    Uncached selectSession and timeline/tool-group tail trimming must call teardownMediaElements.
{
  const teardownCalls = [];
  const makeNode = (tag, extra = {}) => {
    const node = {
      tagName: tag.toUpperCase(),
      dataset: {},
      style: {},
      children: [],
      classList: {
        _set: new Set(extra.classes || []),
        add(c) { this._set.add(c); },
        remove(c) { this._set.delete(c); },
        toggle(c, on) { if (on) this._set.add(c); else this._set.delete(c); },
        contains(c) { return this._set.has(c); },
      },
      append(...kids) { kids.forEach((k) => this.appendChild(k)); },
      appendChild(k) { k._parent = this; this.children.push(k); return k; },
      prepend(k) { k._parent = this; this.children.unshift(k); return k; },
      replaceWith(n) {
        if (!this._parent) return;
        const i = this._parent.children.indexOf(this);
        if (i >= 0) { n._parent = this._parent; this._parent.children[i] = n; }
      },
      remove() {
        if (!this._parent) return;
        const i = this._parent.children.indexOf(this);
        if (i >= 0) this._parent.children.splice(i, 1);
      },
      get lastElementChild() { return this.children[this.children.length - 1] || null; },
      querySelector: () => null,
      querySelectorAll: () => [],
      setAttribute: () => {},
      removeAttribute: () => {},
      addEventListener: () => {},
      ...extra,
    };
    return node;
  };

  const tl = makeNode('div', { id: 'rs-timeline', scrollTop: 0, scrollHeight: 100, clientHeight: 100 });
  let innerHtmlSetOrder = [];
  Object.defineProperty(tl, 'innerHTML', {
    get: () => tl._html || '',
    set: (v) => { innerHtmlSetOrder.push('set_innerHTML'); tl._html = v; tl.children = []; },
  });

  const ctx = vm.createContext({
    console, Date, Map, Set, Promise, setTimeout, clearTimeout,
    URLSearchParams,
    window: { location: { hostname: '127.0.0.1', origin: 'http://127.0.0.1:9123' } },
    basePrefix: '',
    WebSocket: { OPEN: 1, CLOSED: 3 },
    state: {
      sessionId: 'sess-A',
      cwd: '/repo',
      items: [],
      planSteps: [],
      usage: null,
      configOptions: [],
      sessions: [],
      sessionCache: new Map(),
      seenTimelineKeys: new Set(),
      expandedDetails: new Set(),
      expandedTopLevelDetails: new Set(),
      pendingRpc: new Map(),
      activeTurns: new Map(),
      ws: { readyState: 1 },
      isPinnedToBottom: true,
      autoScrollingUntil: 0,
      loadSeq: 0,
      activeAgentId: 'agy',
    },
    pttState: { active: false },
    normalizeSession: (s) => s,
    saveCurrentDraft: () => {},
    ttsStop: () => {},
    updateTopbarCwd: () => {},
    persistClientState: () => {},
    upsertLocalSession: () => {},
    restoreDraft: () => {},
    $: (id) => (id === 'rs-timeline' ? tl : makeNode('div', { id })),
    document: {
      createElement: (tag) => makeNode(tag),
      getElementById: (id) => (id === 'rs-timeline' ? tl : null),
      querySelector: () => null,
      querySelectorAll: () => [],
    },
    teardownMediaElements: (root) => {
      innerHtmlSetOrder.push('teardown');
      teardownCalls.push(root);
    },
    renderTimelineLoadingShimmer: () => '<div class="rs-loading-stub"></div>',
    renderPlanBar: () => {},
    renderUsagePill: () => {},
    renderSessions: () => {},
    syncPromptQueueView: () => {},
    updateJumpLatestBtn: () => {},
    syncTabStatus: () => {},
    setLiveActivity: () => {},
    saveSessionCache: () => {},
    updateUrlSessionParam: () => {},
    closeSessionsDrawer: () => {},
    escapeHtml: (s) => String(s || ''),
    lucideSvg: () => '<svg></svg>',
    renderGroupStatusIconHtml: () => '<svg></svg>',
    parseAskQuestionTool: () => null,
    bindDetailsToggle: () => {},
    apiPost: () => new Promise(() => {}),
  });

  vm.runInContext(fs.readFileSync(path.join(dir, 'history.js'), 'utf8'), ctx);
  vm.runInContext(fs.readFileSync(path.join(dir, 'timeline.js'), 'utf8'), ctx);

  // Uncached session switch must call teardownMediaElements(tl) BEFORE overwriting tl.innerHTML.
  const selPromise = ctx.selectSession({ sessionId: 'sess-uncached', cwd: '/repo', agentId: 'agy' });
  selPromise.catch((e) => { console.error(e); process.exit(1); });
  assert.strictEqual(teardownCalls[0], tl, 'selectSession uncached path must teardown #rs-timeline');
  assert.strictEqual(innerHtmlSetOrder[0], 'teardown', 'teardown must run before innerHTML reset');
  assert.strictEqual(innerHtmlSetOrder[1], 'set_innerHTML');

  // Top-level timeline tail trimming must call teardownMediaElements on removed nodes.
  teardownCalls.length = 0;
  const keepNode = makeNode('div');
  keepNode.dataset.rsKey = 'u:0';
  keepNode.dataset.rsSig = '2:hi';
  const trailingMediaNode = makeNode('div');
  trailingMediaNode.dataset.rsKey = 'a:1';
  tl.children = [keepNode, trailingMediaNode];
  keepNode._parent = tl;
  trailingMediaNode._parent = tl;
  ctx.state.items = [{ type: 'user', body: 'hi' }];
  ctx.renderTimeline(false);
  assert.ok(teardownCalls.includes(trailingMediaNode), 'top-level tail trim must teardown removed node');

  // Tool group body trimming must call teardownMediaElements on removed child nodes.
  teardownCalls.length = 0;
  const grpBody = makeNode('div', { classes: ['rs-tool-group-body'] });
  const grpChildKeep = makeNode('div');
  grpChildKeep.dataset.rsKey = 't:t1';
  grpChildKeep.dataset.rsSig = 'completed:4:0:0:0';
  const grpChildDrop = makeNode('div');
  grpChildDrop.dataset.rsKey = 'a:1';
  grpBody.append(grpChildKeep, grpChildDrop);
  const grpNode = makeNode('details', {
    classes: ['rs-tool-group'],
    querySelector: (sel) => (sel === ':scope > .rs-tool-group-body' ? grpBody : null),
  });
  grpNode.dataset.rsKey = 'grp:0';
  grpNode.dataset.rsSig = 'old-sig';
  tl.children = [grpNode];
  grpNode._parent = tl;
  ctx.groupWebTimelineEntries = () => [{
    kind: 'group',
    key: 'grp:0',
    sig: 'new-sig',
    status: 'completed',
    summary: '1 tool',
    toolCount: 1,
    entries: [{ item: { type: 'tool', toolCallId: 't1', title: 'Read', status: 'completed', detail: '' }, idx: 0 }],
  }];
  ctx.state.items = [{ type: 'tool', toolCallId: 't1', title: 'Read', status: 'completed', detail: '' }];
  ctx.renderTimeline(false);
  assert.ok(teardownCalls.includes(grpChildDrop), 'tool-group body trim must teardown removed child node');
}

// 2. R2-STREAM-TABLE-CALLOUT-MEDIA-THRASH:
//    Streaming tables, callouts, and lists must not destroy hydrated media cards on subsequent tokens.
{
  const teardowns = [];
  const hydratedCalls = [];
  let inlinePreserves = 0;

  function makeEl(tag, classes = [], inner = '', children = []) {
    const clsSet = new Set(classes);
    const el = {
      tagName: tag.toUpperCase(),
      className: classes.join(' '),
      classList: {
        contains: (c) => clsSet.has(c),
        add: (c) => clsSet.add(c),
        remove: (c) => clsSet.delete(c),
      },
      dataset: {},
      children: [],
      innerHTML: inner,
      get outerHTML() { return `<${tag} class="${this.className}">${this.innerHTML}</${tag}>`; },
      appendChild(c) { c._parent = this; this.children.push(c); return c; },
      replaceWith(n) {
        if (!this._parent) return;
        const i = this._parent.children.indexOf(this);
        if (i >= 0) { n._parent = this._parent; this._parent.children[i] = n; }
      },
      remove() {
        if (!this._parent) return;
        const i = this._parent.children.indexOf(this);
        if (i >= 0) this._parent.children.splice(i, 1);
      },
      get lastElementChild() { return this.children[this.children.length - 1] || null; },
      get lastChild() { return this.children[this.children.length - 1] || null; },
      hasAttribute: () => false,
      getAttribute: () => '',
      setAttribute: () => {},
      removeAttribute: () => {},
      addEventListener: () => {},
      querySelector(sel) {
        if (sel === 'thead') return this._thead || null;
        if (sel === 'tbody') return this._tbody || null;
        if (sel === '.rs-callout-body') return this._calloutBody || null;
        return null;
      },
      querySelectorAll: () => [],
    };
    children.forEach((c) => el.appendChild(c));
    return el;
  }

  function makeTableWrap(headHtml, rowsSpec) {
    const thead = makeEl('thead', [], headHtml);
    const trs = rowsSpec.map((cells) => {
      const tds = cells.map((c) => makeEl('td', [], c));
      return makeEl('tr', [], cells.map((c) => `<td>${c}</td>`).join(''), tds);
    });
    const tbody = makeEl('tbody', [], trs.map((t) => t.outerHTML).join(''), trs);
    const wrap = makeEl('div', ['rs-table-wrap'], `<table><thead>${headHtml}</thead><tbody>${tbody.innerHTML}</tbody></table>`);
    wrap._thead = thead;
    wrap._tbody = tbody;
    return wrap;
  }

  function makeCallout(bodyHtml) {
    const bodyEl = makeEl('div', ['rs-callout-body'], bodyHtml);
    const callout = makeEl('div', ['rs-callout', 'rs-callout-note'], `<div class="rs-callout-title">Note</div>${bodyEl.outerHTML}`, [bodyEl]);
    callout._calloutBody = bodyEl;
    return callout;
  }

  let nextTemplateChildren = [];
  const ctx = vm.createContext({
    console,
    escapeHtml: (s) => String(s || ''),
    lucideSvg: () => '<svg></svg>',
    safeEncodeURIComponent: encodeURIComponent,
    teardownMediaElements: (n) => teardowns.push(n),
    hydrateWorkspaceMedia: (n) => {
      hydratedCalls.push(n);
      // Simulate hydration mutating innerHTML of mounted media cards so innerHTML != template HTML!
      if (n && n._tbody && n._tbody.children[0] && n._tbody.children[0].children[0]) {
        n._tbody.children[0].children[0].innerHTML = '<span class="rs-ws-media-card"><video src="/raw"></video></span>';
      }
      if (n && n._calloutBody) {
        n._calloutBody.innerHTML = '<span class="rs-ws-media-card"><video src="/raw"></video></span>';
      }
      if (n && n.tagName === 'UL' && n.children[0]) {
        n.children[0].innerHTML = '<span class="rs-ws-media-card"><video src="/raw"></video></span>';
      }
    },
    replaceInnerHtmlPreservingMedia: (el, html) => {
      inlinePreserves += 1;
      el.innerHTML = html;
    },
    document: {
      createElement: (tag) => {
        if (tag === 'template') {
          return { set innerHTML(_) {}, content: { children: nextTemplateChildren } };
        }
        return makeEl(tag);
      },
    },
  });

  vm.runInContext(fs.readFileSync(path.join(dir, 'markdown_extras.js'), 'utf8'), ctx);
  vm.runInContext(fs.readFileSync(path.join(dir, 'markdown.js'), 'utf8'), ctx);

  // A. Table with hydrated media cell in col 0 + streaming text in col 1
  const body = makeEl('div');
  const mediaCellPlain = '<span class="rs-ws-media-card" data-media-key="clip">Loading…</span>';
  const tbl1 = makeTableWrap('<tr><th>Clip</th><th>Notes</th></tr>', [[mediaCellPlain, 'Frame 1']]);
  nextTemplateChildren = [tbl1];
  ctx.patchMarkdownBlocksInPlace(body, '| Clip | Notes |\n| --- | --- |\n| ![C](c.mp4) | Frame 1 |', true, false);
  const mountedTbl = body.children[0];
  const mountedMediaTd = mountedTbl._tbody.children[0].children[0];
  assert.ok(mountedMediaTd.innerHTML.includes('<video'), 'initial mount should hydrate media cell');

  // Next streaming token updates col 1 only -> col 0 MUST remain untouched and zero teardowns occur.
  const tbl2 = makeTableWrap('<tr><th>Clip</th><th>Notes</th></tr>', [[mediaCellPlain, 'Frame 1 looks great']]);
  nextTemplateChildren = [tbl2];
  ctx.patchMarkdownBlocksInPlace(body, '| Clip | Notes |\n| --- | --- |\n| ![C](c.mp4) | Frame 1 looks great |', true, false);
  assert.strictEqual(teardowns.length, 0, 'streaming table cell must never teardown sibling media cell');
  assert.strictEqual(body.children[0], mountedTbl, 'table wrapper must stay mounted in place');
  assert.strictEqual(mountedTbl._tbody.children[0].children[0], mountedMediaTd, 'media <td> must stay identical');
  assert.ok(mountedMediaTd.innerHTML.includes('<video'), 'media <td> must keep hydrated <video>');
  assert.strictEqual(mountedTbl._tbody.children[0].children[1].innerHTML, 'Frame 1 looks great');

  // B. Callout with inline media + streaming follow-up text
  const calloutBody = makeEl('div');
  const c1 = makeCallout(mediaCellPlain);
  nextTemplateChildren = [c1];
  ctx.patchMarkdownBlocksInPlace(calloutBody, '> [!NOTE]\n> ![C](c.mp4)', true, false);
  const mountedCallout = calloutBody.children[0];
  assert.ok(mountedCallout._calloutBody.innerHTML.includes('<video'));

  inlinePreserves = 0;
  const c2 = makeCallout(`${mediaCellPlain}<br>Streaming explanation`);
  nextTemplateChildren = [c2];
  ctx.patchMarkdownBlocksInPlace(calloutBody, '> [!NOTE]\n> ![C](c.mp4)\n> Streaming explanation', true, false);
  assert.strictEqual(teardowns.length, 0, 'streaming callout must never teardown callout wrapper');
  assert.strictEqual(calloutBody.children[0], mountedCallout, 'callout element must stay mounted in place');
  assert.strictEqual(inlinePreserves, 1, 'callout body must update via media-preserving innerHTML swap');

  // C. List whose initial <li> has hydrated media stays untouched when second <li> streams in
  const listBody = makeEl('div');
  const ul1 = makeEl('ul', [], `<li>${mediaCellPlain}</li>`, [makeEl('li', [], mediaCellPlain)]);
  nextTemplateChildren = [ul1];
  ctx.patchMarkdownBlocksInPlace(listBody, '- ![C](c.mp4)', true, false);
  const mountedUl = listBody.children[0];
  const firstLi = mountedUl.children[0];
  assert.ok(firstLi.innerHTML.includes('<video'));

  inlinePreserves = 0;
  const ul2 = makeEl('ul', [], `<li>${mediaCellPlain}</li><li>Second item</li>`, [
    makeEl('li', [], mediaCellPlain),
    makeEl('li', [], 'Second item'),
  ]);
  nextTemplateChildren = [ul2];
  ctx.patchMarkdownBlocksInPlace(listBody, '- ![C](c.mp4)\n- Second item', true, false);
  assert.strictEqual(teardowns.length, 0, 'appending list item must not teardown first item media');
  assert.strictEqual(inlinePreserves, 0, 'unchanged hydrated first <li> must not be re-patched');
  assert.ok(firstLi.innerHTML.includes('<video'), 'first <li> must keep hydrated <video>');
  assert.strictEqual(mountedUl.children.length, 2);
}
"#;

#[test]
fn web_ui_r2_session_teardown_and_streaming_table_callout_media_preservation() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js");
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(WORKSPACE_MEDIA_R2_JS_TEST)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "Node R2 media teardown/streaming regression test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
