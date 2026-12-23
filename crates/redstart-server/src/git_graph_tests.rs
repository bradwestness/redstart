use super::*;

fn mk(hash: &str, parents: &[&str], refs: &[&str]) -> RawCommit {
    RawCommit {
        hash: hash.to_owned(),
        parents: parents.iter().map(|s| (*s).to_owned()).collect(),
        author: "Alex".to_owned(),
        timestamp: 1_700_000_000,
        subject: format!("Commit {hash}"),
        refs: refs.iter().map(|s| (*s).to_owned()).collect(),
    }
}

#[test]
fn parses_git_log_records_with_refs_and_multiple_parents() {
    let sample = "aaaa1111\x1fbbbb2222 cccc3333\x1fBrad\x1f1700000100\x1fMerge branch feat\x1fHEAD -> main, tag: v1.0\n";
    let parsed = parse_git_log_output(sample);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].hash, "aaaa1111");
    assert_eq!(parsed[0].parents, vec!["bbbb2222", "cccc3333"]);
    assert_eq!(parsed[0].refs, vec!["HEAD -> main", "tag: v1.0"]);
}

#[test]
fn lays_out_complex_octopus_merge_and_parallel_branches_without_collisions() {
    let raw = vec![
        mk("M", &["A", "B", "C"], &["HEAD -> main"]),
        mk("A", &["base"], &["feat-a"]),
        mk("B", &["base"], &["feat-b"]),
        mk("C", &["root2"], &["feat-c"]),
        mk("base", &["root1"], &[]),
        mk("root1", &[], &[]),
        mk("root2", &[], &[]),
    ];

    let (max_lanes, commits) = compute_commit_graph(raw);
    assert!(
        max_lanes >= 3,
        "expected at least 3 lanes for octopus merge, got {max_lanes}"
    );
    assert_eq!(commits.len(), 7);

    let m = &commits[0];
    assert_eq!(m.col, 0);
    assert_eq!(m.out_edges.len(), 3);
    assert_eq!(m.out_edges[0].to_col, 0);
    assert_eq!(m.out_edges[1].to_col, 1);
    assert_eq!(m.out_edges[2].to_col, 2);

    let b = &commits[2];
    assert_eq!(b.out_edges.len(), 1);
    assert_eq!(b.out_edges[0].to_col, 0);

    assert_eq!(commits[5].out_edges.len(), 0);
    assert_eq!(commits[6].out_edges.len(), 0);
}

#[test]
fn parses_commit_metadata_and_numstats() {
    let meta_raw = "430be5bd268c16d5\x1faaaa1111 bbbb2222\x1fAlex Dev\x1falex@example.com\x1f1796248716\x1fLink to SDK\x1fBody line 1\nBody line 2\n";
    let meta = parse_commit_metadata(meta_raw, "fallback");
    assert_eq!(meta.hash, "430be5bd268c16d5");
    assert_eq!(meta.parents, vec!["aaaa1111", "bbbb2222"]);
    assert_eq!(meta.author, "Alex Dev");
    assert_eq!(meta.author_email, "alex@example.com");
    assert_eq!(meta.timestamp, 1_796_248_716);
    assert_eq!(meta.subject, "Link to SDK");
    assert_eq!(meta.body, "Body line 1\nBody line 2");

    let numstat =
        b"12\t3\tdocs/plugin-authoring.md\x00-\t-\tassets/logo.png\x004\t1\t\x00src/old.rs\x00src/new.rs\x00";
    let name_status =
        b"M\0docs/plugin-authoring.md\0A\0assets/logo.png\0R095\0src/old.rs\0src/new.rs\0";
    let stats = build_commit_file_stats(numstat, name_status);
    assert_eq!(stats.len(), 3);
    assert_eq!(
        stats[0],
        CommitFileStat {
            path: "docs/plugin-authoring.md".to_owned(),
            added: 12,
            removed: 3,
            binary: false,
            status: Some("M".to_owned()),
            old_path: None,
        }
    );
    assert_eq!(
        stats[1],
        CommitFileStat {
            path: "assets/logo.png".to_owned(),
            added: 0,
            removed: 0,
            binary: true,
            status: Some("A".to_owned()),
            old_path: None,
        }
    );
    assert_eq!(
        stats[2],
        CommitFileStat {
            path: "src/new.rs".to_owned(),
            added: 4,
            removed: 1,
            binary: false,
            status: Some("R".to_owned()),
            old_path: Some("src/old.rs".to_owned()),
        }
    );
}

#[test]
fn trims_truncated_nul_records_and_caps_commit_file_stats() {
    use std::fmt::Write as _;

    // Partial trailing NUL records (simulating bounded stdout truncation) must be dropped cleanly.
    let truncated_numstat = b"3\t1\tsrc/ok.rs\x009\t2\tsrc/cut_off_pa";
    let truncated_ns = b"M\x00src/ok.rs\x00A\x00src/cut_off";
    let stats = build_commit_file_stats(
        trim_incomplete_nul_record(truncated_numstat),
        trim_incomplete_nul_record(truncated_ns),
    );
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].path, "src/ok.rs");
    assert_eq!(stats[0].status.as_deref(), Some("M"));

    // Large commits must be capped at MAX_COMMIT_STAT_FILES.
    let mut big_numstat = String::new();
    for i in 0..(MAX_COMMIT_STAT_FILES + 250) {
        let _ = write!(big_numstat, "1\t0\tf_{i:05}.rs\0");
    }
    let capped = build_commit_file_stats(big_numstat.as_bytes(), &[]);
    assert_eq!(capped.len(), MAX_COMMIT_STAT_FILES);
}

#[tokio::test]
async fn git_commit_diff_emits_unquoted_non_ascii_paths_matching_file_stats() {
    let unique = format!(
        "redstart-git-commit-utf8-test-{}-{}",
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
    // Explicitly enable default git path quoting to verify `-c core.quotePath=false` overrides it.
    run(&["config", "core.quotePath", "true"]);
    std::fs::write(dir.join("docs/caf\u{00e9}.md"), "hello\n").expect("write utf8 file");
    run(&["add", "docs/caf\u{00e9}.md"]);
    run(&["commit", "-m", "Add cafe doc"]);

    let sha_out = std::process::Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("rev-parse");
    let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_owned();

    let detail = git_commit_diff(&dir, &sha, None)
        .await
        .expect("git_commit_diff should succeed");
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].path, "docs/caf\u{00e9}.md");
    assert_eq!(detail.files[0].status.as_deref(), Some("A"));
    assert!(
        detail
            .diff
            .contains("diff --git a/docs/caf\u{00e9}.md b/docs/caf\u{00e9}.md"),
        "expected unquoted UTF-8 diff boundary, got:\n{}",
        detail.diff
    );
}

#[tokio::test]
async fn git_commit_diff_and_file_diff_override_user_diff_config_and_preserve_ab_prefixes() {
    let unique = format!(
        "redstart-git-diff-cfg-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(dir.join("docs/part b")).expect("mkdir");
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
    // Enable user diff configs that would break a/... b/... boundary parsing if not overridden.
    run(&["config", "diff.noprefix", "true"]);
    run(&["config", "diff.mnemonicPrefix", "true"]);
    run(&["config", "diff.external", "/bin/false"]);
    run(&["config", "color.diff", "always"]);

    let rel = "docs/part b/spec.md";
    std::fs::write(dir.join(rel), "line1\n").expect("write spec");
    run(&["add", rel]);
    run(&["commit", "-m", "Add part b spec"]);

    let sha_out = std::process::Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("rev-parse");
    let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_owned();

    // Modify working tree file for git_file_diff check.
    std::fs::write(dir.join(rel), "line1\nline2\n").expect("modify spec");

    let commit_detail = git_commit_diff(&dir, &sha, None)
        .await
        .expect("git_commit_diff should override diff.external/noprefix/mnemonicPrefix");
    let file_diff = crate::workspace::git_file_diff(&dir, rel)
        .await
        .expect("git_file_diff should override diff.external/noprefix/mnemonicPrefix");
    let _ = std::fs::remove_dir_all(&dir);

    let expected_hdr = "diff --git a/docs/part b/spec.md b/docs/part b/spec.md";
    assert_eq!(commit_detail.files.len(), 1);
    assert_eq!(commit_detail.files[0].path, rel);
    assert!(
        commit_detail.diff.contains(expected_hdr),
        "commit diff missing canonical a/ b/ boundary:\n{}",
        commit_detail.diff
    );
    assert!(
        !commit_detail.diff.contains('\x1b'),
        "commit diff must not include ANSI escape sequences"
    );
    assert!(
        file_diff.diff.contains(expected_hdr),
        "working tree diff missing canonical a/ b/ boundary:\n{}",
        file_diff.diff
    );
    assert!(
        !file_diff.diff.contains('\x1b'),
        "working tree diff must not include ANSI escape sequences"
    );
}

#[tokio::test]
async fn git_history_graph_excludes_redstart_checkpoints_by_default_and_includes_on_opt_in() {
    let unique = format!(
        "redstart-git-history-cp-test-{}-{}",
        std::process::id(),
        crate::host_identity::generate_host_id()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "test@example.com"]);
    std::fs::write(dir.join("README.md"), "hello\n").expect("write");
    run(&["add", "README.md"]);
    run(&["commit", "-m", "Real branch commit"]);

    let tree = run(&["write-tree"]);
    let head = run(&["rev-parse", "HEAD"]);
    let cp_sha = run(&[
        "commit-tree",
        &tree,
        "-p",
        &head,
        "-m",
        "redstart checkpoint run-1 pre-turn",
    ]);
    run(&["update-ref", "refs/redstart/checkpoints/run-1/0", &cp_sha]);

    let default_hist = git_history_graph(&dir, None, Some(20), false).await;
    let with_cp_hist = git_history_graph(&dir, None, Some(20), true).await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(default_hist.is_repo);
    assert!(!default_hist.include_checkpoints);
    assert_eq!(default_hist.commits.len(), 1);
    assert_eq!(default_hist.commits[0].subject, "Real branch commit");

    assert!(with_cp_hist.is_repo);
    assert!(with_cp_hist.include_checkpoints);
    assert_eq!(with_cp_hist.commits.len(), 2);
    assert!(
        with_cp_hist
            .commits
            .iter()
            .any(|c| c.subject.contains("redstart checkpoint"))
    );
}
