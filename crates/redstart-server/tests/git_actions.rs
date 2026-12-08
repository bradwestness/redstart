use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use redstart_server::git_actions::{
    git_branch, git_commit, git_discard, git_repo_meta, git_stage, git_stash, git_sync, git_unstage,
};

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "redstart-git-actions-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn init_demo_repo(dir: &Path) {
    run_git(dir, &["init", "-q", "-b", "main"]);
    run_git(dir, &["config", "user.name", "Test Dev"]);
    run_git(dir, &["config", "user.email", "test@example.dev"]);
    fs::write(dir.join("README.md"), "# Demo\n").unwrap();
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "-q", "-m", "initial commit"]);
}

#[tokio::test]
async fn stage_unstage_discard_commit_and_stash_end_to_end() {
    let tmp = TestDir::new("e2e");
    let repo = tmp.path();
    init_demo_repo(repo);

    // 1. Modify tracked file and add untracked file.
    fs::write(repo.join("README.md"), "# Demo\nupdated\n").unwrap();
    fs::write(repo.join("notes.txt"), "scratch\n").unwrap();

    // Stage single file -> verify staged count.
    let res = git_stage(repo, &["README.md".to_owned()], false)
        .await
        .expect("stage README.md");
    assert!(res.ok);
    assert!(
        res.status
            .files
            .iter()
            .any(|f| f.path == "README.md" && f.staged)
    );

    // Unstage single file -> verify unstaged again.
    let res = git_unstage(repo, &["README.md".to_owned()], false)
        .await
        .expect("unstage README.md");
    assert!(
        res.status
            .files
            .iter()
            .any(|f| f.path == "README.md" && !f.staged)
    );

    // Discard without confirmation is rejected.
    assert!(
        git_discard(repo, &["notes.txt".to_owned()], false)
            .await
            .is_err()
    );

    // Discard untracked file with confirmation removes it cleanly.
    let res = git_discard(repo, &["notes.txt".to_owned()], true)
        .await
        .expect("discard untracked");
    assert!(!repo.join("notes.txt").exists());
    assert!(!res.status.files.iter().any(|f| f.path == "notes.txt"));

    // Stash push + list + pop restores tracked edit.
    git_stash(repo, "push", Some("wip note"), true, None, false)
        .await
        .expect("stash push");
    let meta = git_repo_meta(repo).await;
    assert_eq!(meta.stashes.len(), 1);
    assert!(meta.stashes[0].message.contains("wip note"));

    git_stash(repo, "pop", None, false, Some("stash@{0}"), false)
        .await
        .expect("stash pop");
    assert!(
        fs::read_to_string(repo.join("README.md"))
            .unwrap()
            .contains("updated")
    );

    // Commit with empty message rejected; commit with stage_all succeeds.
    assert!(git_commit(repo, "   ", true).await.is_err());
    let committed = git_commit(repo, "docs: update README", true)
        .await
        .expect("commit");
    assert_eq!(committed.status.files.len(), 0);
}

#[tokio::test]
async fn unstage_works_in_unborn_repo_without_head_commit() {
    let tmp = TestDir::new("e2e");
    let repo = tmp.path();
    run_git(repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("first.txt"), "hello\n").unwrap();

    git_stage(repo, &[], true).await.expect("stage all unborn");
    let res = git_unstage(repo, &["first.txt".to_owned()], false)
        .await
        .expect("unstage unborn file");
    assert!(
        res.status
            .files
            .iter()
            .any(|f| f.path == "first.txt" && f.status == "??")
    );
}

#[tokio::test]
async fn branch_fetch_ff_pull_and_push_surfaces_remote_pr_url() {
    let tmp = TestDir::new("e2e");
    let bare = tmp.path().join("remote.git");
    let work = tmp.path().join("work");
    fs::create_dir_all(&bare).unwrap();
    fs::create_dir_all(&work).unwrap();

    run_git(&bare, &["init", "--bare", "-q", "-b", "main"]);
    init_demo_repo(&work);
    run_git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run_git(&work, &["push", "-q", "-u", "origin", "main"]);

    // Install a standard git post-receive hook simulating a forge printing a PR URL on `remote:`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook_path = bare.join("hooks/post-receive");
        fs::write(
            &hook_path,
            "#!/bin/sh\necho 'Create a pull request for feat/quick on GitHub by visiting:'\necho '  https://github.com/acme/demo/pull/new/feat/quick'\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&hook_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&hook_path, perms).unwrap();
    }

    // Create & switch to a feature branch.
    let br = git_branch(&work, "create", "feat/quick", None)
        .await
        .expect("create branch");
    assert_eq!(br.status.branch.as_deref(), Some("feat/quick"));

    fs::write(work.join("feature.rs"), "pub fn ok() {}\n").unwrap();
    git_commit(&work, "feat: add ok()", true)
        .await
        .expect("commit feature");

    // Push without confirmation rejected.
    assert!(
        git_sync(&work, "push", true, Some("origin"), false)
            .await
            .is_err()
    );

    // Confirmed push with set_upstream succeeds and extracts remote PR URL.
    let pushed = git_sync(&work, "push", true, Some("origin"), true)
        .await
        .expect("push feature");
    assert!(pushed.ok);
    #[cfg(unix)]
    {
        assert_eq!(pushed.remote_urls.len(), 1);
        assert_eq!(
            pushed.remote_urls[0].url,
            "https://github.com/acme/demo/pull/new/feat/quick"
        );
        assert_eq!(pushed.remote_urls[0].label, "Create Pull Request");
    }

    // Fetch & fast-forward pull succeed cleanly.
    git_sync(&work, "fetch", false, None, false)
        .await
        .expect("fetch");
    git_sync(&work, "pull", false, None, false)
        .await
        .expect("ff pull");

    // Switch back to main.
    let sw = git_branch(&work, "switch", "main", None)
        .await
        .expect("switch main");
    assert_eq!(sw.status.branch.as_deref(), Some("main"));
}

#[tokio::test]
async fn literal_pathspecs_protect_bracketed_filenames_and_reject_short_magic() {
    let tmp = TestDir::new("literal-pathspecs");
    let repo = tmp.path();
    init_demo_repo(repo);

    // 1. Untracked bracketed filename must not glob-match sibling `app/i/page.tsx`.
    fs::create_dir_all(repo.join("app/[id]")).unwrap();
    fs::create_dir_all(repo.join("app/i")).unwrap();
    fs::write(repo.join("app/[id]/page.tsx"), "bracketed\n").unwrap();
    fs::write(repo.join("app/i/page.tsx"), "sibling\n").unwrap();

    git_discard(repo, &["app/[id]/page.tsx".to_owned()], true)
        .await
        .expect("discard untracked bracketed file");
    assert!(!repo.join("app/[id]/page.tsx").exists());
    assert_eq!(
        fs::read_to_string(repo.join("app/i/page.tsx")).unwrap(),
        "sibling\n"
    );

    // 2. Tracked modified bracketed filename must not glob-restore sibling `app/i/page.tsx`.
    fs::write(repo.join("app/[id]/page.tsx"), "v1-bracketed\n").unwrap();
    fs::write(repo.join("app/i/page.tsx"), "v1-sibling\n").unwrap();
    run_git(repo, &["add", "--", "app/[id]/page.tsx", "app/i/page.tsx"]);
    run_git(repo, &["commit", "-q", "-m", "add bracketed and sibling"]);

    fs::write(repo.join("app/[id]/page.tsx"), "v2-bracketed\n").unwrap();
    fs::write(repo.join("app/i/page.tsx"), "v2-sibling\n").unwrap();
    git_discard(repo, &["app/[id]/page.tsx".to_owned()], true)
        .await
        .expect("discard tracked bracketed file");
    assert_eq!(
        fs::read_to_string(repo.join("app/[id]/page.tsx")).unwrap(),
        "v1-bracketed\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("app/i/page.tsx")).unwrap(),
        "v2-sibling\n"
    );

    // 3. Short-form pathspec magic and glob wildcards must not escape cwd or match arbitrary files.
    let sub = repo.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(repo.join("secret.txt"), "top secret\n").unwrap();
    fs::write(sub.join("local.txt"), "local file\n").unwrap();

    assert!(
        git_stage(&sub, &[":/secret.txt".to_owned()], false)
            .await
            .is_err()
    );
    assert!(git_stage(&sub, &["*".to_owned()], false).await.is_err());
    let meta = git_repo_meta(repo).await;
    assert_eq!(meta.staged_count, 0);
}

#[tokio::test]
async fn unstage_renamed_file_unstages_both_new_and_old_paths() {
    let tmp = TestDir::new("unstage-rename");
    let repo = tmp.path();
    init_demo_repo(repo);

    // 1. Same-directory staged rename at repo root.
    fs::write(repo.join("old.txt"), "important content\n").unwrap();
    fs::write(repo.join("top_old.txt"), "cross-dir content\n").unwrap();
    fs::create_dir_all(repo.join("sub")).unwrap();
    run_git(repo, &["add", "old.txt", "top_old.txt"]);
    run_git(repo, &["commit", "-q", "-m", "add rename fixtures"]);

    run_git(repo, &["mv", "old.txt", "new.txt"]);
    let res = git_unstage(repo, &["new.txt".to_owned()], false)
        .await
        .expect("unstage renamed file");
    assert!(
        res.status.files.iter().all(|f| !f.staged),
        "expected neither new.txt nor old.txt to remain staged: {:?}",
        res.status.files
    );
    assert!(
        res.status
            .files
            .iter()
            .any(|f| f.path == "old.txt" && !f.staged && f.worktree_status.as_deref() == Some("D"))
    );
    assert!(
        res.status
            .files
            .iter()
            .any(|f| f.path == "new.txt" && f.status == "??")
    );

    // 2. Cross-directory staged rename unstaged from a subdirectory cwd.
    run_git(repo, &["mv", "top_old.txt", "sub/moved.txt"]);
    let sub = repo.join("sub");
    let sub_res = git_unstage(&sub, &["moved.txt".to_owned()], false)
        .await
        .expect("unstage cross-dir renamed file from subdirectory");
    assert!(
        sub_res.status.files.iter().all(|f| !f.staged),
        "expected sub-cwd status to have no staged entries: {:?}",
        sub_res.status.files
    );
    let root_meta = git_repo_meta(repo).await;
    assert_eq!(
        root_meta.staged_count, 0,
        "expected top_old.txt deletion to also be unstaged at repo root"
    );
}

#[tokio::test]
async fn git_status_and_changes_partial_support_conditional_etag_304() {
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use redstart_server::git_status::{git_changes_partial_response, git_status_json_response};

    let tmp = TestDir::new("etag-304");
    let repo = tmp.path();
    init_demo_repo(repo);

    // Initial JSON and HTML partial responses emit matching weak ETags.
    let empty_headers = HeaderMap::new();
    let json_resp = git_status_json_response(&empty_headers, repo).await;
    assert_eq!(json_resp.status(), StatusCode::OK);
    let etag = json_resp
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("JSON response ETag")
        .to_owned();
    assert!(etag.starts_with("W/\""));

    let html_resp = git_changes_partial_response(&empty_headers, repo).await;
    assert_eq!(html_resp.status(), StatusCode::OK);
    assert_eq!(
        html_resp
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok()),
        Some(etag.as_str())
    );

    // Repeating with matching If-None-Match returns 304 Not Modified on both endpoints.
    let mut cond_headers = HeaderMap::new();
    cond_headers.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&etag).unwrap());
    assert_eq!(
        git_status_json_response(&cond_headers, repo).await.status(),
        StatusCode::NOT_MODIFIED
    );
    assert_eq!(
        git_changes_partial_response(&cond_headers, repo)
            .await
            .status(),
        StatusCode::NOT_MODIFIED
    );

    // Modifying a file invalidates the ETag and returns 200 OK with a fresh ETag.
    fs::write(repo.join("README.md"), "# changed\n").unwrap();
    let fresh_json = git_status_json_response(&cond_headers, repo).await;
    assert_eq!(fresh_json.status(), StatusCode::OK);
    let new_etag = fresh_json
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("fresh ETag")
        .to_owned();
    assert_ne!(new_etag, etag);
}
