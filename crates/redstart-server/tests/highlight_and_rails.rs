use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::git_graph::{git_commit_diff, git_history_graph};
use redstart_server::git_rail_layout::{RAIL_PALETTE, RailNodeKind, RailTrackKind};
use redstart_server::highlight::{
    MAX_HIGHLIGHT_BYTES, highlight_cached, highlight_source, highlight_unified_diff, token_kind,
};
use redstart_server::registry::AgentRegistry;
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::web_partials::render_git_history_panel;
use redstart_server::workspace::{git_file_diff, read_workspace_file};
use serde_json::{Value, json};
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
fn highlights_rust_kotlin_typescript_toml_and_sql() {
    let rust = highlight_source(
        Some("rust"),
        None,
        "#[derive(Debug)]\npub fn greet(n: usize) -> &'static str {\n    // comment\n    \"hello\"\n}",
    );
    assert_eq!(rust.language, "Rust");
    assert_eq!(rust.lines.len(), 5);
    assert!(rust.lines[1].iter().any(|s| s[2] == token_kind::KEYWORD));
    assert!(rust.lines[2].iter().any(|s| s[2] == token_kind::COMMENT));
    assert!(rust.lines[3].iter().any(|s| s[2] == token_kind::STRING));

    let kotlin = highlight_source(
        None,
        Some("android/MainActivity.kt"),
        "data class User(val name: String)\nsuspend fun load(): Int = 42",
    );
    assert_eq!(kotlin.language, "Kotlin");
    assert!(kotlin.lines[0].iter().any(|s| s[2] == token_kind::KEYWORD));
    assert!(kotlin.lines[0].iter().any(|s| s[2] == token_kind::TYPE));
    assert!(kotlin.lines[1].iter().any(|s| s[2] == token_kind::NUMBER));

    let ts = highlight_source(
        Some("ts"),
        None,
        "export interface Item { readonly id: number; name: string }",
    );
    assert_eq!(ts.language, "TypeScript");
    assert!(ts.lines[0].iter().any(|s| s[2] == token_kind::KEYWORD));
    assert!(ts.lines[0].iter().any(|s| s[2] == token_kind::TYPE));

    let toml = highlight_source(
        None,
        Some("Cargo.toml"),
        "[package]\nname = \"redstart\" # comment\nedition = 2024\nenabled = true",
    );
    assert_eq!(toml.language, "TOML");
    assert!(toml.lines[0].iter().any(|s| s[2] == token_kind::TYPE));
    assert!(toml.lines[1].iter().any(|s| s[2] == token_kind::PROPERTY));
    assert!(toml.lines[1].iter().any(|s| s[2] == token_kind::STRING));
    assert!(toml.lines[1].iter().any(|s| s[2] == token_kind::COMMENT));
    assert!(toml.lines[2].iter().any(|s| s[2] == token_kind::NUMBER));
    assert!(toml.lines[3].iter().any(|s| s[2] == token_kind::KEYWORD));

    let sql = highlight_source(
        Some("sql"),
        None,
        "SELECT id FROM sessions WHERE active = 1;",
    );
    assert_eq!(sql.language, "SQL");
    assert!(sql.lines[0].iter().any(|s| s[2] == token_kind::KEYWORD));
}

#[test]
fn utf16_offsets_handle_surrogate_pair_emoji_and_cjk() {
    // 🦀 is 4 UTF-8 bytes and 2 UTF-16 code units.
    let line = "let icon = \"🦀\"; // テスト";
    let hl = highlight_source(Some("rust"), None, line);
    assert_eq!(hl.lines.len(), 1);
    let utf16_units: Vec<u16> = line.encode_utf16().collect();
    let comment_span = hl.lines[0]
        .iter()
        .find(|s| s[2] == token_kind::COMMENT)
        .expect("comment span");
    let start = comment_span[0] as usize;
    let end = start + comment_span[1] as usize;
    let extracted = String::from_utf16(&utf16_units[start..end]).expect("valid utf16 slice");
    assert_eq!(extracted, "// テスト");
}

#[test]
fn unified_diff_switches_grammars_across_files_and_handles_deleted_files() {
    let diff = concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -1,2 +1,2 @@\n",
        "-pub fn old() {}\n",
        "+pub fn next() -> usize { 7 }\n",
        "diff --git a/app/Foo.kt b/app/Foo.kt\n",
        "--- a/app/Foo.kt\n",
        "+++ b/app/Foo.kt\n",
        "@@ -1 +1 @@\n",
        "+data class Bar(val count: Int)\n",
        "--- a/removed.py\n",
        "+++ /dev/null\n",
        "@@ -1 +0,0 @@\n",
        "-def gone(): return 1\n",
    );
    let hl = highlight_unified_diff(None, diff);
    assert_eq!(hl.language, "Rust");
    assert_eq!(hl.lines[0][0][2], token_kind::DIFF_META);
    assert_eq!(hl.lines[3][0][2], token_kind::DIFF_HUNK);
    assert_eq!(hl.lines[4][0], [0, 1, token_kind::DIFF_DEL]);
    assert!(hl.lines[5].iter().any(|s| s[2] == token_kind::DIFF_ADD));
    assert!(hl.lines[5].iter().any(|s| s[2] == token_kind::KEYWORD));
    assert!(hl.lines[10].iter().any(|s| s[2] == token_kind::KEYWORD));
    assert!(hl.lines[14].iter().any(|s| s[2] == token_kind::DIFF_DEL));
    assert!(hl.lines[14].iter().any(|s| s[2] == token_kind::KEYWORD));
}

#[test]
fn guards_minified_lines_and_oversized_payloads() {
    let huge_line = "a".repeat(5_000);
    let hl = highlight_source(Some("js"), None, &huge_line);
    assert_eq!(hl.lines.len(), 1);
    assert!(
        hl.lines[0].is_empty(),
        "oversized single line should skip lexing"
    );

    let oversized = "x".repeat(MAX_HIGHLIGHT_BYTES + 1);
    assert!(highlight_cached(Some("rs"), None, false, &oversized).is_none());
}

#[tokio::test]
async fn highlight_http_endpoint_enforces_auth_limits_and_returns_semantic_json() {
    let app = test_router(Some("secret-token")).await;

    // 1. Unauthorized without token
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/highlight")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"code":"fn main() {}","language":"rust"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Invalid JSON -> 400
    let bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/highlight")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::AUTHORIZATION, "Bearer secret-token")
                .body(Body::from("{not-json"))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // 3. Oversized code -> 413
    let too_big = json!({ "code": "a".repeat(MAX_HIGHLIGHT_BYTES + 8), "language": "rs" });
    let large = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/highlight")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::AUTHORIZATION, "Bearer secret-token")
                .body(Body::from(too_big.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(large.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 4. Valid request on /acp/api/highlight -> 200 with nosniff + semantic spans
    let ok = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/acp/api/highlight")
                .header(header::HOST, "127.0.0.1:9123")
                .header(header::AUTHORIZATION, "Bearer secret-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "code": "pub fn run() -> u32 { 42 }", "language": "rust" }).to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(
        ok.headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let body_bytes = to_bytes(ok.into_body(), 1024 * 1024).await.expect("body");
    let parsed: Value = serde_json::from_slice(&body_bytes).expect("json");
    assert_eq!(parsed["language"], "Rust");
    assert!(parsed["lines"][0].as_array().is_some_and(|a| !a.is_empty()));
}

#[tokio::test]
async fn workspace_file_diff_commit_and_history_emit_semantic_highlight_and_rails() {
    let dir = unique_temp_dir("rs-hl-rail");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init", "-b", "main"]);
    std::fs::write(dir.join("main.rs"), "pub fn init() -> i32 { 1 }\n").expect("write");
    run_git(&["add", "main.rs"]);
    run_git(&["commit", "-m", "Root commit"]);

    run_git(&["checkout", "-b", "feat"]);
    std::fs::write(dir.join("feat.kt"), "data class Branch(val n: Int)\n").expect("write");
    run_git(&["add", "feat.kt"]);
    run_git(&["commit", "-m", "Feature commit"]);

    run_git(&["checkout", "main"]);
    std::fs::write(dir.join("main.rs"), "pub fn init() -> i32 { 2 }\n").expect("write");
    run_git(&["add", "main.rs"]);
    run_git(&["commit", "-m", "Main commit"]);
    run_git(&["merge", "--no-ff", "feat", "-m", "Merge feat"]);

    // Uncommitted working tree change for diff preview
    std::fs::write(dir.join("main.rs"), "pub fn init() -> i32 { 3 }\n").expect("write");

    let file = read_workspace_file(&dir, "main.rs").await.expect("file");
    let file_hl = file.highlight.expect("inline file highlight");
    assert_eq!(file_hl.language, "Rust");
    assert!(file_hl.lines[0].iter().any(|s| s[2] == token_kind::KEYWORD));

    let diff = git_file_diff(&dir, "main.rs").await.expect("diff");
    let diff_hl = diff.highlight.expect("inline diff highlight");
    assert_eq!(diff_hl.language, "Rust");
    assert!(
        diff_hl
            .lines
            .iter()
            .flatten()
            .any(|s| s[2] == token_kind::DIFF_ADD)
    );

    let history = git_history_graph(&dir, None, Some(20)).await;
    assert!(history.is_repo);
    assert_eq!(history.rail_palette.len(), RAIL_PALETTE.len());
    assert!(history.commits.len() >= 4);

    let merge_commit = &history.commits[0];
    assert_eq!(merge_commit.rail.node.kind, RailNodeKind::Merge);
    assert!(
        merge_commit
            .rail
            .tracks
            .iter()
            .any(|t| t.kind == RailTrackKind::OutFork),
        "merge commit should emit semantic out_fork track"
    );
    let root_commit = history.commits.last().expect("root");
    assert_eq!(root_commit.rail.node.kind, RailNodeKind::Root);

    let rendered_html =
        render_git_history_panel(&history, "/acp", &dir.display().to_string()).into_string();
    assert!(rendered_html.contains("rs-rail-dot merge"));
    assert!(rendered_html.contains("<path d=\"M "));

    let feat_commit = history
        .commits
        .iter()
        .find(|c| c.subject == "Feature commit")
        .expect("feature commit");
    let detail = git_commit_diff(&dir, &feat_commit.hash, None)
        .await
        .expect("commit detail");
    let detail_hl = detail.highlight.expect("commit diff highlight");
    assert_eq!(detail_hl.language, "Kotlin");
    assert!(
        detail_hl
            .lines
            .iter()
            .flatten()
            .any(|s| s[2] == token_kind::KEYWORD)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_ui_highlight_js_renders_semantic_spans_escapes_xss_and_hydrates_cards() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js");
    let script = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');
const dir = process.env.RS_JS_DIR;

let fetchCalls = 0;
const ctx = vm.createContext({
  console,
  Date,
  Map,
  Set,
  Promise,
  basePrefix: '/acp',
  authHeaders: () => ({ Authorization: 'Bearer tok' }),
  escapeHtml: (s) => String(s || '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;'),
  lucideSvg: (name) => `<svg data-icon="${name}"></svg>`,
  safeEncodeURIComponent: (s) => encodeURIComponent(String(s || '')),
  fetch: async () => {
    fetchCalls += 1;
    return {
      ok: true,
      json: async () => ({
        language: 'Rust',
        lines: [[[0, 2, 1], [3, 4, 8], [10, 4, 3]]],
      }),
    };
  },
});

vm.runInContext(fs.readFileSync(path.join(dir, 'diff_parse.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'highlight.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'markdown.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'viewer.js'), 'utf8'), ctx);

// 1. UTF-16 offset + XSS escaping + unknown token fallback
const xssLine = 'fn <img onerror=1>() // 🦀 ok';
const html = ctx.renderSemanticLineHtml(xssLine, [
  [0, 2, 1],     // keyword 'fn'
  [3, 15, 999],  // unknown kind -> plain escaped!
  [21, 8, 4],    // comment '// 🦀 ok' (🦀 is 2 UTF-16 code units!)
]);
assert.ok(html.includes('<span class="hl-kw">fn</span>'));
assert.ok(html.includes('&lt;img onerror=1&gt;'), 'must escape HTML inside spans');
assert.ok(!html.includes('<img'), 'must never allow raw HTML injection');
assert.ok(html.includes('<span class="hl-cmt">// 🦀 ok</span>'));

// 2. Diff shiftUtf16 + inline highlight in viewer.js
const rawDiff = 'diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n+fn x() {}';
const parsed = ctx.parseUnifiedDiffFiles(rawDiff);
assert.strictEqual(parsed.length, 1);
assert.deepStrictEqual(Array.from(parsed[0].lineIndices), [1, 2]);
const diffTable = ctx.renderStructuredDiffTable(
  parsed[0].lines,
  { language: 'Rust', lines: [[], [[0, 11, 12]], [[0, 1, 10], [1, 2, 1]]] },
  parsed[0].lineIndices,
);
assert.ok(diffTable.includes('<span class="hl-kw">fn</span>'), 'diff cell should apply shifted semantic span');

// 3. Cached & deduplicated requestHostHighlight
(async () => {
  const [a, b] = await Promise.all([
    ctx.requestHostHighlight({ code: 'fn main() "ok"', language: 'rust' }),
    ctx.requestHostHighlight({ code: 'fn main() "ok"', language: 'rust' }),
  ]);
  assert.strictEqual(fetchCalls, 1, 'concurrent identical highlight requests must deduplicate');
  assert.strictEqual(a.language, 'Rust');
  assert.deepStrictEqual(a, b);
  const c = await ctx.requestHostHighlight({ code: 'fn main() "ok"', language: 'rust' });
  assert.strictEqual(fetchCalls, 1, 'cached highlight must not refetch');
  assert.strictEqual(c.language, 'Rust');
})().catch((err) => { console.error(err); process.exit(1); });
"#;
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(script)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "Node highlight.js test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn resolve_syntax_bounds_first_line_probe_and_preserves_shebangs() {
    // SEC-1: 256 KiB single-line untagged payload must skip unbounded first-line regex scan.
    let minified = "var x = 1;".repeat(26_000);
    let hl = highlight_source(None, None, &minified);
    assert_eq!(hl.language, "Plain Text");
    assert_eq!(hl.lines.len(), 1);
    assert_eq!(hl.lines[0], Vec::<[u32; 3]>::new());

    // Multi-byte UTF-8 near the 512-byte first-line probe boundary must never panic.
    let utf8_line = format!("{}// end", "🦀".repeat(150));
    let utf8_hl = highlight_source(None, None, &utf8_line);
    assert_eq!(utf8_hl.lines.len(), 1);

    // Normal shebangs still detect grammar cleanly.
    let py = highlight_source(
        None,
        None,
        "#!/usr/bin/env python3\ndef hi():\n    return 1\n",
    );
    assert_eq!(py.language, "Python");
    assert!(py.lines[1].iter().any(|s| s[2] == token_kind::KEYWORD));
}

#[test]
fn unified_diff_preserves_in_hunk_triple_dash_and_plus_lines_without_resetting_grammar() {
    // R1-1 / diff-hunk-header-collision: deleting SQL `-- comment` produces `--- comment` in-hunk.
    let sql_diff = concat!(
        "diff --git a/query.sql b/query.sql\n",
        "index 1111111..2222222 100644\n",
        "--- a/query.sql\n",
        "+++ b/query.sql\n",
        "@@ -1,3 +1,3 @@\n",
        " SELECT id FROM users\n",
        "--- fetch active users\n",
        "+-- fetch all users\n",
        " WHERE active = 1;\n",
    );
    let hl = highlight_unified_diff(None, sql_diff);
    assert_eq!(hl.language, "SQL");
    // Line 6 is `--- fetch active users`: must be DIFF_DEL + SQL COMMENT (NOT DIFF_META!).
    assert_eq!(hl.lines[6][0], [0, 1, token_kind::DIFF_DEL]);
    assert!(
        hl.lines[6].iter().any(|s| s[2] == token_kind::COMMENT),
        "in-hunk deleted SQL comment must keep SQL comment token: {:?}",
        hl.lines[6]
    );
    // Line 8 (` WHERE active = 1;`) must still highlight SQL keyword `WHERE`!
    assert!(
        hl.lines[8].iter().any(|s| s[2] == token_kind::KEYWORD),
        "SQL grammar must not reset to Plain Text after in-hunk `--- `: {:?}",
        hl.lines[8]
    );

    // Deleted Markdown `---` (`----`) and added `++i` (`+++i`) inside hunk must be DEL/ADD.
    let md_diff = concat!(
        "diff --git a/doc.md b/doc.md\n",
        "--- a/doc.md\n",
        "+++ b/doc.md\n",
        "@@ -1,2 +1,2 @@\n",
        "----\n",
        "+++i\n",
        " tail\n",
    );
    let md_hl = highlight_unified_diff(None, md_diff);
    assert_eq!(md_hl.lines[4][0], [0, 1, token_kind::DIFF_DEL]);
    assert_eq!(md_hl.lines[5][0], [0, 1, token_kind::DIFF_ADD]);
}

#[test]
fn non_diff_explicit_language_or_path_is_not_misclassified_as_unified_diff() {
    // R1-4 / false-diff-detection-and-mismatch
    let doc_with_diff_example = concat!(
        "# Guide\n",
        "Example patch:\n",
        "--- a/foo.rs\n",
        "+++ b/foo.rs\n",
        "@@ -1 +1 @@\n",
        "-old\n",
        "+new\n",
    );
    let md_by_path = highlight_cached(None, Some("README.md"), false, doc_with_diff_example)
        .expect("md highlight");
    assert_eq!(md_by_path.language, "Markdown");
    assert!(
        !md_by_path
            .lines
            .iter()
            .flatten()
            .any(|s| s[2] == token_kind::DIFF_HUNK),
        "README.md with is_diff=false must not be lexed as unified diff"
    );

    let rs_by_lang = highlight_cached(
        Some("rust"),
        None,
        false,
        "let s = \"\\n@@ -1 +1 @@\";\n@@ -1 +1 @@\n",
    )
    .expect("rs highlight");
    assert_eq!(rs_by_lang.language, "Rust");
    assert!(
        !rs_by_lang
            .lines
            .iter()
            .flatten()
            .any(|s| s[2] == token_kind::DIFF_HUNK)
    );

    // Explicit .patch path and untagged diff snippet MUST still highlight as diff.
    let patch_file = highlight_cached(None, Some("fix.patch"), false, "@@ -1 +1 @@\n-a\n+b\n")
        .expect("patch highlight");
    assert!(
        patch_file
            .lines
            .iter()
            .flatten()
            .any(|s| s[2] == token_kind::DIFF_HUNK)
    );
    let untagged = highlight_cached(None, None, false, "@@ -1 +1 @@\n-a\n+b\n")
        .expect("untagged diff highlight");
    assert!(
        untagged
            .lines
            .iter()
            .flatten()
            .any(|s| s[2] == token_kind::DIFF_HUNK)
    );
}

const ROUND1_WEB_UI_JS: &str = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');
const dir = process.env.RS_JS_DIR;

let hlFetchCalls = 0;
let hlShouldFail = false;
let svgFetchCalls = 0;
let fakeNow = 1_000_000;

const ctx = vm.createContext({
  console,
  Date: { now: () => fakeNow },
  Map,
  Set,
  Promise,
  basePrefix: '/acp',
  authHeaders: () => ({ Authorization: 'Bearer tok' }),
  escapeHtml: (s) => String(s || '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;'),
  lucideSvg: (name) => `<svg data-icon="${name}"></svg>`,
  safeEncodeURIComponent: (s) => encodeURIComponent(String(s || '')),
  fetch: async (url) => {
    if (String(url).includes('/api/render/svg')) {
      svgFetchCalls += 1;
      return {
        ok: true,
        headers: { get: () => 'image/svg+xml' },
        text: async () => '<svg xmlns="http://www.w3.org/2000/svg"></svg>',
      };
    }
    hlFetchCalls += 1;
    if (hlShouldFail) return { ok: false, status: 503 };
    return {
      ok: true,
      json: async () => ({ language: 'XML', lines: [[[0, 4, 6]]] }),
    };
  },
});

vm.runInContext(fs.readFileSync(path.join(dir, 'diff_parse.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'highlight.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'svg_cards.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'markdown.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'viewer.js'), 'utf8'), ctx);

// 1. R1-2: parseUnifiedDiffFiles & renderStructuredDiffTable keep in-hunk `--- ` and `+++ ` lines
const sqlDiff = [
  'diff --git a/query.sql b/query.sql',
  'index 111..222 100644',
  '--- a/query.sql',
  '+++ b/query.sql',
  '@@ -1,3 +1,3 @@',
  ' SELECT 1',
  '--- old comment',
  '+++ new line',
  ' FROM dual',
].join('\n');
const parsed = ctx.parseUnifiedDiffFiles(sqlDiff);
assert.strictEqual(parsed.length, 1);
assert.strictEqual(parsed[0].removed, 1, 'in-hunk `--- ` must be counted as removed');
assert.strictEqual(parsed[0].added, 1, 'in-hunk `+++ ` must be counted as added');
assert.ok(parsed[0].lines.includes('--- old comment'), 'in-hunk `--- ` must NOT be dropped');
assert.ok(parsed[0].lines.includes('+++ new line'), 'in-hunk `+++ ` must NOT be dropped');
const tableHtml = ctx.renderStructuredDiffTable(parsed[0].lines);
assert.ok(tableHtml.includes('-- old comment'), 'rendered diff table must contain deleted comment');
assert.ok(tableHtml.includes('<td class="rs-diff-ln">3</td><td class="rs-diff-ln">3</td>'), 'old/new line numbers must stay aligned after `--- `');

// Also verify `----` and `+++i` in renderSemanticBlockHtml / highlightDiffHtml
const blockHtml = ctx.renderSemanticBlockHtml('@@ -1,2 +1,2 @@\n----\n+++i', null, true);
assert.ok(blockHtml.includes('<span class="rs-diff-line del">----</span>'));
assert.ok(blockHtml.includes('<span class="rs-diff-line add">+++i</span>'));

// 2. R1-4: renderCodeCard must not classify explicit markdown/rust or isDiffOverride=false as diff
const mdCard = ctx.renderCodeCard('markdown', '# Title\n@@ -1 +1 @@\n- bullet', true, null);
assert.ok(mdCard.includes('data-hl-diff="0"'), 'explicit markdown fence must not sniff as diff');
const fileCard = ctx.renderCodeCard('', '@@ -1 +1 @@\n- bullet', true, null, false);
assert.ok(fileCard.includes('data-hl-diff="0"'), 'explicit isDiffOverride=false must not sniff as diff');
const untaggedDiffCard = ctx.renderCodeCard('', '@@ -1 +1 @@\n-old\n+new', true, null);
assert.ok(untaggedDiffCard.includes('data-hl-diff="1"'), 'untagged diff fence must still sniff as diff');

// 3. SEC-2 / R1-05: Streaming SVG/Mermaid cards must NOT call /api/highlight, and patchSvgCardInPlace preserves highlighted source
function makeSvgCard(kind, src, complete) {
  const codeEl = { innerHTML: ctx.escapeHtml(src) };
  const preEl = {
    get innerHTML() { return `<code>${codeEl.innerHTML}</code>`; },
    set innerHTML(v) { codeEl.innerHTML = v.replace(/^<code>|<\/code>$/g, ''); },
  };
  const stage = { hidden: true };
  const srcWrap = { hidden: false };
  const toggleBtn = { hidden: true, setAttribute: () => {} };
  const dlBtn = { hidden: true };
  const copyBtn = { dataset: { code: encodeURIComponent(src) } };
  const hdrSpan = { textContent: kind };
  const img = { alt: '', src: '' };
  return {
    isConnected: true,
    classList: { contains: (c) => c === 'rs-svg-card' || c === 'rs-code-card' },
    dataset: { svgKind: kind, svgSource: encodeURIComponent(src), svgComplete: complete ? '1' : '0' },
    outerHTML: `<div data-k="${kind}" data-c="${complete ? 1 : 0}">${src}</div>`,
    querySelector: (sel) => ({
      '.rs-svg-stage': stage,
      '.rs-svg-source': srcWrap,
      '.rs-svg-source pre': preEl,
      '.rs-svg-source pre code': codeEl,
      '.rs-svg-toggle': toggleBtn,
      '.rs-svg-dl': dlBtn,
      '.rs-copy-code': copyBtn,
      '.rs-svg-kind-lbl': hdrSpan,
      '.rs-rendered-svg': img,
    }[sel] || null),
    _codeEl: codeEl,
  };
}

(async () => {
  const streamingCard = makeSvgCard('svg', '<svg><rect', false);
  ctx.hydrateSvgCard(streamingCard);
  ctx.patchSvgCardInPlace(streamingCard, makeSvgCard('svg', '<svg><rect/></svg>', false));
  assert.strictEqual(hlFetchCalls, 0, 'incomplete streaming SVG card must fire zero /api/highlight calls');

  // Complete the card and switch to source view -> highlights once
  ctx.patchSvgCardInPlace(streamingCard, makeSvgCard('svg', '<svg><rect/></svg>', true));
  await new Promise((r) => setImmediate(r));
  streamingCard.dataset.svgMode = 'source';
  ctx.applySvgCardView(streamingCard);
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(hlFetchCalls, 1, 'completed SVG card in source mode should highlight once');
  const highlightedHtml = streamingCard._codeEl.innerHTML;
  assert.ok(highlightedHtml.includes('hl-ann'), 'SVG source should be highlighted');

  // Subsequent streaming patch with unchanged source must NOT wipe highlighted DOM
  ctx.patchSvgCardInPlace(streamingCard, makeSvgCard('svg', '<svg><rect/></svg>', true));
  assert.strictEqual(streamingCard._codeEl.innerHTML, highlightedHtml, 'unchanged source patch must preserve highlighted DOM');

  // 4. R1-04: hlErrorCache is bounded and prunes expired entries
  hlShouldFail = true;
  for (let i = 0; i < 80; i++) {
    await ctx.requestHostHighlight({ code: `let x = ${i};`, language: 'rust' });
  }
  assert.ok(vm.runInContext('hlErrorCache.size <= HL_ERROR_CACHE_MAX', ctx), 'hlErrorCache must enforce entry cap');
  // Advance past TTL and verify expired entry is deleted & retried
  fakeNow += 31_000;
  hlShouldFail = false;
  const before = hlFetchCalls;
  const recovered = await ctx.requestHostHighlight({ code: 'let x = 79;', language: 'rust' });
  assert.ok(recovered !== null, 'expired error entry must be pruned and retried');
  assert.strictEqual(hlFetchCalls, before + 1);
})().catch((err) => { console.error(err); process.exit(1); });
"#;

#[test]
fn web_ui_highlight_and_diff_round1_regressions() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js");
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(ROUND1_WEB_UI_JS)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "Node round-1 regression test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn untracked_synthetic_diff_emits_hunk_headers_preserves_triple_plus_and_handles_binary() {
    let dir = unique_temp_dir("rs-untracked-diff");
    std::fs::create_dir_all(dir.join("src")).expect("mkdir");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-b", "main"]);
    std::fs::write(dir.join("README.md"), "init\n").expect("write");
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "init"]);

    // Untracked C++ file containing a line starting with `++ ` (which becomes `+++ ` in unified diff)
    std::fs::write(
        dir.join("src/calc.cpp"),
        "int main() {\n++ count;\nreturn count;\n}\n",
    )
    .expect("write cpp");
    // Untracked binary PNG file
    std::fs::write(dir.join("logo.png"), b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
        .expect("write png");

    let cpp_diff = git_file_diff(&dir, "src/calc.cpp").await.expect("cpp diff");
    assert!(cpp_diff.diff.starts_with(
        "diff --git a/src/calc.cpp b/src/calc.cpp\nnew file mode 100644\n--- /dev/null\n+++ b/src/calc.cpp\n@@ -0,0 +1,4 @@\n"
    ));
    let cpp_hl = cpp_diff.highlight.expect("cpp diff highlight");
    assert_eq!(cpp_hl.language, "C++");
    // Line 6 is `+++ count;` inside the hunk: must be DIFF_ADD (not DIFF_META!)
    assert_eq!(cpp_hl.lines[6][0], [0, 1, token_kind::DIFF_ADD]);
    // Line 7 is `+return count;`: C++ grammar must still be active (`return` -> KEYWORD)
    assert!(
        cpp_hl.lines[7].iter().any(|s| s[2] == token_kind::KEYWORD),
        "C++ grammar must remain active after in-hunk `+++ count;`: {:?}",
        cpp_hl.lines[7]
    );

    let bin_diff = git_file_diff(&dir, "logo.png").await.expect("bin diff");
    assert_eq!(
        bin_diff.diff,
        "diff --git a/logo.png b/logo.png\nnew file mode 100644\nBinary files /dev/null and b/logo.png differ\n"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn merge_commit_diff_uses_first_parent_for_clean_and_conflict_merges() {
    let dir = unique_temp_dir("rs-merge-diff");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    run_git(&["init", "-b", "main"]);
    std::fs::write(dir.join("a.rs"), "pub fn v() -> i32 { 1 }\n").expect("write");
    std::fs::write(dir.join("b.py"), "def f():\n    return 1\n").expect("write");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "Root"]);

    // 1. Clean merge commit (disjoint file `feat.kt`)
    run_git(&["checkout", "-b", "feat"]);
    std::fs::write(dir.join("feat.kt"), "data class Feat(val ok: Boolean)\n").expect("write");
    run_git(&["add", "feat.kt"]);
    run_git(&["commit", "-m", "Add feat"]);
    run_git(&["checkout", "main"]);
    std::fs::write(dir.join("main_only.txt"), "hi\n").expect("write");
    run_git(&["add", "main_only.txt"]);
    run_git(&["commit", "-m", "Main work"]);
    run_git(&["merge", "--no-ff", "feat", "-m", "Clean merge feat"]);
    let clean_merge_hash = run_git(&["rev-parse", "HEAD"]);

    let clean_detail = git_commit_diff(&dir, &clean_merge_hash, None)
        .await
        .expect("clean merge detail");
    assert!(
        clean_detail.files.iter().any(|f| f.path == "feat.kt"),
        "clean merge must report merged file stats against first parent: {:?}",
        clean_detail.files
    );
    assert!(
        clean_detail.diff.contains("diff --git a/feat.kt b/feat.kt"),
        "clean merge must emit unified patch against first parent"
    );
    let clean_hl = clean_detail.highlight.expect("clean merge highlight");
    assert_eq!(clean_hl.language, "Kotlin");

    // 2. Conflict-resolved merge commit touching both a.rs and b.py
    run_git(&["checkout", "-b", "conflict-br"]);
    std::fs::write(dir.join("a.rs"), "pub fn v() -> i32 { 2 }\n").expect("write");
    std::fs::write(dir.join("b.py"), "def f():\n    return 2\n").expect("write");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "Branch edits"]);
    run_git(&["checkout", "main"]);
    std::fs::write(dir.join("a.rs"), "pub fn v() -> i32 { 3 }\n").expect("write");
    std::fs::write(dir.join("b.py"), "def f():\n    return 3\n").expect("write");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "Main edits"]);
    let merge_out = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["merge", "--no-ff", "conflict-br"])
        .output()
        .expect("git merge");
    assert!(!merge_out.status.success(), "expected merge conflict");
    std::fs::write(dir.join("a.rs"), "pub fn v() -> i32 { 23 }\n").expect("write");
    std::fs::write(dir.join("b.py"), "def f():\n    return 23\n").expect("write");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "Resolve conflict merge"]);
    let conflict_merge_hash = run_git(&["rev-parse", "HEAD"]);

    let conflict_detail = git_commit_diff(&dir, &conflict_merge_hash, None)
        .await
        .expect("conflict merge detail");
    assert!(conflict_detail.files.iter().any(|f| f.path == "a.rs"));
    assert!(conflict_detail.files.iter().any(|f| f.path == "b.py"));
    assert!(conflict_detail.diff.contains("diff --git a/a.rs b/a.rs"));
    assert!(conflict_detail.diff.contains("diff --git a/b.py b/b.py"));
    assert!(!conflict_detail.diff.contains("diff --cc "));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn combined_diff_cc_and_triple_at_switches_grammars_across_files() {
    let combined = concat!(
        "diff --cc src/a.rs\n",
        "index 1111111,2222222..3333333\n",
        "--- a/src/a.rs\n",
        "+++ b/src/a.rs\n",
        "@@@ -1,2 -1,2 +1,3 @@@\n",
        "  pub fn a() {\n",
        "++    let x = 1;\n",
        "  }\n",
        "diff --cc src/b.py\n",
        "index 4444444,5555555..6666666\n",
        "--- a/src/b.py\n",
        "+++ b/src/b.py\n",
        "@@@ -1,2 -1,2 +1,3 @@@\n",
        "  def b():\n",
        "++    return 42\n",
        "--- a/src/c.kt\n",
        "+++ b/src/c.kt\n",
        "@@@ -1 -1 +1 @@@\n",
        "++data class C(val x: Int)\n",
    );
    let hl = highlight_unified_diff(None, combined);
    assert_eq!(hl.language, "Rust");
    // `diff --cc src/b.py`, `--- a/src/b.py`, `+++ b/src/b.py` must all be DIFF_META (not DEL/ADD!)
    assert_eq!(hl.lines[8][0][2], token_kind::DIFF_META);
    assert_eq!(hl.lines[10][0][2], token_kind::DIFF_META);
    assert_eq!(hl.lines[11][0][2], token_kind::DIFF_META);
    assert_eq!(hl.lines[12][0][2], token_kind::DIFF_HUNK);
    // Line 14 (`++    return 42`) must lex Python `return` keyword
    assert!(
        hl.lines[14].iter().any(|s| s[2] == token_kind::KEYWORD),
        "combined diff must switch grammar to Python for src/b.py: {:?}",
        hl.lines[14]
    );
    // Header transition without `diff --cc` (`--- a/src/c.kt` / `+++ b/src/c.kt` / `@@@`) must reset & switch to Kotlin
    assert_eq!(hl.lines[15][0][2], token_kind::DIFF_META);
    assert_eq!(hl.lines[16][0][2], token_kind::DIFF_META);
    assert_eq!(hl.lines[17][0][2], token_kind::DIFF_HUNK);
    assert!(
        hl.lines[18].iter().any(|s| s[2] == token_kind::KEYWORD),
        "combined diff header transition must switch grammar to Kotlin: {:?}",
        hl.lines[18]
    );
}

const ROUND2_WEB_UI_JS: &str = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');
const dir = process.env.RS_JS_DIR;

let activeFetches = 0;
let peakFetches = 0;
let fetchCalls = 0;
let mode = 'defer';
let deferredResolvers = [];
let fakeNow = 1_000_000;

const ctx = vm.createContext({
  console,
  Date: { now: () => fakeNow },
  Map,
  Set,
  Promise,
  basePrefix: '/acp',
  authHeaders: () => ({ Authorization: 'Bearer tok' }),
  escapeHtml: (s) => String(s || '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;'),
  lucideSvg: (name) => `<svg data-icon="${name}"></svg>`,
  safeEncodeURIComponent: (s) => encodeURIComponent(String(s || '')),
  fetch: () => {
    fetchCalls += 1;
    if (mode === 'defer') {
      activeFetches += 1;
      if (activeFetches > peakFetches) peakFetches = activeFetches;
      return new Promise((resolve) => {
        deferredResolvers.push(() => {
          activeFetches -= 1;
          resolve({
            ok: true,
            status: 200,
            json: async () => ({ language: 'Rust', lines: [[[0, 2, 1]]] }),
          });
        });
      });
    }
    if (mode === '503') return Promise.resolve({ ok: false, status: 503 });
    if (mode === '422') return Promise.resolve({ ok: false, status: 422 });
    return Promise.resolve({
      ok: true,
      status: 200,
      json: async () => ({ language: 'Rust', lines: [[[0, 2, 1]]] }),
    });
  },
});

vm.runInContext(fs.readFileSync(path.join(dir, 'diff_parse.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'highlight.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'markdown.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'viewer.js'), 'utf8'), ctx);

(async () => {
  // 1. R2-01: Client-side concurrency queue caps simultaneous /api/highlight fetches at 4
  mode = 'defer';
  const burst = [];
  for (let i = 0; i < 12; i++) {
    burst.push(ctx.requestHostHighlight({ code: `fn burst_${i}() {}`, language: 'rust' }));
  }
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(activeFetches, 4, 'must cap simultaneous fetches at 4');
  assert.strictEqual(peakFetches, 4, 'peak simultaneous fetches must not exceed 4');
  while (deferredResolvers.length > 0) {
    const batch = deferredResolvers.splice(0, deferredResolvers.length);
    batch.forEach((fn) => fn());
    await new Promise((r) => setImmediate(r));
  }
  const burstResults = await Promise.all(burst);
  assert.strictEqual(burstResults.filter(Boolean).length, 12);
  assert.strictEqual(peakFetches, 4);

  // 2. R2-01: 503 uses short backoff (2s) and card hydration clears _rsHlReqKey / _rsSvgSrcHlKey on failure
  mode = '503';
  const codeEl = { innerHTML: 'fn recover() {}' };
  const preEl = { querySelector: (s) => (s === 'code' ? codeEl : null), innerHTML: '' };
  const copyBtn = { dataset: { code: encodeURIComponent('fn recover() {}') } };
  const hdrSpan = { textContent: 'code' };
  const card = {
    isConnected: true,
    classList: { contains: (c) => c === 'rs-code-card' },
    dataset: { hlPending: '1', hlComplete: '1', hlLang: 'rust', hlDiff: '0' },
    querySelector: (s) => ({ '.rs-copy-code': copyBtn, pre: preEl, '.rs-code-hdr > span': hdrSpan }[s] || null),
  };
  ctx.hydrateCodeCard(card);
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(card._rsHlReqKey, undefined, 'failed hydration must clear _rsHlReqKey');
  assert.strictEqual(card.dataset.hlPending, '1');

  const svgCodeEl = { innerHTML: '&lt;svg/&gt;' };
  const svgCard = {
    isConnected: true,
    classList: { contains: (c) => c === 'rs-svg-card' },
    dataset: { svgComplete: '1', svgKind: 'svg', svgSource: encodeURIComponent('<svg/>') },
    querySelector: (s) => (s === '.rs-svg-source pre code' ? svgCodeEl : null),
  };
  ctx.hydrateSvgSourceCode(svgCard);
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(svgCard._rsSvgSrcHlKey, undefined, 'failed SVG source hydration must clear _rsSvgSrcHlKey');

  // After 2.5s (> 2s transient backoff, < 30s terminal TTL), 503-failed cards recover cleanly!
  fakeNow += 2_500;
  mode = 'ok';
  ctx.hydrateCodeCard(card);
  ctx.hydrateSvgSourceCode(svgCard);
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(card.dataset.hlPending, '0', 'card must recover after transient 503 backoff');
  assert.ok(codeEl.innerHTML.includes('hl-kw'));
  assert.ok(svgCodeEl.innerHTML.includes('hl-kw'));

  // Terminal 422 still respects 30s error TTL
  mode = '422';
  const before422 = fetchCalls;
  await ctx.requestHostHighlight({ code: 'fn bad422() {}', language: 'rust' });
  fakeNow += 2_500;
  mode = 'ok';
  const stillCached = await ctx.requestHostHighlight({ code: 'fn bad422() {}', language: 'rust' });
  assert.strictEqual(stillCached, null, '422 must stay suppressed during 30s TTL');
  assert.strictEqual(fetchCalls, before422 + 1);

  // 3. R2-PROTO-1 & R2-PROTO-2: viewer.js parses untracked diff & multi-file combined diff cleanly
  const synthDiff = [
    'diff --git a/src/calc.cpp b/src/calc.cpp',
    'new file mode 100644',
    '--- /dev/null',
    '+++ b/src/calc.cpp',
    '@@ -0,0 +1,3 @@',
    '+int main() {',
    '+++ count;',
    '+}',
  ].join('\n');
  const synthParsed = ctx.parseUnifiedDiffFiles(synthDiff);
  assert.strictEqual(synthParsed.length, 1);
  assert.strictEqual(synthParsed[0].path, 'src/calc.cpp');
  assert.strictEqual(synthParsed[0].badge, 'added');
  assert.strictEqual(synthParsed[0].added, 3);
  assert.ok(synthParsed[0].lines.includes('+++ count;'));
  assert.ok(ctx.renderStructuredDiffTable(synthParsed[0].lines).includes('rs-diff-table'));

  const combinedDiff = [
    'diff --cc src/a.rs',
    'index 111,222..333',
    '--- a/src/a.rs',
    '+++ b/src/a.rs',
    '@@@ -1,2 -1,2 +1,3 @@@',
    '  fn a() {}',
    '++let x = 1;',
    'diff --cc src/b.py',
    'index 444,555..666',
    '--- a/src/b.py',
    '+++ b/src/b.py',
    '@@@ -1,2 -1,2 +1,3 @@@',
    '  def b():',
    '++    return 1',
  ].join('\n');
  const combinedParsed = ctx.parseUnifiedDiffFiles(combinedDiff);
  assert.strictEqual(combinedParsed.length, 2, 'combined diff must split into 2 files');
  assert.strictEqual(combinedParsed[0].path, 'src/a.rs');
  assert.strictEqual(combinedParsed[1].path, 'src/b.py');
  assert.ok(!combinedParsed[1].lines.includes('--- a/src/b.py'), 'second file header must not be treated as body');
  assert.ok(!combinedParsed[1].lines.includes('+++ b/src/b.py'), 'second file header must not be treated as body');
  assert.ok(ctx.renderStructuredDiffTable(combinedParsed[1].lines).includes('rs-diff-table'));
})().catch((err) => { console.error(err); process.exit(1); });
"#;

#[test]
fn web_ui_highlight_and_diff_round2_regressions() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js");
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(ROUND2_WEB_UI_JS)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "Node round-2 regression test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

const ROUND3_WEB_UI_JS: &str = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');
const dir = process.env.RS_JS_DIR;

let fakeNow = 2_000_000;
let nextTimerId = 1;
const timers = new Map();
function fakeSetTimeout(fn, ms) {
  const id = nextTimerId++;
  timers.set(id, { fn, at: fakeNow + Number(ms || 0) });
  return id;
}
function fakeClearTimeout(id) {
  timers.delete(id);
}
function advanceTime(ms) {
  fakeNow += ms;
  const due = [];
  for (const [id, t] of timers.entries()) {
    if (t.at <= fakeNow) due.push([id, t]);
  }
  due.sort((a, b) => a[1].at - b[1].at);
  for (const [id, t] of due) {
    if (timers.delete(id)) t.fn();
  }
}

class FakeAbortController {
  constructor() {
    this._listeners = [];
    this.signal = {
      aborted: false,
      addEventListener: (ev, fn) => {
        if (ev === 'abort') this._listeners.push(fn);
      },
    };
  }
  abort() {
    if (this.signal.aborted) return;
    this.signal.aborted = true;
    for (const fn of this._listeners) fn();
  }
}

let fetchMode = 'ok';
let fetchCalls = [];
let deferredFetches = [];

function makeCard(code, connected = true) {
  const codeEl = { innerHTML: code };
  const preEl = { querySelector: (s) => (s === 'code' ? codeEl : null), innerHTML: '' };
  const copyBtn = { dataset: { code: encodeURIComponent(code) } };
  const hdrSpan = { textContent: 'code' };
  return {
    isConnected: connected,
    _codeEl: codeEl,
    classList: { contains: (c) => c === 'rs-code-card' },
    dataset: { hlPending: '1', hlComplete: '1', hlLang: 'rust', hlDiff: '0' },
    querySelector: (s) => ({ '.rs-copy-code': copyBtn, pre: preEl, '.rs-code-hdr > span': hdrSpan }[s] || null),
  };
}

const flush = () => new Promise((r) => setImmediate(r));

const ctx = vm.createContext({
  console,
  Date: { now: () => fakeNow },
  Map,
  Set,
  Promise,
  Error,
  AbortController: FakeAbortController,
  setTimeout: fakeSetTimeout,
  clearTimeout: fakeClearTimeout,
  basePrefix: '/acp',
  authHeaders: () => ({ Authorization: 'Bearer tok' }),
  escapeHtml: (s) => String(s || '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;'),
  lucideSvg: (name) => `<svg data-icon="${name}"></svg>`,
  safeEncodeURIComponent: (s) => encodeURIComponent(String(s || '')),
  fetch: (_url, opts) => {
    const parsed = JSON.parse(opts.body);
    const rec = { code: parsed.code, signal: opts.signal };
    fetchCalls.push(rec);
    if (fetchMode === 'stall-then-ok') {
      if (fetchCalls.length <= 4) {
        return new Promise((_resolve, reject) => {
          opts.signal.addEventListener('abort', () => reject(new Error('aborted')));
        });
      }
      return Promise.resolve({
        ok: true,
        status: 200,
        json: async () => ({ language: 'Rust', lines: [[[0, 2, 1]]] }),
      });
    }
    if (fetchMode === 'stall-json') {
      return Promise.resolve({
        ok: true,
        status: 200,
        json: () => new Promise(() => {}),
      });
    }
    if (fetchMode === 'defer') {
      return new Promise((resolve) => {
        deferredFetches.push(() => resolve({
          ok: true,
          status: 200,
          json: async () => ({ language: 'Rust', lines: [[[0, 2, 1]]] }),
        }));
      });
    }
    return Promise.resolve({
      ok: true,
      status: 200,
      json: async () => ({ language: 'Rust', lines: [[[0, 2, 1]]] }),
    });
  },
});

vm.runInContext(fs.readFileSync(path.join(dir, 'diff_parse.js'), 'utf8'), ctx);
vm.runInContext(fs.readFileSync(path.join(dir, 'highlight.js'), 'utf8'), ctx);

(async () => {
  // 1. Per-request AbortController timeout unblocks stalled sockets and uses 2s transient backoff
  fetchMode = 'stall-then-ok';
  fetchCalls = [];
  const stalledCards = [];
  for (let i = 0; i < 4; i++) {
    const c = makeCard(`fn stalled_${i}() {}`, true);
    stalledCards.push(c);
    ctx.hydrateCodeCard(c);
  }
  const queuedCard = makeCard('fn after_stall() {}', true);
  ctx.hydrateCodeCard(queuedCard);
  await flush();
  assert.strictEqual(fetchCalls.length, 4, 'only 4 stalled fetches should be active');
  assert.ok(fetchCalls.every((r) => r.signal && !r.signal.aborted));
  assert.strictEqual(queuedCard.dataset.hlPending, '1');

  advanceTime(10_000);
  await flush();
  await flush();
  assert.ok(fetchCalls.slice(0, 4).every((r) => r.signal.aborted), 'stalled fetches must be aborted on timeout');
  assert.strictEqual(fetchCalls.length, 5, '5th queued card must run once stalled slots abort');
  assert.strictEqual(queuedCard.dataset.hlPending, '0', '5th card must highlight cleanly');
  assert.strictEqual(stalledCards[0]._rsHlReqKey, undefined, 'timed-out card must clear _rsHlReqKey');
  assert.strictEqual(timers.size, 0, 'completed fetches must clear timeout timers');

  // After 2.5s (> 2s transient TTL), timed-out card retries and succeeds
  fetchMode = 'ok';
  advanceTime(2_500);
  ctx.hydrateCodeCard(stalledCards[0]);
  await flush();
  assert.strictEqual(stalledCards[0].dataset.hlPending, '0', 'timed-out card must recover after 2s transient backoff');

  // 2. Stalled res.json() body also times out cleanly without leaking slots or timers
  fetchMode = 'stall-json';
  const jsonStallP = ctx.requestHostHighlight({ code: 'fn stall_json() {}', language: 'rust' });
  await flush();
  advanceTime(10_000);
  const jsonStallRes = await jsonStallP;
  assert.strictEqual(jsonStallRes, null, 'stalled res.json() must time out to null');
  assert.strictEqual(timers.size, 0, 'timeout timer must be cleared after json stall');

  // 3. Detached-card eviction during session switch prevents queue starvation and wasted fetches
  fetchMode = 'defer';
  fetchCalls = [];
  deferredFetches = [];
  const sessAActive = [];
  for (let i = 0; i < 4; i++) {
    const c = makeCard(`fn sessA_active_${i}() {}`, true);
    sessAActive.push(c);
    ctx.hydrateCodeCard(c);
  }
  const sessAQueued = [];
  for (let i = 0; i < 60; i++) {
    const c = makeCard(`fn sessA_queued_${i}() {}`, true);
    sessAQueued.push(c);
    ctx.hydrateCodeCard(c);
  }
  await flush();
  assert.strictEqual(fetchCalls.length, 4);

  // Switch to Session B: detach all 60 queued Session A cards
  for (const c of sessAQueued) c.isConnected = false;
  const sessBCards = [];
  for (let i = 0; i < 6; i++) {
    const c = makeCard(`fn sessB_${i}() {}`, true);
    sessBCards.push(c);
    ctx.hydrateCodeCard(c);
  }
  await flush();
  // Drain deferred fetches; ONLY the 6 Session B cards should issue new fetches
  while (deferredFetches.length > 0) {
    const batch = deferredFetches.splice(0, deferredFetches.length);
    batch.forEach((fn) => fn());
    await flush();
  }
  assert.strictEqual(fetchCalls.length, 10, 'must fire 4 active Session A + 6 Session B fetches, 0 detached Session A fetches');
  assert.ok(sessBCards.every((c) => c.dataset.hlPending === '0'), 'all Session B cards must highlight');
  assert.ok(sessAQueued.every((c) => c._rsHlReqKey === undefined), 'detached Session A cards must clear _rsHlReqKey');

  // Detached eviction must NOT poison hlErrorCache: re-hydrating same code in a connected card works immediately
  fetchMode = 'ok';
  const resurfaced = makeCard('fn sessA_queued_0() {}', true);
  ctx.hydrateCodeCard(resurfaced);
  await flush();
  assert.strictEqual(resurfaced.dataset.hlPending, '0', 'detached eviction must not write to hlErrorCache');

  // 4. Coalesced hlInFlight entry stays alive if at least one waiter remains connected
  fetchMode = 'defer';
  fetchCalls = [];
  deferredFetches = [];
  for (let i = 0; i < 4; i++) ctx.hydrateCodeCard(makeCard(`fn pad_${i}() {}`, true));
  const sharedA = makeCard('fn shared_coalesced() {}', true);
  const sharedB = makeCard('fn shared_coalesced() {}', true);
  ctx.hydrateCodeCard(sharedA);
  ctx.hydrateCodeCard(sharedB);
  await flush();
  sharedA.isConnected = false;
  while (deferredFetches.length > 0) {
    const batch = deferredFetches.splice(0, deferredFetches.length);
    batch.forEach((fn) => fn());
    await flush();
  }
  assert.strictEqual(sharedA.dataset.hlPending, '1', 'detached waiter must not mutate DOM');
  assert.strictEqual(sharedB.dataset.hlPending, '0', 'live coalesced waiter must still highlight');
  assert.strictEqual(fetchCalls.filter((r) => r.code === 'fn shared_coalesced() {}').length, 1);

  // 5. Pre-mount buildSingleNode -> commitNode pattern works, while never-mounted detached card is skipped
  fetchMode = 'ok';
  fetchCalls = [];
  const preMount = makeCard('fn premounted() {}', false);
  ctx.hydrateCodeCard(preMount);
  preMount.isConnected = true; // attached synchronously by commitNode before microtasks run
  const neverMounted = makeCard('fn never_mounted() {}', false);
  ctx.hydrateCodeCard(neverMounted);
  await flush();
  assert.strictEqual(preMount.dataset.hlPending, '0', 'synchronously mounted card must still highlight');
  assert.strictEqual(neverMounted.dataset.hlPending, '1', 'never-mounted card must be skipped before fetch');
  assert.strictEqual(fetchCalls.filter((r) => r.code === 'fn never_mounted() {}').length, 0);

  // 6. Queue cap (HL_MAX_QUEUE = 64) drops overflow cleanly without error-cache poisoning
  fetchMode = 'defer';
  fetchCalls = [];
  deferredFetches = [];
  for (let i = 0; i < 68; i++) {
    ctx.hydrateCodeCard(makeCard(`fn cap_${i}() {}`, true));
  }
  const overflowCard = makeCard('fn cap_overflow() {}', true);
  ctx.hydrateCodeCard(overflowCard);
  await flush();
  assert.strictEqual(overflowCard._rsHlReqKey, undefined, 'overflowed card must clear _rsHlReqKey immediately');
  assert.strictEqual(overflowCard.dataset.hlPending, '1', 'overflowed card stays retryable');
  while (deferredFetches.length > 0) {
    const batch = deferredFetches.splice(0, deferredFetches.length);
    batch.forEach((fn) => fn());
    await flush();
  }
  assert.strictEqual(fetchCalls.length, 68, 'queue cap must limit active+queued fetches to 4 + 64 = 68');
  fetchMode = 'ok';
  ctx.hydrateCodeCard(overflowCard);
  await flush();
  assert.strictEqual(overflowCard.dataset.hlPending, '0', 'overflowed card must retry immediately with zero backoff');
})().catch((err) => { console.error(err); process.exit(1); });
"#;

#[test]
fn web_ui_highlight_round3_regressions() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js");
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(ROUND3_WEB_UI_JS)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "Node round-3 regression test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
