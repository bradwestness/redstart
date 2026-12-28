use super::*;

#[test]
fn parses_git_porcelain_v1_branch_ahead_behind_and_files() {
    let sample = "\
## main...origin/main [ahead 2, behind 1]
 M crates/redstart-server/src/server.rs
A  crates/redstart-server/src/workspace.rs
MM crates/redstart-server/src/web.rs
?? notes.md
R  old.rs -> new.rs
";
    let parsed = parse_porcelain_status(sample);
    assert!(parsed.is_repo);
    assert_eq!(parsed.branch.as_deref(), Some("main"));
    assert_eq!(parsed.ahead, 2);
    assert_eq!(parsed.behind, 1);
    assert_eq!(parsed.files.len(), 5);
    assert_eq!(parsed.files[0].path, "crates/redstart-server/src/server.rs");
    assert!(!parsed.files[0].staged);
    assert_eq!(parsed.files[0].index_status, None);
    assert_eq!(parsed.files[0].worktree_status.as_deref(), Some("M"));

    assert_eq!(
        parsed.files[1].path,
        "crates/redstart-server/src/workspace.rs"
    );
    assert!(parsed.files[1].staged);
    assert_eq!(parsed.files[1].index_status.as_deref(), Some("A"));
    assert_eq!(parsed.files[1].worktree_status, None);

    assert_eq!(parsed.files[2].status, "MM");
    assert!(parsed.files[2].staged);
    assert_eq!(parsed.files[2].index_status.as_deref(), Some("M"));
    assert_eq!(parsed.files[2].worktree_status.as_deref(), Some("M"));

    assert_eq!(parsed.files[3].status, "??");
    assert_eq!(parsed.files[4].path, "new.rs");
    assert_eq!(parsed.files[4].old_path.as_deref(), Some("old.rs"));
}

#[test]
fn parses_porcelain_z_including_renames_and_spaces() {
    let payload = b"## feat/demo...origin/feat/demo [ahead 1]\0 M path with spaces/a.kt\0R  src/new name.rs\0src/old name.rs\0?? nested/new.txt\0";
    let parsed = parse_porcelain_z_status(payload);
    assert_eq!(parsed.branch.as_deref(), Some("feat/demo"));
    assert_eq!(parsed.ahead, 1);
    assert_eq!(parsed.files.len(), 3);
    assert_eq!(parsed.files[0].path, "path with spaces/a.kt");
    assert_eq!(parsed.files[1].path, "src/new name.rs");
    assert_eq!(parsed.files[1].old_path.as_deref(), Some("src/old name.rs"));
    assert_eq!(parsed.files[1].status, "R");
    assert_eq!(parsed.files[2].path, "nested/new.txt");
}

#[test]
fn caps_git_porcelain_file_list() {
    use std::fmt::Write as _;
    let mut sample = String::from("## main\n");
    for i in 0..(MAX_GIT_STATUS_FILES + 500) {
        let _ = writeln!(sample, "?? file_{i:05}.txt");
    }
    let parsed = parse_porcelain_status(&sample);
    assert!(parsed.is_repo);
    assert_eq!(parsed.files.len(), MAX_GIT_STATUS_FILES);
}

#[test]
fn parses_numstat_z_with_binary_and_renames() {
    let payload =
        b"14\t3\tsrc/main.rs\x00-\t-\tassets/logo.png\x005\t2\t\x00src/old.rs\x00src/new.rs\x00";
    let stats = parse_numstat_z(payload);
    assert_eq!(stats.len(), 3);
    assert_eq!(
        stats[0],
        (
            "src/main.rs".to_owned(),
            NumstatEntry {
                added: 14,
                removed: 3,
                binary: false
            }
        )
    );
    assert_eq!(
        stats[1],
        (
            "assets/logo.png".to_owned(),
            NumstatEntry {
                added: 0,
                removed: 0,
                binary: true
            }
        )
    );
    assert_eq!(
        stats[2],
        (
            "src/new.rs".to_owned(),
            NumstatEntry {
                added: 5,
                removed: 2,
                binary: false
            }
        )
    );
}

#[test]
fn parses_git_numstat_output_with_renames_and_binary() {
    let sample = "14\t3\tsrc/main.rs\n-\t-\tassets/logo.png\n7\t1\tsrc/{old.rs => new.rs}\n";
    let stats = parse_numstat(sample);
    assert_eq!(stats.len(), 3);
    assert_eq!(stats[0].0, "src/main.rs");
    assert_eq!(stats[0].1.added, 14);
    assert!(!stats[0].1.binary);
    assert_eq!(stats[1].0, "assets/logo.png");
    assert!(stats[1].1.binary);
    assert_eq!(stats[2].0, "src/new.rs");
    assert_eq!(stats[2].1.added, 7);
}

#[tokio::test]
async fn git_status_summary_expands_untracked_dirs_and_counts_lines() {
    let unique = format!(
        "redstart-git-status-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(dir.join("new_dir")).expect("mkdir");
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
    std::fs::write(dir.join("tracked.txt"), "one\ntwo\n").expect("write tracked");
    run(&["add", "tracked.txt"]);
    run(&["commit", "-m", "init"]);

    std::fs::write(
        dir.join("new_dir/hello.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\n",
    )
    .expect("write untracked");
    std::fs::write(
        dir.join("new_dir/pic.png"),
        b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR",
    )
    .expect("write binary");
    run(&["mv", "tracked.txt", "renamed.txt"]);
    std::fs::write(dir.join("renamed.txt"), "one\ntwo\nthree\n").expect("edit renamed");

    let summary = git_status_summary(&dir).await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(summary.is_repo);
    assert_eq!(summary.branch.as_deref(), Some("main"));

    let hello = summary
        .files
        .iter()
        .find(|f| f.path == "new_dir/hello.rs")
        .expect("expanded untracked text file");
    assert_eq!(hello.status, "??");
    assert_eq!(hello.added, 3);
    assert!(!hello.binary);

    let pic = summary
        .files
        .iter()
        .find(|f| f.path == "new_dir/pic.png")
        .expect("expanded untracked binary file");
    assert!(pic.binary);
    assert_eq!(pic.added, 0);

    let renamed = summary
        .files
        .iter()
        .find(|f| f.path == "renamed.txt")
        .expect("renamed file");
    assert_eq!(renamed.old_path.as_deref(), Some("tracked.txt"));
    assert!(renamed.staged);
    assert_eq!(renamed.index_status.as_deref(), Some("R"));
    assert_eq!(renamed.worktree_status.as_deref(), Some("M"));
    assert_eq!(renamed.added, 1);
}

#[tokio::test]
async fn git_rm_cached_keeps_staged_deletion_and_untracked_stats_distinct() {
    let unique = format!(
        "redstart-git-rm-cached-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).expect("mkdir");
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
    std::fs::write(dir.join("config.env"), "A=1\nB=2\nC=3\nD=4\n").expect("write config");
    run(&["add", "config.env"]);
    run(&["commit", "-m", "init"]);

    // Untrack committed file while leaving a modified 2-line version on disk.
    run(&["rm", "--cached", "config.env"]);
    std::fs::write(dir.join("config.env"), "NEW_A=1\nNEW_B=2\n").expect("rewrite untracked");

    let summary = git_status_summary(&dir).await;
    let _ = std::fs::remove_dir_all(&dir);

    let deleted = summary
        .files
        .iter()
        .find(|f| f.path == "config.env" && f.status == "D")
        .expect("staged deletion entry");
    assert!(deleted.staged);
    assert_eq!(deleted.added, 0);
    assert_eq!(deleted.removed, 4);

    let untracked = summary
        .files
        .iter()
        .find(|f| f.path == "config.env" && f.status == "??")
        .expect("untracked entry");
    assert!(!untracked.staged);
    assert_eq!(untracked.added, 2);
    assert_eq!(
        untracked.removed, 0,
        "untracked entry must not inherit staged deletion removed count"
    );
}

#[tokio::test]
async fn git_status_summary_from_subdirectory_returns_cwd_relative_paths_and_stats() {
    let unique = format!(
        "redstart-git-subdir-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    let sub = dir.join("crates/sub");
    std::fs::create_dir_all(&sub).expect("mkdir sub");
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
    // Enable diff.relative=true to ensure numstats still align with status paths.
    run(&["config", "diff.relative", "true"]);

    std::fs::write(dir.join("root_only.txt"), "root\n").expect("write root");
    std::fs::write(sub.join("tracked.rs"), "fn a() {}\n").expect("write tracked");
    std::fs::write(sub.join("old_name.rs"), "fn old() {}\n").expect("write old");
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);

    std::fs::write(dir.join("root_only.txt"), "root\nchanged\n").expect("edit root");
    std::fs::write(sub.join("tracked.rs"), "fn a() {}\nfn b() {}\n").expect("edit tracked");
    run(&["mv", "crates/sub/old_name.rs", "crates/sub/new_name.rs"]);
    std::fs::write(sub.join("new_name.rs"), "fn old() {}\nfn extra() {}\n").expect("edit renamed");
    std::fs::write(sub.join("untracked.rs"), "one\ntwo\nthree\n").expect("write untracked");
    std::fs::write(sub.join("pic.png"), b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR").expect("write png");

    let summary = git_status_summary(&sub).await;
    let diff = crate::workspace::git_file_diff(&sub, "tracked.rs")
        .await
        .expect("diff for cwd-relative tracked.rs should succeed");
    let full = crate::workspace::read_workspace_file(&sub, "untracked.rs")
        .await
        .expect("read for cwd-relative untracked.rs should succeed");
    let _ = std::fs::remove_dir_all(&dir);

    assert!(summary.is_repo);
    assert_eq!(summary.branch.as_deref(), Some("main"));
    assert!(
        !summary.files.iter().any(|f| f.path.contains("root_only")),
        "sibling/root files outside cwd must be excluded: {:?}",
        summary.files
    );

    let tracked = summary
        .files
        .iter()
        .find(|f| f.path == "tracked.rs")
        .expect("cwd-relative tracked.rs");
    assert_eq!(tracked.added, 1);
    assert_eq!(tracked.removed, 0);
    assert!(!tracked.binary);

    let renamed = summary
        .files
        .iter()
        .find(|f| f.path == "new_name.rs")
        .expect("cwd-relative new_name.rs");
    assert_eq!(renamed.old_path.as_deref(), Some("old_name.rs"));
    assert_eq!(renamed.added, 1);

    let untracked = summary
        .files
        .iter()
        .find(|f| f.path == "untracked.rs")
        .expect("cwd-relative untracked.rs");
    assert_eq!(untracked.status, "??");
    assert_eq!(untracked.added, 3);
    assert!(!untracked.binary);

    let pic = summary
        .files
        .iter()
        .find(|f| f.path == "pic.png")
        .expect("cwd-relative pic.png");
    assert_eq!(pic.status, "??");
    assert!(pic.binary);
    assert_eq!(pic.added, 0);

    assert!(diff.diff.contains("+fn b() {}"));
    assert_eq!(full.line_count, 3);
}

#[tokio::test]
async fn git_status_summary_marks_linguist_generated_paths_respecting_overrides() {
    let unique = format!(
        "redstart-git-linguist-gen-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(dir.join("plates/std/.trn")).expect("mkdir");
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

    std::fs::write(
        dir.join(".gitattributes"),
        "**/.trn/**/*.trn linguist-generated=true\n*.lock linguist-generated\nkeep.lock linguist-generated=false\nvendor/** linguist-vendored=true\n*.snap -diff\n*.custom linguist-language=Rust\n",
    )
    .expect("write .gitattributes");
    std::fs::create_dir_all(dir.join("vendor")).expect("mkdir vendor");
    std::fs::write(dir.join("plates/std/math.trn.v.md"), "# math\n").expect("write spec");
    std::fs::write(dir.join("plates/std/.trn/math.trn"), "(module std/math)\n").expect("write trn");
    std::fs::write(dir.join("Cargo.lock"), "v1\n").expect("write lock");
    std::fs::write(dir.join("keep.lock"), "v1\n").expect("write keep.lock");
    std::fs::write(dir.join("vendor/lib.js"), "console.log(1);\n").expect("write vendor");
    std::fs::write(dir.join("test.custom"), "fn main() {}\n").expect("write custom");
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);

    std::fs::write(dir.join("plates/std/math.trn.v.md"), "# math v2\n").expect("edit spec");
    std::fs::write(
        dir.join("plates/std/.trn/math.trn"),
        "(module std/math (const A 1))\n",
    )
    .expect("edit trn");
    std::fs::write(dir.join("Cargo.lock"), "v2\n").expect("edit lock");
    std::fs::write(dir.join("keep.lock"), "v2\n").expect("edit keep.lock");
    std::fs::write(dir.join("vendor/lib.js"), "console.log(2);\n").expect("edit vendor");
    std::fs::write(dir.join("untracked.snap"), "line1\nline2\n").expect("write untracked snap");

    let summary = git_status_summary(&dir).await;
    let sub_summary = git_status_summary(&dir.join("plates/std")).await;
    let snap_diff = crate::workspace::git_file_diff(&dir, "untracked.snap")
        .await
        .expect("snap diff");
    let custom_file = crate::workspace::read_workspace_file(&dir, "test.custom")
        .await
        .expect("read custom");
    let _ = std::fs::remove_dir_all(&dir);

    assert!(!find_change(&summary.files, "plates/std/math.trn.v.md").generated);
    assert!(find_change(&summary.files, "plates/std/.trn/math.trn").generated);
    assert!(find_change(&summary.files, "Cargo.lock").generated);
    assert!(!find_change(&summary.files, "keep.lock").generated);
    assert!(find_change(&summary.files, "vendor/lib.js").vendored);
    assert!(!find_change(&summary.files, "vendor/lib.js").generated);
    let snap = find_change(&summary.files, "untracked.snap");
    assert!(snap.binary, "expected -diff untracked file to be binary");
    assert_eq!(snap.added, 0);
    assert!(snap_diff.diff.contains("Binary files /dev/null"));
    assert_eq!(
        custom_file.highlight.as_ref().map(|h| h.language.as_str()),
        Some("Rust")
    );

    // Subdirectory cwd resolves paths relative to cwd and still evaluates root .gitattributes.
    assert!(!find_change(&sub_summary.files, "math.trn.v.md").generated);
    assert!(find_change(&sub_summary.files, ".trn/math.trn").generated);
}

fn find_change<'a>(list: &'a [GitFileChange], p: &str) -> &'a GitFileChange {
    list.iter()
        .find(|f| f.path == p)
        .unwrap_or_else(|| panic!("missing {p} in {list:?}"))
}
