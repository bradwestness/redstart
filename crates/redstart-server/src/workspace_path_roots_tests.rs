use std::path::{Path, PathBuf};

use clap::Parser;
use tokio::process::Command;

use super::*;
use crate::config::ServerConfig;
use crate::workspace_paths::resolve_contained_download_path_full;

fn unique_temp_dir(label: &str) -> PathBuf {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!(
        "redstart-path-roots-{label}-{}-{ts}",
        std::process::id()
    ))
}

#[tokio::test]
async fn sibling_project_container_allows_non_git_sibling_and_worktrees() {
    let base = unique_temp_dir("sibling-container");
    let fake_home = base.join("fake-home");
    let repos = fake_home.join("source/repos");
    let cwd = repos.join("stratadb");
    let videos = repos.join("stratadb-videos");
    let worktree_dir = repos.join(".worktrees/feat-x");
    let hidden_secret_dir = repos.join(".hidden-secrets");

    for dir in [&cwd, &videos, &worktree_dir, &hidden_secret_dir] {
        tokio::fs::create_dir_all(dir).await.unwrap();
    }

    let demo_mp4 = videos.join("demo.mp4");
    let script_py = videos.join("render.py");
    let wt_rs = worktree_dir.join("lib.rs");
    let hidden_key = hidden_secret_dir.join("secret.txt");

    tokio::fs::write(&demo_mp4, b"mp4-bytes").await.unwrap();
    tokio::fs::write(&script_py, b"print('hi')\n")
        .await
        .unwrap();
    tokio::fs::write(&wt_rs, b"pub fn ok() {}\n").await.unwrap();
    tokio::fs::write(&hidden_key, b"secret").await.unwrap();

    // 1. Absolute path to non-git sibling folder succeeds.
    let resolved_abs = resolve_contained_download_path_full(
        &cwd,
        &demo_mp4.to_string_lossy(),
        Some(&fake_home),
        &[],
        &[],
        Some(&[]),
    )
    .await
    .expect("sibling demo.mp4 should resolve");
    assert_eq!(
        resolved_abs,
        tokio::fs::canonicalize(&demo_mp4).await.unwrap()
    );

    // 2. Leading ~/ path into sibling folder succeeds.
    let resolved_tilde = resolve_contained_download_path_full(
        &cwd,
        "~/source/repos/stratadb-videos/render.py",
        Some(&fake_home),
        &[],
        &[],
        Some(&[]),
    )
    .await
    .expect("tilde sibling render.py should resolve");
    assert_eq!(
        resolved_tilde,
        tokio::fs::canonicalize(&script_py).await.unwrap()
    );

    // 3. Relative ../sibling path into safe sibling container succeeds.
    let resolved_rel = resolve_contained_download_path_full(
        &cwd,
        "../stratadb-videos/demo.mp4",
        Some(&fake_home),
        &[],
        &[],
        Some(&[]),
    )
    .await
    .expect("relative ../stratadb-videos/demo.mp4 should resolve");
    assert_eq!(
        resolved_rel,
        tokio::fs::canonicalize(&demo_mp4).await.unwrap()
    );

    // 4. Recognized hidden worktree container (.worktrees) succeeds.
    let resolved_wt = resolve_contained_download_path_full(
        &cwd,
        &wt_rs.to_string_lossy(),
        Some(&fake_home),
        &[],
        &[],
        Some(&[]),
    )
    .await
    .expect("sibling .worktrees/feat-x/lib.rs should resolve");
    assert_eq!(resolved_wt, tokio::fs::canonicalize(&wt_rs).await.unwrap());

    // 5. Arbitrary hidden sibling dir (.hidden-secrets) is blocked.
    assert!(
        resolve_contained_download_path_full(
            &cwd,
            &hidden_key.to_string_lossy(),
            Some(&fake_home),
            &[],
            &[],
            Some(&[]),
        )
        .await
        .is_err()
    );

    let _ = tokio::fs::remove_dir_all(&base).await;
}

#[tokio::test]
async fn sensitive_paths_and_symlinks_stay_blocked_outside_cwd() {
    let base = unique_temp_dir("sensitive-blocks");
    let fake_home = base.join("fake-home");
    let repos = fake_home.join("source/repos");
    let cwd = repos.join("stratadb");
    let videos = repos.join("stratadb-videos");
    let ssh_dir = fake_home.join(".ssh");
    let redstart_data = fake_home.join(".local/share/redstart");

    for dir in [&cwd, &videos, &ssh_dir, &redstart_data] {
        tokio::fs::create_dir_all(dir).await.unwrap();
    }

    let ssh_key = ssh_dir.join("id_ed25519");
    let rs_db = redstart_data.join("redstart.db");
    tokio::fs::write(&ssh_key, b"PRIVATE KEY").await.unwrap();
    tokio::fs::write(&rs_db, b"sqlite").await.unwrap();

    for blocked in [
        ssh_key.to_string_lossy().into_owned(),
        rs_db.to_string_lossy().into_owned(),
        "../../../.ssh/id_ed25519".to_owned(),
        "~/.ssh/id_ed25519".to_owned(),
    ] {
        assert!(
            resolve_contained_download_path_full(
                &cwd,
                &blocked,
                Some(&fake_home),
                &[],
                &[],
                Some(&[]),
            )
            .await
            .is_err(),
            "expected blocked path: {blocked}"
        );
    }

    // Even if a user configures an overly broad --allow-read-root pointing to $HOME,
    // sensitive credential stores (.ssh, .local/share/redstart) remain blocked.
    for blocked in [&ssh_key, &rs_db] {
        assert!(
            resolve_contained_download_path_full(
                &cwd,
                &blocked.to_string_lossy(),
                Some(&fake_home),
                &[],
                std::slice::from_ref(&fake_home),
                Some(&[]),
            )
            .await
            .is_err(),
            "sensitive path must stay blocked even under broad allow-read-root: {}",
            blocked.display()
        );
    }

    // Symlink inside sibling folder escaping to ~/.ssh is blocked after canonicalization.
    #[cfg(unix)]
    {
        let evil_link = videos.join("escape.txt");
        std::os::unix::fs::symlink(&ssh_key, &evil_link).unwrap();
        assert!(
            resolve_contained_download_path_full(
                &cwd,
                &evil_link.to_string_lossy(),
                Some(&fake_home),
                &[],
                &[],
                Some(&[]),
            )
            .await
            .is_err()
        );
    }

    let _ = tokio::fs::remove_dir_all(&base).await;
}

#[tokio::test]
async fn shallow_home_personal_and_system_parents_are_not_expanded_as_sibling_containers() {
    let base = unique_temp_dir("shallow-guards");
    let fake_home = base.join("home");
    let direct_repo = fake_home.join("my-repo");
    let direct_sibling = fake_home.join("private-notes");
    let docs_repo = fake_home.join("Documents/my-repo");
    let docs_sibling = fake_home.join("Documents/taxes");
    let docs_nested_repo = fake_home.join("Documents/Projects/app-a");
    let docs_nested_sibling = fake_home.join("Documents/Projects/app-b");
    let library_repo = fake_home.join("Library/Projects/app-a");
    let library_sibling = fake_home.join("Library/Projects/app-b");
    let outside_home_repo = base.join("outside/repo-a");
    let outside_home_sibling = base.join("outside/repo-b");

    for dir in [
        &direct_repo,
        &direct_sibling,
        &docs_repo,
        &docs_sibling,
        &docs_nested_repo,
        &docs_nested_sibling,
        &library_repo,
        &library_sibling,
        &outside_home_repo,
        &outside_home_sibling,
    ] {
        tokio::fs::create_dir_all(dir).await.unwrap();
    }

    let canon_home = tokio::fs::canonicalize(&fake_home).await.unwrap();
    assert!(
        safe_sibling_container_root(
            &tokio::fs::canonicalize(&direct_repo).await.unwrap(),
            Some(&canon_home),
        )
        .is_none(),
        "$HOME itself must not expand to siblings"
    );
    assert!(
        safe_sibling_container_root(
            &tokio::fs::canonicalize(&docs_repo).await.unwrap(),
            Some(&canon_home),
        )
        .is_none(),
        "depth-1 ~/Documents must not expand to siblings"
    );
    assert!(
        safe_sibling_container_root(
            &tokio::fs::canonicalize(&docs_nested_repo).await.unwrap(),
            Some(&canon_home),
        )
        .is_some(),
        "depth-2 ~/Documents/Projects is a valid sibling project container"
    );
    assert!(
        safe_sibling_container_root(
            &tokio::fs::canonicalize(&library_repo).await.unwrap(),
            Some(&canon_home),
        )
        .is_none(),
        "~/Library must never expand at any depth"
    );
    assert!(
        safe_sibling_container_root(
            &tokio::fs::canonicalize(&outside_home_repo).await.unwrap(),
            Some(&canon_home),
        )
        .is_none(),
        "directories outside $HOME must not auto-expand"
    );

    // Explicitly verify extra_roots still unlocks directories outside $HOME (e.g. known session CWD / --allow-read-root).
    let sibling_file = outside_home_sibling.join("README.md");
    tokio::fs::write(&sibling_file, "# Sibling\n")
        .await
        .unwrap();
    assert!(
        resolve_contained_download_path_full(
            &outside_home_repo,
            &sibling_file.to_string_lossy(),
            Some(&fake_home),
            &[],
            &[],
            Some(&[]),
        )
        .await
        .is_err()
    );
    let allowed = resolve_contained_download_path_full(
        &outside_home_repo,
        &sibling_file.to_string_lossy(),
        Some(&fake_home),
        &[],
        std::slice::from_ref(&outside_home_sibling),
        Some(&[]),
    )
    .await
    .expect("explicit extra root should allow sibling file outside $HOME");
    assert_eq!(
        allowed,
        tokio::fs::canonicalize(&sibling_file).await.unwrap()
    );

    let _ = tokio::fs::remove_dir_all(&base).await;
}

#[tokio::test]
async fn linked_git_worktree_allows_bidirectional_reads_even_outside_home() {
    let base = unique_temp_dir("git-worktree");
    let main_repo = base.join("main-repo");
    let linked_wt = base.join("elsewhere/wt-feature");
    tokio::fs::create_dir_all(&main_repo).await.unwrap();
    tokio::fs::create_dir_all(linked_wt.parent().unwrap())
        .await
        .unwrap();

    let run_git = |cwd: &Path, args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(cwd).args(args);
        cmd
    };

    assert!(
        run_git(&main_repo, &["init", "-b", "main"])
            .status()
            .await
            .unwrap()
            .success()
    );
    assert!(
        run_git(&main_repo, &["config", "user.email", "test@example.com"])
            .status()
            .await
            .unwrap()
            .success()
    );
    assert!(
        run_git(&main_repo, &["config", "user.name", "Redstart Test"])
            .status()
            .await
            .unwrap()
            .success()
    );
    let main_file = main_repo.join("README.md");
    tokio::fs::write(&main_file, "main\n").await.unwrap();
    assert!(
        run_git(&main_repo, &["add", "README.md"])
            .status()
            .await
            .unwrap()
            .success()
    );
    assert!(
        run_git(&main_repo, &["commit", "-m", "init"])
            .status()
            .await
            .unwrap()
            .success()
    );
    assert!(
        run_git(
            &main_repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat/demo",
                &linked_wt.to_string_lossy(),
            ],
        )
        .status()
        .await
        .unwrap()
        .success()
    );

    let wt_file = linked_wt.join("feature.rs");
    tokio::fs::write(&wt_file, "pub fn demo() {}\n")
        .await
        .unwrap();

    // From main repo -> read file in linked worktree (located in unrelated sibling tree outside $HOME).
    let resolved_wt = resolve_contained_download_path_full(
        &main_repo,
        &wt_file.to_string_lossy(),
        None,
        &[],
        &[],
        None,
    )
    .await
    .expect("main repo should resolve linked worktree file");
    assert_eq!(
        resolved_wt,
        tokio::fs::canonicalize(&wt_file).await.unwrap()
    );

    // From linked worktree -> read file in main repo.
    let resolved_main = resolve_contained_download_path_full(
        &linked_wt,
        &main_file.to_string_lossy(),
        None,
        &[],
        &[],
        None,
    )
    .await
    .expect("linked worktree should resolve main repo file");
    assert_eq!(
        resolved_main,
        tokio::fs::canonicalize(&main_file).await.unwrap()
    );

    let _ = tokio::fs::remove_dir_all(&base).await;
}

#[test]
fn parses_cli_and_env_allow_read_roots_with_tilde_expansion() {
    let fake_home = PathBuf::from("/fake/home");
    let joined = std::env::join_paths(["~/Videos", "/opt/shared"]).unwrap();
    let parsed = parse_read_roots_env(&joined.to_string_lossy(), Some(&fake_home));
    assert_eq!(
        parsed,
        vec![
            PathBuf::from("/fake/home/Videos"),
            PathBuf::from("/opt/shared")
        ]
    );

    let cfg = ServerConfig::try_parse_from([
        "redstart-server",
        "--allow-read-root",
        "/tmp/demos",
        "--allow-read-root",
        "/var/media",
    ])
    .expect("parse repeatable --allow-read-root");
    assert_eq!(
        cfg.allow_read_roots,
        vec![PathBuf::from("/tmp/demos"), PathBuf::from("/var/media")]
    );

    assert!(!is_safe_known_session_root(
        Path::new("/"),
        Some(&fake_home)
    ));
    assert!(!is_safe_known_session_root(&fake_home, Some(&fake_home)));
    assert!(!is_safe_known_session_root(
        &fake_home.join(".ssh"),
        Some(&fake_home)
    ));
    assert!(is_safe_known_session_root(
        &fake_home.join("source/repos/redstart"),
        Some(&fake_home)
    ));
}
