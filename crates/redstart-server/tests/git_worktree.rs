use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::git_worktree::{
    WorktreeError, cleanup_worktree, create_worktree, derive_worktree_dir_slug,
    list_repo_worktrees, sanitize_worktree_branch,
};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use serde_json::{Value, json};
use tower::ServiceExt;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TestDir(PathBuf);

impl TestDir {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("redstart-wt-{prefix}-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Redstart Test")
        .env("GIT_AUTHOR_EMAIL", "test@redstart.local")
        .env("GIT_COMMITTER_NAME", "Redstart Test")
        .env("GIT_COMMITTER_EMAIL", "test@redstart.local")
        .status()
        .expect("spawn git");
    assert!(status.success(), "git {args:?} failed");
}

fn init_temp_repo() -> (TestDir, PathBuf) {
    let tmp = TestDir::new("repo");
    let repo = tmp.path().join("demo-repo");
    std::fs::create_dir_all(&repo).expect("mkdir repo");
    run_git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "# Demo\n").expect("write readme");
    run_git(&repo, &["add", "README.md"]);
    run_git(&repo, &["commit", "-m", "initial commit"]);
    (tmp, repo)
}

#[test]
fn sanitize_worktree_branch_validates_and_slugifies() {
    let (auto, is_auto) = sanitize_worktree_branch(None).expect("auto branch");
    assert!(is_auto);
    assert!(auto.starts_with("worktree/wt-"));

    let (clean, is_auto2) =
        sanitize_worktree_branch(Some("Feat/OAuth Refresh Flow")).expect("custom branch");
    assert!(!is_auto2);
    assert_eq!(clean, "feat/oauth-refresh-flow");
    assert_eq!(derive_worktree_dir_slug(&clean), "feat-oauth-refresh-flow");

    for bad in [
        "-leading",
        "feat/a..b",
        "foo@{1}",
        "feat/bad.lock",
        "a/b/c/d/e",
    ] {
        assert!(
            matches!(
                sanitize_worktree_branch(Some(bad)),
                Err(WorktreeError::BadRequest(_))
            ),
            "expected bad branch '{bad}' to be rejected"
        );
    }
}

#[tokio::test]
async fn create_list_merge_and_safely_cleanup_git_worktree() {
    let (_tmp, repo) = init_temp_repo();

    // 1. Create a named worktree off main
    let wt = create_worktree(&repo, Some("feat/parallel-agent"), None)
        .await
        .expect("create worktree");
    assert!(!wt.is_main);
    assert!(wt.is_managed);
    assert_eq!(wt.branch.as_deref(), Some("feat/parallel-agent"));
    assert_eq!(wt.base_ref.as_deref(), Some("main"));
    assert!(!wt.is_dirty);
    assert!(wt.is_merged);
    assert!(Path::new(&wt.path).is_dir());

    // 2. Duplicate explicit branch name returns Conflict
    let dup = create_worktree(&repo, Some("feat/parallel-agent"), None).await;
    assert!(matches!(dup, Err(WorktreeError::Conflict(_))));

    // 3. Making uncommitted edit marks dirty and blocks non-force cleanup
    let wt_path = PathBuf::from(&wt.path);
    std::fs::write(wt_path.join("wip.txt"), "uncommitted\n").expect("write wip");
    let listed_dirty = list_repo_worktrees(&repo).await;
    assert!(listed_dirty.is_repo);
    let wt_entry = listed_dirty
        .worktrees
        .iter()
        .find(|w| w.path == wt.path)
        .expect("worktree listed");
    assert!(wt_entry.is_dirty);

    let refused_dirty = cleanup_worktree(&wt_path, true, false).await;
    assert!(matches!(refused_dirty, Err(WorktreeError::Conflict(_))));

    // 4. Commit in worktree -> ahead=1, not merged
    run_git(&wt_path, &["add", "wip.txt"]);
    run_git(&wt_path, &["commit", "-m", "feat: add wip"]);
    let listed_ahead = list_repo_worktrees(&repo).await;
    let wt_ahead = listed_ahead
        .worktrees
        .iter()
        .find(|w| w.path == wt.path)
        .expect("worktree listed");
    assert!(!wt_ahead.is_dirty);
    assert_eq!(wt_ahead.ahead, 1);
    assert!(!wt_ahead.is_merged);

    // 5. Merge into main -> is_merged=true, safe cleanup removes dir & deletes local branch
    run_git(&repo, &["merge", "--ff-only", "feat/parallel-agent"]);
    let listed_merged = list_repo_worktrees(&repo).await;
    let wt_merged = listed_merged
        .worktrees
        .iter()
        .find(|w| w.path == wt.path)
        .expect("worktree listed");
    assert!(wt_merged.is_merged);

    // Refuses to remove the main working tree
    let refused_main = cleanup_worktree(&repo, true, true).await;
    assert!(matches!(refused_main, Err(WorktreeError::BadRequest(_))));

    let cleaned = cleanup_worktree(&wt_path, true, false)
        .await
        .expect("safe cleanup");
    assert_eq!(
        cleaned.deleted_branch.as_deref(),
        Some("feat/parallel-agent")
    );
    assert!(cleaned.pruned);
    assert!(!wt_path.exists());
}

async fn read_json_body(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

async fn post_json_auth(app: &axum::Router, uri: &str, payload: &Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", "Bearer secret-wt-token")
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .expect("req");
    let resp = app.clone().oneshot(req).await.expect("resp");
    let status = resp.status();
    let json = read_json_body(resp).await;
    (status, json)
}

#[tokio::test]
async fn worktree_http_routes_create_discover_and_cleanup() {
    let (_tmp, repo) = init_temp_repo();
    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "true".to_owned(),
        args: vec![],
        cwd: Some(repo.clone()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(repo.clone()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = build_router_with_db(
        AppState {
            registry,
            token: Some(Arc::new("secret-wt-token".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );

    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/worktrees")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let (create_status, created) = post_json_auth(
        &app,
        "/workspace/worktrees",
        &json!({ "cwd": repo.to_string_lossy(), "branch": "fix/http-route", "base_ref": "main" }),
    )
    .await;
    assert_eq!(create_status, StatusCode::CREATED);
    let wt_path = created["worktree"]["path"].as_str().expect("wt path");
    assert_eq!(
        created["worktree"]["branch"].as_str(),
        Some("fix/http-route")
    );

    db.upsert_meta(
        "sess-wt-1",
        None,
        Some(false),
        Some("WT session"),
        Some(wt_path),
    )
    .await
    .expect("upsert meta");

    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/worktrees")
                .header("authorization", "Bearer secret-wt-token")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json = read_json_body(list_resp).await;
    assert!(
        list_json["worktrees"]
            .as_array()
            .expect("arr")
            .iter()
            .any(|w| w["path"].as_str() == Some(wt_path))
    );

    let (clean_status, _) = post_json_auth(
        &app,
        "/workspace/worktrees/cleanup",
        &json!({
            "path": wt_path,
            "delete_branch": true,
            "force": false,
            "archive_session_id": "sess-wt-1"
        }),
    )
    .await;
    assert_eq!(clean_status, StatusCode::OK);
    assert!(!Path::new(wt_path).exists());

    let metas = db.list_meta().await.expect("list meta");
    let sess = metas
        .iter()
        .find(|m| m.session_id == "sess-wt-1")
        .expect("session meta");
    assert!(sess.archived, "cleanup must archive requested session");
}

#[tokio::test]
async fn prunable_worktree_cleanup_prunes_and_deletes_branch() {
    let (_tmp, repo) = init_temp_repo();
    let wt = create_worktree(&repo, Some("feat/prunable-test"), None)
        .await
        .expect("create worktree");
    let wt_path = PathBuf::from(&wt.path);
    std::fs::remove_dir_all(&wt_path).expect("delete worktree externally");

    let listed = list_repo_worktrees(&repo).await;
    let entry = listed
        .worktrees
        .iter()
        .find(|w| w.path == wt.path)
        .expect("prunable worktree still listed");
    assert!(entry.prunable, "worktree should be flagged prunable");

    // Direct cleanup infers main_repo from .redstart-worktrees container without hints.
    let cleaned = cleanup_worktree(&wt_path, true, false)
        .await
        .expect("prunable cleanup should succeed");
    assert!(cleaned.pruned);
    assert_eq!(
        cleaned.deleted_branch.as_deref(),
        Some("feat/prunable-test")
    );
    assert!(cleaned.branch_delete_warning.is_none());

    let listed_after = list_repo_worktrees(&repo).await;
    assert!(
        !listed_after.worktrees.iter().any(|w| w.path == wt.path),
        "prunable worktree must be pruned from git worktree list"
    );

    // Also verify HTTP route prunes a missing worktree using main_repo_path hint and archives session.
    let wt2 = create_worktree(&repo, Some("feat/prunable-http"), None)
        .await
        .expect("create second worktree");
    std::fs::remove_dir_all(&wt2.path).expect("delete second worktree externally");

    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "true".to_owned(),
        args: vec![],
        cwd: Some(repo.clone()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(repo.clone()));
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = build_router_with_db(
        AppState {
            registry,
            token: Some(Arc::new("secret-wt-token".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );
    let (status, body) = post_json_auth(
        &app,
        "/workspace/worktrees/cleanup",
        &json!({
            "path": wt2.path,
            "main_repo_path": wt2.main_repo_path,
            "delete_branch": true,
            "force": false,
            "archive_session_id": "sess-prunable"
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "prunable HTTP cleanup failed: {body}"
    );
    assert_eq!(body["deleted_branch"].as_str(), Some("feat/prunable-http"));
}

#[tokio::test]
async fn path_ambiguous_branch_not_falsely_marked_merged() {
    let (_tmp, repo) = init_temp_repo();
    // Create a top-level directory named `docs` so bare `main...docs` would be path-ambiguous.
    std::fs::create_dir_all(repo.join("docs")).expect("mkdir docs");
    std::fs::write(repo.join("docs/guide.md"), "# Guide\n").expect("write guide");
    run_git(&repo, &["add", "docs/guide.md"]);
    run_git(&repo, &["commit", "-m", "add docs dir"]);

    let wt = create_worktree(&repo, Some("docs"), None)
        .await
        .expect("create docs worktree");
    let wt_path = PathBuf::from(&wt.path);
    std::fs::write(wt_path.join("unmerged.txt"), "wip commit\n").expect("write unmerged");
    run_git(&wt_path, &["add", "unmerged.txt"]);
    run_git(&wt_path, &["commit", "-m", "unmerged docs commit"]);

    let listed = list_repo_worktrees(&repo).await;
    let entry = listed
        .worktrees
        .iter()
        .find(|w| w.path == wt.path)
        .expect("docs worktree listed");
    assert_eq!(entry.ahead, 1);
    assert!(
        !entry.is_merged,
        "unmerged branch sharing name with repo directory must not be marked merged"
    );
}

#[tokio::test]
async fn locked_worktree_requires_force_and_double_force_removes_it() {
    let (_tmp, repo) = init_temp_repo();
    let wt = create_worktree(&repo, Some("feat/locked-wt"), None)
        .await
        .expect("create worktree");
    let wt_path = PathBuf::from(&wt.path);
    run_git(&repo, &["worktree", "lock", &wt.path]);

    let listed = list_repo_worktrees(&repo).await;
    let entry = listed
        .worktrees
        .iter()
        .find(|w| w.path == wt.path)
        .expect("locked worktree listed");
    assert!(entry.locked);

    let err = cleanup_worktree(&wt_path, true, false).await;
    assert!(matches!(err, Err(WorktreeError::Conflict(_))));

    let cleaned = cleanup_worktree(&wt_path, true, true)
        .await
        .expect("force cleanup must pass --force twice for locked worktree");
    assert!(!wt_path.exists());
    assert_eq!(cleaned.deleted_branch.as_deref(), Some("feat/locked-wt"));
}

#[tokio::test]
async fn patch_merged_branch_deletes_cleanly_and_unmerged_branch_reports_warning() {
    let (_tmp, repo) = init_temp_repo();

    // 1. Cherry-picked commit: patch-equivalent to main, not an ancestor of HEAD.
    let wt_cherry = create_worktree(&repo, Some("feat/cherry-merged"), None)
        .await
        .expect("create cherry worktree");
    let cherry_path = PathBuf::from(&wt_cherry.path);
    std::fs::write(cherry_path.join("cherry.txt"), "hello\n").expect("write cherry");
    run_git(&cherry_path, &["add", "cherry.txt"]);
    run_git(&cherry_path, &["commit", "-m", "cherry commit"]);
    run_git(&repo, &["cherry-pick", "feat/cherry-merged"]);

    let listed = list_repo_worktrees(&repo).await;
    let entry = listed
        .worktrees
        .iter()
        .find(|w| w.path == wt_cherry.path)
        .expect("cherry worktree listed");
    assert!(
        entry.is_merged,
        "cherry-picked branch should be detected merged"
    );

    let cleaned = cleanup_worktree(&cherry_path, true, false)
        .await
        .expect("safe cleanup of patch-merged worktree");
    assert_eq!(
        cleaned.deleted_branch.as_deref(),
        Some("feat/cherry-merged"),
        "patch-merged branch must actually be deleted during safe cleanup"
    );
    assert!(cleaned.branch_delete_warning.is_none());

    // 2. Unmerged branch with delete_branch=true, force=false: worktree removed, warning returned.
    let wt_unmerged = create_worktree(&repo, Some("feat/unmerged-warn"), None)
        .await
        .expect("create unmerged worktree");
    let unmerged_path = PathBuf::from(&wt_unmerged.path);
    std::fs::write(unmerged_path.join("solo.txt"), "unmerged\n").expect("write solo");
    run_git(&unmerged_path, &["add", "solo.txt"]);
    run_git(&unmerged_path, &["commit", "-m", "unmerged commit"]);

    let cleaned_warn = cleanup_worktree(&unmerged_path, true, false)
        .await
        .expect("cleanup of clean unmerged worktree");
    assert!(cleaned_warn.deleted_branch.is_none());
    assert!(
        cleaned_warn.branch_delete_warning.is_some(),
        "must report warning when requested branch deletion is refused by git"
    );
}

#[tokio::test]
async fn active_turn_in_interactive_session_blocks_cleanup_without_session_meta_cwd() {
    let (_tmp, repo) = init_temp_repo();
    let wt = create_worktree(&repo, Some("feat/live-turn"), None)
        .await
        .expect("create worktree");
    let wt_path = PathBuf::from(&wt.path);

    let mock_script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"session/new"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"sessionId":"live-wt-sess"}}'
      ;;
  esac
done
"#;
    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "sh".to_owned(),
        args: vec!["-c".to_owned(), mock_script.to_owned()],
        cwd: Some(repo.clone()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(repo.clone()));
    let agent = registry.get_or_spawn("mock").expect("mock handle");
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: Some(Arc::new("secret-wt-token".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );

    // Send session/new with cwd = wt.path without populating session_meta.cwd.
    let new_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "session/new",
        "params": { "cwd": wt.path }
    })
    .to_string();
    agent.send_line(new_req).await.expect("send session/new");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while agent.session_cwd("live-wt-sess").is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for AgentHandle::session_cwd to record live-wt-sess"
        );
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }

    // Hold an active turn on live-wt-sess with ZERO rows in session_meta.
    let turn_guard = agent.begin_transition("live-wt-sess", false);
    let (status, body) = post_json_auth(
        &app,
        "/workspace/worktrees/cleanup",
        &json!({
            "path": wt.path,
            "main_repo_path": wt.main_repo_path,
            "delete_branch": true,
            "force": true
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "active interactive turn must block cleanup with 409 Conflict: {body}"
    );
    assert!(
        wt_path.is_dir(),
        "worktree directory must remain intact while turn is active"
    );

    // Once turn finishes, cleanup succeeds.
    drop(turn_guard);
    let (ok_status, ok_body) = post_json_auth(
        &app,
        "/workspace/worktrees/cleanup",
        &json!({
            "path": wt.path,
            "main_repo_path": wt.main_repo_path,
            "delete_branch": true,
            "force": false
        }),
    )
    .await;
    assert_eq!(
        ok_status,
        StatusCode::OK,
        "cleanup after turn end failed: {ok_body}"
    );
    assert!(!wt_path.exists());
    agent.shutdown();
}

#[tokio::test]
async fn worktree_discovery_finds_idle_non_default_repo_and_prunable_missing_dir() {
    let (_tmp_a, repo_a) = init_temp_repo();
    let (_tmp_b, repo_b) = init_temp_repo();
    let wt_b = create_worktree(&repo_b, Some("feat/idle-other-repo"), None)
        .await
        .expect("create worktree in repo_b");
    let wt_b_path = PathBuf::from(&wt_b.path);

    let mock_script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"session/new"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"sessionId":"idle-other-repo-sess"}}'
      ;;
  esac
done
"#;
    let spec = AgentSpec {
        id: "mock".to_owned(),
        label: "Mock".to_owned(),
        command: "sh".to_owned(),
        args: vec!["-c".to_owned(), mock_script.to_owned()],
        cwd: Some(repo_a.clone()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(repo_a.clone()));
    let agent = registry.get_or_spawn("mock").expect("mock handle");
    let db = ServerDb::open_in_memory().await.expect("db");
    let app = build_router_with_db(
        AppState {
            registry: registry.clone(),
            token: Some(Arc::new("secret-wt-token".to_owned())),
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );

    // Record interactive session in repo_b worktree with zero rows in session_meta and no active turn.
    let new_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "session/new",
        "params": { "cwd": wt_b.path }
    })
    .to_string();
    agent.send_line(new_req).await.expect("send session/new");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while agent.session_cwd("idle-other-repo-sess").is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for AgentHandle::session_cwd to record idle-other-repo-sess"
        );
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }

    // 1. Querying /api/worktrees?cwd=<repo_a> must still discover idle wt_b from AgentHandle cache.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/worktrees?cwd={}", repo_a.display()))
                .header("authorization", "Bearer secret-wt-token")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json_body(resp).await;
    let wts = body["worktrees"].as_array().expect("worktrees array");
    assert!(
        wts.iter().any(|w| w["path"].as_str() == Some(&wt_b.path)),
        "expected idle worktree in repo_b to be discovered: {body}"
    );

    // 2. Delete wt_b directory externally so the only known path for repo_b is the missing worktree dir.
    std::fs::remove_dir_all(&wt_b_path).expect("delete worktree externally");
    let resp_prunable = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/worktrees?cwd={}", repo_a.display()))
                .header("authorization", "Bearer secret-wt-token")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp_prunable.status(), StatusCode::OK);
    let body_prunable = read_json_body(resp_prunable).await;
    let prunable_entry = body_prunable["worktrees"]
        .as_array()
        .expect("worktrees array")
        .iter()
        .find(|w| w["path"].as_str() == Some(&wt_b.path))
        .expect("missing-dir prunable worktree must still be discovered via inferred main repo");
    assert_eq!(prunable_entry["prunable"].as_bool(), Some(true));

    agent.shutdown();
}
