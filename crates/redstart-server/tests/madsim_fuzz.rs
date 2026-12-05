//! Deterministic `madsim` simulation and adversarial fuzzing suite covering:
//! 1. Host-side Mermaid & LaTeX SVG renderers + bounded SHA-256 cache invariants.
//! 2. Authenticated HTTP `/api/render/svg`, `/workspace/file`, and `/workspace/download` endpoints.
//! 3. Concurrent SQLite session history, FTS5 search, prompt queue exactly-once dequeue,
//!    plan persistence, and client state invariants under randomized task interleavings.
//!
//! Run under real deterministic discrete-event simulation with:
//! `RUSTFLAGS="--cfg madsim" MADSIM_TEST_NUM=5 cargo test -p redstart-server --test madsim_fuzz`

use std::collections::HashSet;
use std::fmt::Write as _;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(madsim)]
use std::sync::LazyLock;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use madsim::rand::Rng;
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::prompt_queue_store::{
    EnqueuePromptInput, enqueue_prompt, pop_next_queued_prompt, requeue_prompt,
};
use redstart_server::registry::AgentRegistry;
use redstart_server::render_svg::{
    MAX_SVG_OUTPUT_BYTES, render_svg_cached, render_svg_cached_with_width,
};
use redstart_server::server::{AppState, build_router_with_db};
use tokio::sync::Mutex;
use tower::ServiceExt;

const TEST_TOKEN: &str = "madsim-secret-token-0123456789abcdef";

#[cfg(madsim)]
static TOKIO_RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio reactor bridge")
});

#[cfg(madsim)]
#[allow(clippy::unused_async)]
async fn on_tokio<F>(fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    TOKIO_RT.spawn(async move {
        let _ = tx.send(fut.await);
    });
    rx.recv().expect("tokio host response")
}

#[cfg(not(madsim))]
async fn on_tokio<F>(fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fut.await
}

/// Minimal `Send` deterministic PRNG seeded from `madsim::rand::thread_rng()` so each spawned
/// worker stays 100% reproducible under `MADSIM_TEST_SEED` without holding `ThreadRng` across `.await`.
struct SimRng(u64);

impl SimRng {
    fn from_madsim() -> Self {
        let mut s: u64 = madsim::rand::thread_rng().r#gen();
        if s == 0 {
            s = 0x9e37_79b9_7f4a_7c15;
        }
        Self(s)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_bool(&mut self, num: u64, den: u64) -> bool {
        (self.next_u64() % den) < num
    }

    fn gen_range(&mut self, lo: usize, hi_exclusive: usize) -> usize {
        let span = (hi_exclusive - lo).max(1);
        lo + usize::try_from(self.next_u64() % u64::try_from(span).unwrap_or(1)).unwrap_or(0)
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let suffix: u64 = madsim::rand::thread_rng().r#gen();
    let dir = std::env::temp_dir().join(format!(
        "redstart-madsim-{label}-{}-{suffix:016x}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn gen_adversarial_math(rng: &mut SimRng) -> String {
    const TOKENS: &[&str] = &[
        r"\frac{",
        r"\sqrt[3]{",
        r"\sqrt{",
        r"\big",
        r"\Bigg",
        r"\left(",
        r"\right)",
        r"\text{<script>alert(1)</script>}",
        r"\mathbb{R}",
        r"\alpha",
        r"\sum_{i=1}^{n}",
        "{",
        "}",
        "^",
        "_",
        "+",
        "-",
        "<",
        ">",
        "&",
        "\"",
        "'",
        "\u{FFFE}",
        "\u{FFFF}",
        "\u{0000}",
        "x",
        "2",
    ];
    let len = rng.gen_range(1, 49);
    let mut out = String::with_capacity(len * 6);
    for _ in 0..len {
        out.push_str(TOKENS[rng.gen_range(0, TOKENS.len())]);
    }
    out
}

fn append_extended_mermaid_body(header: &str, count: usize, rng: &mut SimRng, out: &mut String) {
    match header {
        "classDiagram" => {
            let _ = writeln!(out, "  class C0 {{\n    +String <script>\n    +run()\n  }}");
            for i in 0..count {
                let (a, b) = (rng.gen_range(0, 8), rng.gen_range(0, 8));
                let _ = writeln!(out, "  C{a} <|-- C{b} : rel & {i}");
            }
        }
        "erDiagram" => {
            let _ = writeln!(out, "  E0 {{\n    int id PK\n    string <tag>\n  }}");
            for i in 0..count {
                let (a, b) = (rng.gen_range(0, 8), rng.gen_range(0, 8));
                let _ = writeln!(out, "  E{a} ||--o{{ E{b} : \"owns {i}\"");
            }
        }
        "pie showData" => {
            let _ = writeln!(out, "  title <script>Pie</script>");
            for i in 0..count {
                let _ = writeln!(out, "  \"Slice & {i}\" : {}", rng.gen_range(1, 100));
            }
        }
        "xychart-beta" => {
            let _ = writeln!(
                out,
                "  title <tag>XY\n  x-axis [A, B, C, D]\n  y-axis \"Val\" 0 --> 100\n  bar [10, 40, 80, 60]\n  line [15, 55, 70, 90]"
            );
        }
        "quadrantChart" => {
            let _ = writeln!(
                out,
                "  title <img onerror=alert(1)>\n  x-axis Low --> High\n  y-axis Cold --> Hot\n  quadrant-1 TopRight"
            );
            for i in 0..count.min(8) {
                let px = f64::from(u32::try_from(rng.gen_range(0, 100)).unwrap_or(50)) / 100.0;
                let py = f64::from(u32::try_from(rng.gen_range(0, 100)).unwrap_or(50)) / 100.0;
                let _ = writeln!(out, "  Item {i}: [{px:.2}, {py:.2}]");
            }
        }
        "gantt" => {
            let _ = writeln!(
                out,
                "  title <script>Plan</script>\n  dateFormat YYYY-MM-DD\n  section S1"
            );
            for i in 0..count.min(10) {
                let _ = writeln!(
                    out,
                    "  Task & {i} :t{i}, 2026-01-01, {}d",
                    rng.gen_range(1, 14)
                );
            }
        }
        "timeline" => {
            let _ = writeln!(out, "  title History");
            for i in 0..count.min(8) {
                let _ = writeln!(out, "  202{i} : <tag>Event A : Event B");
            }
        }
        "journey" => {
            let _ = writeln!(out, "  title UX\n  section Flow");
            for i in 0..count.min(8) {
                let _ = writeln!(out, "  Step {i}: {}: <user>", rng.gen_range(1, 6));
            }
        }
        "gitGraph" => {
            let _ = writeln!(out, "  commit id: \"c0\"\n  branch feat");
            for i in 1..count.min(10) {
                let _ = writeln!(out, "  commit id: \"c{i}\" tag: \"<t{i}>\"");
            }
            let _ = writeln!(out, "  checkout main\n  merge feat");
        }
        _ => {
            let _ = writeln!(out, "  root((<script>Root))");
            for i in 0..count.min(12) {
                let _ = writeln!(out, "    Branch {i}\n      Leaf & {i}");
            }
        }
    }
}

fn gen_adversarial_mermaid(rng: &mut SimRng) -> String {
    const HEADERS: &[&str] = &[
        "flowchart TD",
        "flowchart LR",
        "graph TB",
        "stateDiagram-v2",
        "sequenceDiagram",
        "classDiagram",
        "erDiagram",
        "pie showData",
        "xychart-beta",
        "quadrantChart",
        "gantt",
        "timeline",
        "journey",
        "gitGraph",
        "mindmap",
    ];
    let header = HEADERS[rng.gen_range(0, HEADERS.len())];
    let mut out = format!("{header}\n");
    let count = rng.gen_range(1, 25);
    match header {
        "sequenceDiagram" => {
            const ARROWS: &[&str] = &["->>", "-->>", "->", "-->"];
            for i in 0..count {
                let (a, b) = (rng.gen_range(0, 8), rng.gen_range(0, 8));
                let arr = ARROWS[rng.gen_range(0, ARROWS.len())];
                let lbl = if i % 3 == 0 {
                    "<script>alert(1)</script>\u{FFFF}"
                } else {
                    "msg & payload"
                };
                let _ = writeln!(out, "  P{a}{arr}P{b}: {lbl}");
            }
        }
        "flowchart TD" | "flowchart LR" | "graph TB" | "stateDiagram-v2" => {
            const ARROWS: &[&str] = &["-->", "-.->", "==>", "---"];
            for i in 0..count {
                let (a, b) = (rng.gen_range(0, 12), rng.gen_range(0, 12));
                let arr = ARROWS[rng.gen_range(0, ARROWS.len())];
                if i % 4 == 0 {
                    let _ = writeln!(
                        out,
                        "  N{a}[\"<img src=x onerror=alert(1)>\"] {arr}|<tag>&\"'| N{b}((End))"
                    );
                } else if header == "stateDiagram-v2" && i == 0 {
                    let _ = writeln!(out, "  [*] --> S{b}: start");
                } else {
                    let _ = writeln!(out, "  N{a}{{Check {i}}} {arr} N{b}([(DB {b})])");
                }
            }
        }
        _ => append_extended_mermaid_body(header, count, rng, &mut out),
    }
    out
}

fn assert_svg_invariants(svg: &str) {
    assert!(svg.starts_with("<svg "), "missing <svg opening: {svg}");
    assert!(svg.ends_with("</svg>"), "missing </svg> closing");
    assert!(
        svg.len() <= MAX_SVG_OUTPUT_BYTES,
        "SVG exceeded output budget: {}",
        svg.len()
    );
    let lower = svg.to_ascii_lowercase();
    for forbidden in [
        "<script",
        "<!doctype",
        "<!entity",
        "<foreignobject",
        "<use ",
        "javascript:",
        "auto-start-reverse",
    ] {
        assert!(
            !lower.contains(forbidden),
            "forbidden token `{forbidden}` in SVG"
        );
    }
    assert!(!svg.contains('\u{FFFE}') && !svg.contains('\u{FFFF}'));
    assert!(
        !svg.chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "illegal XML control char leaked into SVG"
    );
}

#[madsim::test]
async fn madsim_fuzz_svg_parsers_and_cache_invariants() {
    let mut tasks = Vec::new();
    for worker in 0..4u32 {
        let mut rng = SimRng::from_madsim();
        tasks.push(madsim::task::spawn(async move {
            if worker == 0 {
                for bomb in [
                    "\\big".repeat(4096),
                    "\\frac{".repeat(64) + &"x}".repeat(64),
                    "\\sqrt[".repeat(512),
                    "{".repeat(1024) + &"}".repeat(1024),
                    "<".repeat(16_384),
                ] {
                    if let Some(svg) = render_svg_cached("math", &bomb, true) {
                        assert_svg_invariants(&svg);
                    }
                }
                // Adaptive LR -> TD check for narrow phone viewports + raw SVG sanitizer fuzz.
                let wide_lr = "flowchart LR\n  A[Markdown Fence] -->|POST /api/render/svg| B(Rust SVG Engine)\n  B -->|image/svg+xml| C([Web UI])\n  B -->|image/svg+xml| D([Android])";
                let narrow = render_svg_cached_with_width("mermaid", wide_lr, true, Some(360))
                    .expect("narrow mermaid");
                let wide = render_svg_cached_with_width("mermaid", wide_lr, true, Some(1000))
                    .expect("wide mermaid");
                assert_svg_invariants(&narrow);
                assert_svg_invariants(&wide);
                assert_ne!(narrow.as_ref(), wide.as_ref(), "narrow viewport should adapt LR -> TD");
                for raw_svg in [
                    r##"<svg viewBox="0 0 100 40"><rect width="100" height="40" fill="#f05a28"/></svg>"##,
                    "<svg><script>alert(1)</script></svg>",
                    r#"<svg><rect onload="alert(1)" width="10" height="10"/></svg>"#,
                    r##"<svg><use href="#loop"/></svg>"##,
                    "<!DOCTYPE svg><svg></svg>",
                    "<svg><foreignObject><div>x</div></foreignObject></svg>",
                ] {
                    if let Some(clean) = render_svg_cached("svg", raw_svg, true) {
                        assert_svg_invariants(&clean);
                        assert!(!clean.contains("onload"));
                    }
                }
            }
            for _ in 0..75 {
                let dark = rng.gen_bool(1, 2);
                let (kind, src) = if rng.gen_bool(1, 2) {
                    ("math", gen_adversarial_math(&mut rng))
                } else {
                    ("mermaid", gen_adversarial_mermaid(&mut rng))
                };
                if let Some(svg) = render_svg_cached(kind, &src, dark) {
                    assert_svg_invariants(&svg);
                    let again = render_svg_cached(kind, &src, dark).expect("cached hit");
                    assert_eq!(svg.as_ref(), again.as_ref());
                }
                if rng.gen_bool(1, 4) {
                    madsim::time::sleep(Duration::from_millis(1)).await;
                }
            }
        }));
    }
    for t in tasks {
        t.await.expect("svg worker join");
    }
}

async fn make_test_router(workspace_dir: PathBuf) -> axum::Router {
    on_tokio(async move {
        let agent = AgentHandle::spawn("true".to_owned(), Vec::new(), Some(workspace_dir));
        let registry = AgentRegistry::single("agy", "Mock", agent);
        let state = AppState {
            registry,
            token: Some(Arc::new(TEST_TOKEN.to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        };
        let db = ServerDb::open_in_memory().await.expect("test db");
        build_router_with_db(state, db)
    })
    .await
}

async fn send_router_req(
    router: axum::Router,
    req: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, axum::body::Bytes) {
    on_tokio(async move {
        let resp = router.oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = resp.into_body().collect().await.expect("body").to_bytes();
        (status, headers, body)
    })
    .await
}

#[allow(clippy::too_many_lines)]
#[madsim::test]
async fn madsim_fuzz_svg_and_file_http_endpoints() {
    let root = unique_temp_dir("http");
    let ws = root.join("workspace");
    let outside = root.join("outside");
    std::fs::create_dir_all(ws.join("sub")).expect("create ws/sub");
    std::fs::create_dir_all(&outside).expect("create outside");
    std::fs::write(ws.join("hello.txt"), "SAFE_WORKSPACE_CONTENT").expect("write hello.txt");
    std::fs::write(ws.join("sub/data.bin"), b"BINARY_PAYLOAD_1234").expect("write data.bin");
    std::fs::write(outside.join("secret.txt"), "OUTSIDE_SECRET_DO_NOT_LEAK").expect("write secret");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), ws.join("escape_link"))
        .expect("create escape symlink");

    let router = make_test_router(ws.clone()).await;
    let cwd_q = ws.to_string_lossy().into_owned();
    let auth = format!("Bearer {TEST_TOKEN}");

    // 1. Unauthenticated /api/render/svg MUST be rejected with 401 (both /api and /acp/api).
    for path in ["/api/render/svg", "/acp/api/render/svg"] {
        let req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"kind":"math","source":"x^2","theme":"dark"}"#,
            ))
            .expect("req");
        let (status, _, _) = send_router_req(router.clone(), req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} must require auth");
    }

    // 2. Oversized body (> 64 KiB) rejected with 413 even when authenticated.
    let huge_body = format!(r#"{{"kind":"math","source":"{}"}}"#, "x".repeat(70_000));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/render/svg")
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(huge_body))
        .expect("req");
    let (status, _, _) = send_router_req(router.clone(), req).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // 3. Valid authenticated SVG request returns hardened headers + sanitized SVG.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/render/svg")
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"kind":"mermaid","source":"flowchart LR\n  A[Start] --> B[Done]","theme":"dark"}"#,
        ))
        .expect("req");
    let (status, headers, bytes) = send_router_req(router.clone(), req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::X_FRAME_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers
            .get(header::REFERRER_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    let csp = headers
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("sandbox") && csp.contains("frame-ancestors 'none'"));
    let svg_str = std::str::from_utf8(&bytes).expect("utf8 svg");
    assert_svg_invariants(svg_str);

    // 4. Concurrent fuzzed traversal & escape probes against file & download endpoints.
    let bad_paths = Arc::new(vec![
        "../outside/secret.txt",
        "..%2Foutside%2Fsecret.txt",
        "sub/../../outside/secret.txt",
        "escape_link",
        "sub/../escape_link",
        "/etc/passwd",
        "",
        ".",
        "sub",
        "nonexistent.txt",
        "hello.txt%00.png",
    ]);
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let router = router.clone();
        let cwd_q = cwd_q.clone();
        let auth = auth.clone();
        let bad_paths = Arc::clone(&bad_paths);
        let mut rng = SimRng::from_madsim();
        tasks.push(madsim::task::spawn(async move {
            for _ in 0..30 {
                let p = bad_paths[rng.gen_range(0, bad_paths.len())];
                let ep = match rng.gen_range(0, 3) {
                    0 => "/workspace/file",
                    1 => "/workspace/download",
                    _ => "/acp/workspace/download",
                };
                let uri = format!("{ep}?cwd={cwd_q}&path={p}");
                let req = Request::builder()
                    .method(Method::GET)
                    .uri(&uri)
                    .header(header::AUTHORIZATION, &auth)
                    .body(Body::empty())
                    .expect("req");
                let (status, _, body) = send_router_req(router.clone(), req).await;
                assert_ne!(
                    status,
                    StatusCode::OK,
                    "escape path {p} on {ep} returned 200"
                );
                let text = String::from_utf8_lossy(&body);
                assert!(!text.contains("OUTSIDE_SECRET"), "secret leaked via {uri}");
                if rng.gen_bool(1, 5) {
                    madsim::time::sleep(Duration::from_millis(1)).await;
                }
            }
        }));
    }
    for t in tasks {
        t.await.expect("http worker join");
    }

    // 5. Legitimate bearer download succeeds with exact bytes + attachment header.
    let dl_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/workspace/download?cwd={cwd_q}&path=sub/data.bin"))
        .header(header::AUTHORIZATION, &auth)
        .body(Body::empty())
        .expect("dl req");
    let (dl_status, dl_headers, dl_bytes) = send_router_req(router.clone(), dl_req).await;
    assert_eq!(dl_status, StatusCode::OK);
    let cd = dl_headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(cd.contains("attachment") && cd.contains("data.bin"));
    assert_eq!(dl_bytes.as_ref(), b"BINARY_PAYLOAD_1234");

    let _ = std::fs::remove_dir_all(&root);
}

#[allow(clippy::too_many_lines)]
#[madsim::test]
async fn madsim_fuzz_sessions_queue_plans_and_fts_concurrency() {
    let root = unique_temp_dir("sessions");
    let db_path = root.join("sessions.db");
    let db = on_tokio(async move { ServerDb::open(&db_path).await.expect("open sqlite db") }).await;

    // Pre-enqueue 40 prompts across 4 sessions and verify concurrent racing consumers
    // achieve strict exactly-once dequeue with zero duplicates or SQLite lock failures.
    let expected_ids = {
        let db = db.clone();
        on_tokio(async move {
            let mut ids = HashSet::new();
            for i in 0..40u32 {
                let sid = format!("sess-{}", i % 4);
                let text = format!("prompt #{i}");
                let blocks = format!(r#"[{{"type":"text","text":"prompt #{i}"}}]"#);
                let item = enqueue_prompt(
                    db.pool(),
                    &EnqueuePromptInput {
                        session_id: &sid,
                        agent_id: "agy",
                        cwd: "/tmp/ws",
                        text: &text,
                        blocks_json: &blocks,
                        display_label: &text,
                        attachment_count: 0,
                    },
                )
                .await
                .expect("enqueue");
                ids.insert(item.id);
            }
            ids
        })
        .await
    };

    let claimed_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for worker in 0..6u32 {
        let db = db.clone();
        let claimed = Arc::clone(&claimed_ids);
        let mut rng = SimRng::from_madsim();
        tasks.push(madsim::task::spawn(async move {
            let fts_fuzz = [
                "\"unclosed",
                "OR NOT AND ()*",
                "'; DROP TABLE sessions; --",
                "prompt\0null",
                "alpha",
            ];
            for step in 0..35u32 {
                let sid = format!("sess-{}", rng.gen_range(0, 4));
                let op = rng.gen_range(0, 6);
                let do_requeue = rng.gen_bool(3, 20);
                let pinned = rng.gen_bool(3, 10);
                let do_finalize = rng.gen_bool(1, 2);
                let q = fts_fuzz[rng.gen_range(0, fts_fuzz.len())];
                let mode = if rng.gen_bool(1, 2) {
                    "interrupt"
                } else {
                    "invalid_mode_fuzz"
                };
                let db = db.clone();
                let claimed = Arc::clone(&claimed);
                on_tokio(async move {
                    match op {
                        0 => {
                            if let Some(popped) = pop_next_queued_prompt(db.pool(), &sid)
                                .await
                                .expect("pop next")
                            {
                                if do_requeue {
                                    requeue_prompt(db.pool(), &popped).await.expect("requeue");
                                } else {
                                    claimed.lock().await.push(popped.id);
                                }
                            }
                        }
                        1 => {
                            let body = format!("worker {worker} step {step} alpha");
                            db.append_session_message(&sid, "user", "", &body, false)
                                .await
                                .expect("append msg");
                            db.index_turn(&sid, "user", &body).await.expect("index turn");
                        }
                        2 => {
                            let _ = db
                                .upsert_meta(
                                    &sid,
                                    Some(pinned),
                                    Some(false),
                                    Some(&format!("Title {worker}-{step}")),
                                    Some("/tmp/ws"),
                                )
                                .await
                                .expect("upsert meta");
                        }
                        3 => {
                            let plan_json = format!(
                                r#"{{"entries":[{{"content":"Step {step}","status":"in_progress"}}]}}"#
                            );
                            db.upsert_plan_event(&sid, &plan_json)
                                .await
                                .expect("upsert plan");
                            if do_finalize {
                                db.finalize_plan_event(&sid, "end_turn")
                                    .await
                                    .expect("finalize plan");
                            }
                        }
                        4 => {
                            let _ = db.search(q, 10).await;
                        }
                        _ => {
                            let saved = db
                                .update_client_state(Some("agy"), Some(&sid), Some("/tmp/ws"), Some(mode))
                                .await
                                .expect("save state");
                            assert!(
                                saved.busy_send_mode == "queue"
                                    || saved.busy_send_mode == "interrupt"
                            );
                        }
                    }
                })
                .await;
                if rng.gen_bool(3, 10) {
                    madsim::time::sleep(Duration::from_millis(1)).await;
                }
            }
        }));
    }
    for t in tasks {
        t.await.expect("session worker join");
    }

    // Drain any remaining queued items and verify EVERY pre-enqueued ID was claimed exactly once.
    {
        let db = db.clone();
        let claimed = Arc::clone(&claimed_ids);
        on_tokio(async move {
            for s in 0..4 {
                let sid = format!("sess-{s}");
                while let Some(popped) = pop_next_queued_prompt(db.pool(), &sid)
                    .await
                    .expect("drain remaining")
                {
                    claimed.lock().await.push(popped.id);
                }
            }
        })
        .await;
    }
    let claimed = claimed_ids.lock().await;
    let unique_claimed: HashSet<String> = claimed.iter().cloned().collect();
    assert_eq!(
        claimed.len(),
        unique_claimed.len(),
        "duplicate prompt dequeue detected!"
    );
    assert_eq!(
        unique_claimed, expected_ids,
        "missing or unexpected queued IDs"
    );

    let _ = std::fs::remove_dir_all(&root);
}
