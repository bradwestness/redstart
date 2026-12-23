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

    let history = git_history_graph(&dir, None, Some(20), false).await;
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

#[tokio::test]
async fn workspace_file_diff_and_highlight_api_emit_semantic_folds() {
    let dir = unique_temp_dir("redstart-folds-e2e");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "t@example.com"]);
    run_git(&["config", "user.name", "T"]);

    let v1 = "pub fn alpha() {\n    let a = 1;\n    let b = 2;\n    let _ = a + b;\n}\n";
    std::fs::write(dir.join("lib.rs"), v1).expect("write v1");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "init"]);

    let v2 = concat!(
        "pub fn alpha() {\n",
        "    let a = 1;\n",
        "    let b = 2;\n",
        "    let _ = a + b;\n",
        "}\n",
        "pub fn beta() {\n",
        "    let x = 10;\n",
        "    let y = 20;\n",
        "    let _ = x + y;\n",
        "}\n",
    );
    std::fs::write(dir.join("lib.rs"), v2).expect("write v2");

    let file_resp = read_workspace_file(&dir, "lib.rs")
        .await
        .expect("read file");
    let file_hl = file_resp.highlight.expect("file highlight");
    assert!(
        file_hl
            .folds
            .contains(&[0, 4, redstart_server::highlight::fold_kind::REGION])
    );
    assert!(
        file_hl
            .folds
            .contains(&[5, 9, redstart_server::highlight::fold_kind::REGION])
    );

    let diff_resp = git_file_diff(&dir, "lib.rs").await.expect("git diff");
    let diff_hl = diff_resp.highlight.expect("diff highlight");
    assert!(
        diff_hl
            .folds
            .iter()
            .any(|f| f[2] == redstart_server::highlight::fold_kind::HUNK),
        "expected HUNK fold in git_file_diff: {:?}",
        diff_hl.folds
    );
    assert!(
        diff_hl
            .folds
            .iter()
            .any(|f| f[2] == redstart_server::highlight::fold_kind::REGION),
        "expected REGION fold for added beta() in git_file_diff: {:?}",
        diff_hl.folds
    );

    let app = test_router(None).await;
    let body = serde_json::to_vec(&json!({
        "code": v2,
        "language": "rust",
        "is_diff": false
    }))
    .expect("json");
    let resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/highlight")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let raw = to_bytes(resp.into_body(), 256 * 1024).await.expect("bytes");
    let parsed: Value = serde_json::from_slice(&raw).expect("parse json");
    let folds = parsed["folds"].as_array().expect("folds array");
    assert!(folds.len() >= 2, "expected at least 2 folds: {folds:?}");

    let _ = std::fs::remove_dir_all(&dir);
}
