//! Loopback HTTP integration tests for `redstart-core` shared workspace/schedules/state REST API.

use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get};
use axum::{Json, Router};
use redstart_core::{
    CoreRailNodeKind, CoreRailTrackKind, core_delete_schedule, core_fetch_active_turns,
    core_fetch_client_state, core_fetch_commit_diff, core_fetch_directories,
    core_fetch_file_content, core_fetch_files, core_fetch_git_diff, core_fetch_git_history,
    core_fetch_git_status, core_fetch_raw_media, core_fetch_schedules, core_fetch_session_meta,
    core_fetch_workspace_files, core_parse_semantic_highlight_json, core_save_client_state,
    core_save_schedule, core_search_server_sessions, core_upsert_session_meta,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::net::TcpListener;

const TEST_TOKEN: &str = "core-api-test-secret";

fn check_auth(headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {TEST_TOKEN}"))
}

#[allow(clippy::too_many_lines)]
async fn spawn_mock_api() -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/workspace/git",
            get(|headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "is_repo": true,
                    "branch": "main",
                    "ahead": 2,
                    "behind": 0,
                    "cwd": q.get("cwd"),
                    "files": [
                        {
                            "path": "src/lib.rs",
                            "status": "M",
                            "staged": true,
                            "added": 12,
                            "removed": 3,
                            "binary": false,
                            "generated": false
                        },
                        {
                            "path": "plates/std/.trn/core.trn",
                            "status": "M",
                            "staged": false,
                            "added": 4,
                            "removed": 1,
                            "binary": false,
                            "generated": true,
                            "vendored": false
                        },
                        {
                            "path": "vendor/lib.js",
                            "status": "M",
                            "staged": false,
                            "added": 2,
                            "removed": 0,
                            "binary": false,
                            "generated": false,
                            "vendored": true
                        }
                    ]
                }))
                .into_response()
            }),
        )
        .route(
            "/workspace/history",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "is_repo": true,
                    "max_lanes": 2,
                    "rail_palette": ["#dd633a", "#79c0ff"],
                    "commits": [{
                        "hash": "abcdef123456",
                        "short_hash": "abcdef1",
                        "parents": ["1111111"],
                        "author": "Alex",
                        "timestamp": 1_700_000_000,
                        "subject": "feat: shared core",
                        "refs": ["HEAD -> main"],
                        "col": 0,
                        "color_idx": 0,
                        "pass_through": [],
                        "in_edges": [],
                        "out_edges": [{"from_col": 0, "to_col": 0, "color_idx": 0}],
                        "rail": {
                            "lanes": 2,
                            "node": {"lane": 0, "color_idx": 0, "kind": "tip"},
                            "tracks": [{"kind": "out_straight", "from_lane": 0, "to_lane": 0, "color_idx": 0}]
                        }
                    }]
                }))
                .into_response()
            }),
        )
        .route(
            "/workspace/commit",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "hash": "abcdef123456",
                    "short_hash": "abcdef1",
                    "parents": ["1111111"],
                    "author": "Alex",
                    "author_email": "alex@example.com",
                    "timestamp": 1_700_000_000,
                    "subject": "feat: shared core",
                    "body": "body",
                    "diff": "+hello",
                    "truncated": false,
                    "files": [{"path": "src/lib.rs", "added": 1, "removed": 0, "binary": false}],
                    "highlight": {
                        "language": "diff",
                        "lines": [[[0, 6, 10]]],
                        "intraline": [[[1, 5]]],
                        "folds": [[0, 4, 3]]
                    }
                }))
                .into_response()
            }),
        )
        .route(
            "/workspace/dirs",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "current_dir": "/repo",
                    "parent_dir": "/",
                    "filter": "",
                    "exists": true,
                    "entries": [{"name": "crates", "path": "/repo/crates", "is_git_repo": false}]
                }))
                .into_response()
            }),
        )
        .route(
            "/workspace/diff",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({ "path": "src/lib.rs", "diff": "+x", "truncated": false, "tab_size": 2 }))
                    .into_response()
            }),
        )
        .route(
            "/workspace/files",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "files": ["Cargo.toml", "Cargo.lock", "src/lib.rs"],
                    "truncated": false,
                    "compact_folders": false,
                    "nested_expand_default": true,
                    "excluded_count": 3,
                    "nested_children": {
                        "Cargo.toml": ["Cargo.lock"]
                    }
                }))
                .into_response()
            }),
        )
        .route(
            "/workspace/file",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "path": "logo.png",
                    "content": "",
                    "truncated": false,
                    "is_binary": true,
                    "mime_type": "image/png",
                    "size_bytes": 4
                }))
                .into_response()
            }),
        )
        .route(
            "/workspace/raw",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                ([0x89u8, b'P', b'N', b'G']).to_vec().into_response()
            }),
        )
        .route(
            "/api/schedules",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!([{
                    "id": "sched-1",
                    "name": "Nightly",
                    "prompt": "Check tests",
                    "cron_expr": "0 2 * * *",
                    "cwd": "/repo",
                    "reuse_session": true,
                    "enabled": true
                }]))
                .into_response()
            })
            .post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "id": body.get("id").and_then(Value::as_str).unwrap_or("sched-new"),
                    "name": body.get("name").and_then(Value::as_str).unwrap_or(""),
                    "prompt": body.get("prompt").and_then(Value::as_str).unwrap_or(""),
                    "cron_expr": body.get("cron_expr").and_then(Value::as_str).unwrap_or(""),
                    "cwd": body.get("cwd").and_then(Value::as_str).unwrap_or(""),
                    "reuse_session": false,
                    "enabled": true
                }))
                .into_response()
            }),
        )
        .route(
            "/api/schedules/{id}",
            delete(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                StatusCode::NO_CONTENT.into_response()
            }),
        )
        .route(
            "/api/meta",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!([
                    {"session_id": "s1", "pinned": true, "archived": false},
                    {"session_id": "s2", "pinned": false, "archived": true}
                ]))
                .into_response()
            })
            .post(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({"ok": true})).into_response()
            }),
        )
        .route(
            "/api/state",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "active_agent_id": "agy",
                    "active_session_id": "s1",
                    "active_cwd": "/repo",
                    "last_sessions_by_agent": {"agy": "s1"},
                    "busy_send_mode": "steer"
                }))
                .into_response()
            })
            .post(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({"ok": true})).into_response()
            }),
        )
        .route(
            "/api/search",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!([{"session_id": "s1", "snippet": "matched snippet"}])).into_response()
            }),
        )
        .route(
            "/api/active-turns",
            get(|headers: HeaderMap| async move {
                if !check_auth(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!([{"agent_id": "agy", "session_id": "s1", "label": "Thinking", "started_at": 42}]))
                    .into_response()
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("ws://127.0.0.1:{}/acp", addr.port()), handle)
}

#[allow(clippy::too_many_lines)]
#[test]
fn workspace_api_round_trips_all_endpoints_and_enforces_auth() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let (ws_url, server_handle) = rt.block_on(spawn_mock_api());
    let tok = Some(TEST_TOKEN.to_owned());

    // Wrong token fails fast with None/Err
    assert!(core_fetch_git_status(&ws_url, Some("wrong".into()), "/repo").is_none());

    let git = core_fetch_git_status(&ws_url, tok.clone(), "/repo").expect("git");
    assert!(git.is_repo);
    assert_eq!(git.branch.as_deref(), Some("main"));
    assert_eq!(git.files.len(), 3);
    assert_eq!(git.files[0].path, "src/lib.rs");
    assert!(!git.files[0].generated);
    assert!(!git.files[0].vendored);
    assert_eq!(git.files[1].path, "plates/std/.trn/core.trn");
    assert!(git.files[1].generated);
    assert!(!git.files[1].vendored);
    assert_eq!(git.files[2].path, "vendor/lib.js");
    assert!(!git.files[2].generated);
    assert!(git.files[2].vendored);

    let hist = core_fetch_git_history(&ws_url, tok.clone(), "/repo", None, false).expect("history");
    assert_eq!(hist.commits.len(), 1);
    let rail = hist.commits[0].rail.as_ref().expect("rail");
    assert_eq!(rail.node.kind, CoreRailNodeKind::Tip);
    assert_eq!(rail.tracks[0].kind, CoreRailTrackKind::OutStraight);

    let commit =
        core_fetch_commit_diff(&ws_url, tok.clone(), "/repo", "abcdef1", None).expect("commit");
    assert_eq!(commit.commit_detail.as_ref().unwrap().author, "Alex");
    let hl = commit.highlight.as_ref().expect("highlight");
    assert_eq!(hl.language, "diff");
    assert_eq!(hl.folds.len(), 1);

    let dirs = core_fetch_directories(&ws_url, tok.clone(), "/repo", None).expect("dirs");
    assert_eq!(dirs.entries[0].name, "crates");

    let diff = core_fetch_git_diff(&ws_url, tok.clone(), "/repo", "src/lib.rs").expect("diff");
    assert_eq!(diff.content, "+x");
    assert_eq!(diff.tab_size, Some(2));

    let files = core_fetch_files(&ws_url, tok.clone(), "/repo", "lib").expect("files");
    assert_eq!(files, vec!["Cargo.toml", "Cargo.lock", "src/lib.rs"]);

    let ws_files =
        core_fetch_workspace_files(&ws_url, tok.clone(), "/repo", "").expect("workspace files");
    assert_eq!(
        ws_files.files,
        vec!["Cargo.toml", "Cargo.lock", "src/lib.rs"]
    );
    assert!(!ws_files.truncated);
    assert!(!ws_files.compact_folders);
    assert!(ws_files.nested_expand_default);
    assert_eq!(ws_files.excluded_count, 3);
    assert_eq!(ws_files.nested_children.len(), 1);
    assert_eq!(ws_files.nested_children[0].parent, "Cargo.toml");
    assert_eq!(ws_files.nested_children[0].children, vec!["Cargo.lock"]);

    let preview =
        core_fetch_file_content(&ws_url, tok.clone(), "/repo", "logo.png").expect("preview");
    assert_eq!(
        preview.raw_bytes.as_deref(),
        Some(&[0x89u8, b'P', b'N', b'G'][..])
    );
    assert_eq!(
        core_fetch_raw_media(&ws_url, tok.clone(), "/repo", "logo.png").as_deref(),
        Some(&[0x89u8, b'P', b'N', b'G'][..])
    );

    let scheds = core_fetch_schedules(&ws_url, tok.clone()).expect("schedules");
    assert_eq!(scheds[0].id, "sched-1");
    let saved = core_save_schedule(
        &ws_url,
        tok.clone(),
        None,
        "Morning",
        "Run checks",
        "0 8 * * *",
        None,
        "/repo",
        false,
        true,
    )
    .expect("save schedule");
    assert_eq!(saved.id, "sched-new");
    assert!(core_delete_schedule(&ws_url, tok.clone(), "sched-1"));

    let meta = core_fetch_session_meta(&ws_url, tok.clone()).expect("meta");
    assert_eq!(meta.pinned, vec!["s1"]);
    assert_eq!(meta.archived, vec!["s2"]);
    assert!(core_upsert_session_meta(
        &ws_url,
        tok.clone(),
        "s1",
        Some(true),
        None,
        None
    ));

    let st = core_fetch_client_state(&ws_url, tok.clone()).expect("state");
    assert_eq!(st.active_agent_id.as_deref(), Some("agy"));
    assert_eq!(st.busy_send_mode.as_deref(), Some("steer"));
    assert!(core_save_client_state(
        &ws_url,
        tok.clone(),
        Some("agy".into()),
        Some("s1".into()),
        Some("/repo".into()),
        Some("steer".into())
    ));

    let hits = core_search_server_sessions(&ws_url, tok.clone(), "match").expect("search");
    assert_eq!(hits[0].key, "s1");

    let turns = core_fetch_active_turns(&ws_url, tok).expect("turns");
    assert_eq!(turns[0].label, "Thinking");

    let parsed_hl = core_parse_semantic_highlight_json(
        r#"{"language":"rust","lines":[[[0,2,1]]],"folds":[[0,5,0]]}"#,
    )
    .expect("hl");
    assert_eq!(parsed_hl.language, "rust");

    server_handle.abort();
}
