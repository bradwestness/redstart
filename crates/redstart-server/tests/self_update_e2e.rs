//! End-to-end tests for `redstart-server`'s self-update engine against a local loopback
//! mock GitHub Releases API server (zero external network access).

use std::fs;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
#[cfg(unix)]
use flate2::Compression;
#[cfg(unix)]
use flate2::write::GzEncoder;
use redstart_server::agent::AgentHandle;
use redstart_server::db::ServerDb;
use redstart_server::registry::AgentRegistry;
use redstart_server::self_update::{
    UpdateChannel, UpdateSource, check_for_update, check_for_update_for_target,
    perform_update_to_path,
};
use redstart_server::self_update_guard::{release_archive_name, release_target_triple};
use redstart_server::self_update_swap::sha256_hex;
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt;

static UPDATE_TEST_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Clone)]
struct MockReleaseState {
    base_url: String,
    tag: String,
    target: String,
    archive_bytes: Arc<Vec<u8>>,
    sums_text: String,
}

#[cfg(unix)]
fn build_tar_gz_binary(binary_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    {
        let mut builder = tar::Builder::new(&mut gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, binary_name, payload)
            .expect("append tar entry");
        builder.finish().expect("finish tar");
    }
    gz.finish().expect("finish gz")
}

#[cfg(windows)]
fn build_zip_binary(binary_name: &str, payload: &[u8]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(binary_name, opts).expect("start zip");
        writer.write_all(payload).expect("write zip");
        writer.finish().expect("finish zip");
    }
    buf.into_inner()
}

async fn start_mock_github_server(
    tag: &str,
    target: &str,
    archive_bytes: Vec<u8>,
    sums_override: Option<String>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let base_url = format!("http://{addr}");
    let archive_name = release_archive_name(tag, target);
    let sums_text = sums_override
        .unwrap_or_else(|| format!("{}  {archive_name}\n", sha256_hex(&archive_bytes)));
    let state = MockReleaseState {
        base_url: base_url.clone(),
        tag: tag.to_owned(),
        target: target.to_owned(),
        archive_bytes: Arc::new(archive_bytes),
        sums_text,
    };

    let router = Router::new()
        .route(
            "/repos/bradwestness/redstart/releases/latest",
            get(|State(st): State<MockReleaseState>| async move {
                let archive_name = release_archive_name(&st.tag, &st.target);
                axum::Json(json!({
                    "tag_name": st.tag,
                    "draft": false,
                    "prerelease": false,
                    "assets": [
                        {
                            "name": archive_name,
                            "browser_download_url": format!("{}/download/{archive_name}", st.base_url),
                        },
                        {
                            "name": "SHA256SUMS.txt",
                            "browser_download_url": format!("{}/download/SHA256SUMS.txt", st.base_url),
                        }
                    ]
                }))
            }),
        )
        .route(
            "/download/SHA256SUMS.txt",
            get(|State(st): State<MockReleaseState>| async move {
                (StatusCode::OK, st.sums_text.clone())
            }),
        )
        .route(
            "/download/{name}",
            get(|State(st): State<MockReleaseState>| async move {
                (StatusCode::OK, (*st.archive_bytes).clone()).into_response()
            }),
        )
        .with_state(state);

    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    base_url
}

#[cfg(unix)]
#[tokio::test]
async fn self_update_downloads_verifies_smoke_tests_and_swaps_binary() {
    let _guard = UPDATE_TEST_LOCK.lock().await;
    let target = release_target_triple().unwrap_or("x86_64-unknown-linux-musl");
    let fake_bin = b"#!/bin/sh\necho \"redstart-server 9.9.9\"\n";
    let archive = build_tar_gz_binary("redstart-server", fake_bin);
    let base_url = start_mock_github_server("v9.9.9", target, archive, None).await;
    let source = UpdateSource {
        repo: "bradwestness/redstart".to_owned(),
        api_base: base_url,
        allow_loopback_http: true,
    };

    let check = check_for_update(&source, Some(UpdateChannel::Stable), None)
        .await
        .expect("check_for_update");
    assert_eq!(check.latest_tag.as_deref(), Some("v9.9.9"));
    assert_eq!(check.latest_version.as_deref(), Some("9.9.9"));
    assert!(check.update_available);

    let dir = std::env::temp_dir().join(format!("redstart-e2e-upd-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    let exe_path = dir.join("redstart-server");
    fs::write(&exe_path, b"#!/bin/sh\necho \"redstart-server 0.1.0\"\n").expect("write old");

    let applied = perform_update_to_path(
        &source,
        exe_path.clone(),
        target,
        Some(UpdateChannel::Stable),
        None,
        false,
    )
    .await
    .expect("perform_update_to_path");
    assert!(applied.updated);
    assert_eq!(applied.to_version, "9.9.9");
    assert_eq!(fs::read(&exe_path).expect("read swapped"), fake_bin);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn self_update_rejects_checksum_mismatch_and_bad_smoke_test_without_clobbering_binary() {
    let _guard = UPDATE_TEST_LOCK.lock().await;
    let target = release_target_triple().unwrap_or("x86_64-unknown-linux-musl");
    let archive_name = release_archive_name("v9.9.8", target);

    // 1. Checksum mismatch must leave existing binary untouched.
    let good_bin = b"#!/bin/sh\necho \"redstart-server 9.9.8\"\n";
    let archive = build_tar_gz_binary("redstart-server", good_bin);
    let bad_sums = format!("{}  {archive_name}\n", "0".repeat(64));
    let base_bad_sha = start_mock_github_server("v9.9.8", target, archive, Some(bad_sums)).await;

    let dir = std::env::temp_dir().join(format!("redstart-e2e-fail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    let exe_path = dir.join("redstart-server");
    let original = b"original-redstart-server";
    fs::write(&exe_path, original).expect("write original");

    let err = perform_update_to_path(
        &UpdateSource {
            repo: "bradwestness/redstart".to_owned(),
            api_base: base_bad_sha,
            allow_loopback_http: true,
        },
        exe_path.clone(),
        target,
        Some(UpdateChannel::Stable),
        None,
        false,
    )
    .await
    .expect_err("must reject bad SHA-256");
    assert!(err.to_string().contains("SHA-256 checksum mismatch"));
    assert_eq!(fs::read(&exe_path).expect("read original"), original);

    // 2. Binary failing `--version` smoke test must abort and remove staged temp file.
    let bad_bin = b"#!/bin/sh\necho \"not-redstart\"\n";
    let bad_smoke_archive = build_tar_gz_binary("redstart-server", bad_bin);
    let base_bad_smoke = start_mock_github_server("v9.9.7", target, bad_smoke_archive, None).await;
    let err2 = perform_update_to_path(
        &UpdateSource {
            repo: "bradwestness/redstart".to_owned(),
            api_base: base_bad_smoke,
            allow_loopback_http: true,
        },
        exe_path.clone(),
        target,
        Some(UpdateChannel::Stable),
        None,
        false,
    )
    .await
    .expect_err("must reject invalid --version output");
    assert!(err2.to_string().contains("unexpected staged binary"));
    assert_eq!(fs::read(&exe_path).expect("read original"), original);
    // Ensure no leftover staging files remain in dir.
    let entries: Vec<_> = fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(Result::ok)
        .collect();
    assert_eq!(entries.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[tokio::test]
async fn self_update_windows_zip_verifies_smoke_tests_and_swaps_real_binary() {
    let _guard = UPDATE_TEST_LOCK.lock().await;
    let target = release_target_triple().expect("supported windows target");
    let real_bin = fs::read(env!("CARGO_BIN_EXE_redstart-server")).expect("read built exe");
    let archive = build_zip_binary("redstart-server.exe", &real_bin);
    let base_url = start_mock_github_server("v9.9.9", target, archive, None).await;
    let source = UpdateSource {
        repo: "bradwestness/redstart".to_owned(),
        api_base: base_url,
        allow_loopback_http: true,
    };

    let check = check_for_update(&source, Some(UpdateChannel::Stable), None)
        .await
        .expect("check_for_update");
    assert_eq!(check.latest_tag.as_deref(), Some("v9.9.9"));
    assert!(check.update_available);

    let dir = std::env::temp_dir().join(format!("redstart-win-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    let exe_path = dir.join("redstart-server.exe");
    fs::write(&exe_path, b"old-placeholder-exe").expect("write old");

    let applied = perform_update_to_path(
        &source,
        exe_path.clone(),
        target,
        Some(UpdateChannel::Stable),
        None,
        false,
    )
    .await
    .expect("windows perform_update_to_path");
    assert!(applied.updated);
    assert_eq!(applied.to_version, "9.9.9");
    assert_eq!(fs::read(&exe_path).expect("read swapped"), real_bin);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn self_update_http_routes_require_auth_and_csrf_and_healthz_advertises_capability() {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let agent = AgentHandle::spawn("true".to_owned(), Vec::new(), None);
    let registry = AgentRegistry::single("mock", "Mock", agent);
    let state = AppState {
        registry,
        token: Some(Arc::new("secret-token-123".to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    let app = build_router_with_db(state, db);

    // Unauthenticated GET /api/server/update/check -> 401
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/server/update/check")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Unauthenticated POST /api/server/update -> 401
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/server/update")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Cross-origin POST /api/server/update -> 403 CSRF guard
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/server/update")
                .header("host", "localhost:8765")
                .header("origin", "https://evil.example")
                .header("authorization", "Bearer secret-token-123")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Authenticated /acp/healthz subpath alias also responds 200 OK with capabilities.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/acp/healthz")
                .header("authorization", "Bearer secret-token-123")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);

    // Authenticated /healthz advertises capabilities (including self_update on writable dev test binary)
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/healthz")
                .header("authorization", "Bearer secret-token-123")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .expect("body");
    let json: Value = serde_json::from_slice(&bytes).expect("json");
    let caps = json["capabilities"].as_array().expect("capabilities array");
    assert!(
        caps.iter().any(|c| c.as_str() == Some("self_update")),
        "expected self_update in writable test binary capabilities: {caps:?}"
    );
}

fn mock_server_release_json(base: &str, tag: &str, target: &str, prerelease: bool) -> Value {
    let archive = release_archive_name(tag, target);
    json!({
        "tag_name": tag,
        "draft": false,
        "prerelease": prerelease,
        "assets": [
            { "name": archive, "browser_download_url": format!("{base}/dl/{archive}") },
            { "name": "SHA256SUMS.txt", "browser_download_url": format!("{base}/dl/SHA256SUMS.txt") }
        ]
    })
}

#[tokio::test]
async fn resolve_release_skips_android_only_releases_and_sorts_by_semver() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base_url = format!("http://{}", listener.local_addr().expect("addr"));
    let target = "x86_64-unknown-linux-musl";

    let router = Router::new()
        .route(
            "/repos/bradwestness/redstart/releases",
            get({
                let base = base_url.clone();
                move || {
                    let base = base.clone();
                    async move {
                        axum::Json(json!([
                            {
                                "tag_name": "v9.9.9",
                                "draft": false,
                                "prerelease": false,
                                "assets": [{ "name": "redstart-v9.9.9.apk", "browser_download_url": format!("{base}/dl/apk") }]
                            },
                            mock_server_release_json(&base, "v0.1.9", target, false),
                            mock_server_release_json(&base, "v9.3.0-beta.2", target, true),
                            mock_server_release_json(&base, "v9.2.0", target, false),
                        ]))
                    }
                }
            }),
        )
        .route(
            "/repos/bradwestness/redstart/releases/tags/v9.9.9",
            get({
                let base = base_url.clone();
                move || {
                    let base = base.clone();
                    async move {
                        axum::Json(json!({
                            "tag_name": "v9.9.9",
                            "draft": false,
                            "prerelease": false,
                            "assets": [{ "name": "redstart-v9.9.9.apk", "browser_download_url": format!("{base}/dl/apk") }]
                        }))
                    }
                }
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let source = UpdateSource {
        repo: "bradwestness/redstart".to_owned(),
        api_base: base_url,
        allow_loopback_http: true,
    };

    let stable =
        check_for_update_for_target(&source, Some(UpdateChannel::Stable), None, Some(target))
            .await
            .expect("stable check");
    assert_eq!(stable.latest_tag.as_deref(), Some("v9.2.0"));
    assert!(stable.asset_available && stable.update_available);

    let beta = check_for_update_for_target(&source, Some(UpdateChannel::Beta), None, Some(target))
        .await
        .expect("beta check");
    assert_eq!(beta.latest_tag.as_deref(), Some("v9.3.0-beta.2"));
    assert!(beta.asset_available && beta.update_available);

    let pinned = check_for_update_for_target(
        &source,
        Some(UpdateChannel::Stable),
        Some("v9.9.9"),
        Some(target),
    )
    .await
    .expect("pinned check");
    assert_eq!(pinned.latest_tag.as_deref(), Some("v9.9.9"));
    assert!(!pinned.asset_available && !pinned.update_available);
}

#[cfg(unix)]
#[test]
fn setup_server_sh_smoke_test_rejects_non_zero_exit_and_stderr_self_match() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;

    let script_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/setup-server.sh")
        .canonicalize()
        .expect("locate scripts/setup-server.sh");
    let script = fs::read_to_string(&script_path).expect("read setup-server.sh");

    let syntax = Command::new("bash")
        .arg("-n")
        .arg(&script_path)
        .status()
        .expect("bash -n");
    assert!(syntax.success(), "scripts/setup-server.sh failed bash -n");

    let gate_line = r#"if ! ver_out="$("${staged}" --version 2>/dev/null)" || [[ "${ver_out}" != "redstart-server "* ]]; then"#;
    assert!(
        script.contains(gate_line),
        "setup-server.sh must enforce exit code and stdout prefix in --version smoke test"
    );
    assert!(
        !script.contains(r#"ver_out="$("${staged}" --version 2>&1 || true)""#),
        "setup-server.sh must not swallow --version exit codes or merge stderr"
    );

    let dir = std::env::temp_dir().join(format!("redstart-sh-smoke-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    let staged = dir.join("redstart-server");

    let run_gate = |bin: &std::path::Path| -> bool {
        let snippet = format!(
            "set -euo pipefail; staged=\"$1\"; ver_out=\"\"; {gate_line} exit 1; fi; exit 0"
        );
        Command::new("bash")
            .args(["-c", &snippet, "_", &bin.to_string_lossy()])
            .status()
            .expect("run bash gate")
            .success()
    };

    // 1. Non-executable file (bash emits stderr mentioning `/.../redstart-server: Permission denied` + exit 126)
    fs::write(&staged, b"not-executable").expect("write non-exec");
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o644)).expect("chmod 644");
    assert!(
        !run_gate(&staged),
        "non-executable binary must fail smoke test"
    );

    // 2. Executable writing valid-looking banner to stderr and exiting non-zero
    fs::write(
        &staged,
        b"#!/bin/sh\necho 'redstart-server 9.9.9' >&2\nexit 1\n",
    )
    .expect("write stderr fail");
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).expect("chmod 755");
    assert!(
        !run_gate(&staged),
        "non-zero stderr-only binary must fail smoke test"
    );

    // 3. Executable printing substring `redstart-server` mid-line on stdout
    fs::write(
        &staged,
        b"#!/bin/sh\necho 'error: redstart-server broken'\n",
    )
    .expect("write bad banner");
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).expect("chmod 755");
    assert!(
        !run_gate(&staged),
        "non-prefix stdout banner must fail smoke test"
    );

    // 4. Valid `redstart-server <version>` binary on stdout with exit 0
    fs::write(&staged, b"#!/bin/sh\necho 'redstart-server 9.9.9'\n").expect("write valid");
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).expect("chmod 755");
    assert!(
        run_gate(&staged),
        "valid --version binary must pass smoke test"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn setup_server_ps1_smoke_test_enforces_exit_code_and_stdout_prefix() {
    let script_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/setup-server.ps1")
        .canonicalize()
        .expect("locate scripts/setup-server.ps1");
    let script = fs::read_to_string(&script_path).expect("read setup-server.ps1");

    assert!(
        script.contains("$global:LASTEXITCODE = -1"),
        "setup-server.ps1 must initialize $global:LASTEXITCODE to a non-zero sentinel before --version"
    );
    assert!(
        script.contains("$rawVer = & $staged --version 2>$null"),
        "setup-server.ps1 must capture stdout only (2>$null) for --version smoke test"
    );
    assert!(
        script.contains("$verOk = $?"),
        "setup-server.ps1 must check $? immediately after invoking $staged --version"
    );
    assert!(
        script.contains(
            r#"if (-not $verOk -or $verCode -ne 0 -or $verOut -notlike "redstart-server *") {"#
        ),
        "setup-server.ps1 must enforce $verOk, exit code 0, and strict 'redstart-server *' stdout prefix"
    );
    assert!(
        !script.contains("& $staged --version 2>&1"),
        "setup-server.ps1 must not merge stderr into --version stdout"
    );
    assert!(
        !script.contains(r#"-notlike "*redstart-server*""#),
        "setup-server.ps1 must not accept loose substring '*redstart-server*' match"
    );
}
