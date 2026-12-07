use super::*;

#[test]
fn validates_base_ref_names_strictly() {
    assert_eq!(validate_git_ref_name("main").as_deref(), Ok("main"));
    assert_eq!(
        validate_git_ref_name("origin/main").as_deref(),
        Ok("origin/main")
    );
    assert_eq!(
        validate_git_ref_name("release/v1.2-rc_1").as_deref(),
        Ok("release/v1.2-rc_1")
    );
    assert!(validate_git_ref_name("").is_err());
    assert!(validate_git_ref_name("--exec=evil").is_err());
    assert!(validate_git_ref_name("main..HEAD").is_err());
    assert!(validate_git_ref_name("main@{0}").is_err());
    assert!(validate_git_ref_name("main;rm -rf /").is_err());
    assert!(validate_git_ref_name("branch.lock").is_err());
}

#[tokio::test]
async fn working_tree_and_branch_compare_diffs_work_end_to_end() {
    let unique = format!(
        "redstart-git-review-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "test@example.com"]);
    std::fs::write(dir.join("sub/lib.rs"), "pub fn base() -> i32 { 1 }\n").expect("write");
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);

    // Feature branch commit + working tree edit + untracked file.
    run(&["checkout", "-b", "feat/demo"]);
    std::fs::write(
        dir.join("sub/lib.rs"),
        "pub fn base() -> i32 { 2 }\npub fn feat() {}\n",
    )
    .expect("edit branch");
    std::fs::write(dir.join("sub/added.rs"), "pub const X: i32 = 7;\n").expect("add branch");
    run(&["add", "."]);
    run(&["commit", "-m", "feat commit"]);

    std::fs::write(
        dir.join("sub/lib.rs"),
        "pub fn base() -> i32 { 3 }\npub fn feat() {}\n",
    )
    .expect("working edit");
    std::fs::write(dir.join("sub/untracked.rs"), "fn hi() {}\n").expect("untracked");

    let working = git_all_changes_diff(&dir, Some("working"), None)
        .await
        .expect("working diff");
    assert_eq!(working.mode, "working");
    assert_eq!(working.files.len(), 2);
    assert!(working.diff.contains("sub/lib.rs"));
    assert!(working.diff.contains("sub/untracked.rs"));
    assert!(working.diff.contains("+fn hi() {}"));

    let branch = git_all_changes_diff(&dir, Some("branch"), None)
        .await
        .expect("branch compare diff");
    assert_eq!(branch.mode, "branch");
    assert_eq!(branch.base_ref.as_deref(), Some("main"));
    assert_eq!(branch.head_ref.as_deref(), Some("feat/demo"));
    assert_eq!(branch.files.len(), 2);
    assert!(
        branch
            .files
            .iter()
            .any(|f| f.path == "sub/added.rs" && f.status.as_deref() == Some("A"))
    );
    assert!(branch.diff.contains("pub fn feat()"));

    // Verify subdirectory scoping returns cwd-relative paths.
    let sub_branch = git_all_changes_diff(&dir.join("sub"), Some("branch"), None)
        .await
        .expect("subdir branch compare");
    assert!(sub_branch.files.iter().any(|f| f.path == "added.rs"));
    assert!(sub_branch.diff.contains("diff --git a/added.rs b/added.rs"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn diff_all_preserves_utf8_paths_even_when_core_quotepath_is_true() {
    let unique = format!(
        "redstart-git-review-utf8-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(dir.join("docs")).expect("mkdir");
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "core.quotePath", "true"]);
    std::fs::write(dir.join("docs/café.md"), "base\n").expect("write base");
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);

    run(&["checkout", "-b", "feat/utf8"]);
    std::fs::write(dir.join("docs/café.md"), "base\nbranch edit\n").expect("write branch");
    run(&["add", "."]);
    run(&["commit", "-m", "edit utf8 file"]);

    std::fs::write(
        dir.join("docs/café.md"),
        "base\nbranch edit\nworking edit\n",
    )
    .expect("write working");

    let working = git_all_changes_diff(&dir, Some("working"), None)
        .await
        .expect("working utf8 diff");
    assert!(working.files.iter().any(|f| f.path == "docs/café.md"));
    assert!(
        working
            .diff
            .contains("diff --git a/docs/café.md b/docs/café.md"),
        "expected unquoted UTF-8 path in working diff, got: {}",
        working.diff
    );
    assert!(!working.diff.contains("\\303\\251"));

    let branch = git_all_changes_diff(&dir, Some("branch"), None)
        .await
        .expect("branch utf8 diff");
    assert!(branch.files.iter().any(|f| f.path == "docs/café.md"));
    assert!(
        branch
            .diff
            .contains("diff --git a/docs/café.md b/docs/café.md"),
        "expected unquoted UTF-8 path in branch diff, got: {}",
        branch.diff
    );
    assert!(!branch.diff.contains("\\303\\251"));

    let _ = std::fs::remove_dir_all(&dir);
}
