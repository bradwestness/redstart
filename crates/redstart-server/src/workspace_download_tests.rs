use std::path::PathBuf;

use super::*;

#[test]
fn sanitizes_download_filenames_and_preserves_extensions() {
    assert_eq!(
        sanitize_download_filename("app-release.aab"),
        "app-release.aab"
    );
    assert_eq!(
        sanitize_download_filename("bad\"\r\nSet-Cookie: x.txt"),
        "badSet-Cookie x.txt"
    );
    assert_eq!(sanitize_download_filename("../../.."), "download.bin");
    assert_eq!(sanitize_download_filename(""), "download.bin");
    let long_name = format!("{}.aab", "a".repeat(200));
    let sanitized = sanitize_download_filename(&long_name);
    assert!(sanitized.len() <= 160);
    assert!(
        Path::new(&sanitized)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("aab"))
    );
}

#[test]
fn fetch_metadata_blocks_subresource_frame_and_non_same_origin_downloads() {
    let mut img_hdrs = HeaderMap::new();
    img_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("image"));
    assert!(!is_download_fetch_allowed(&img_hdrs));

    let mut frame_hdrs = HeaderMap::new();
    frame_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("frame"));
    assert!(!is_download_fetch_allowed(&frame_hdrs));

    let mut fenced_hdrs = HeaderMap::new();
    fenced_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("fencedframe"));
    assert!(!is_download_fetch_allowed(&fenced_hdrs));

    let mut same_site_hdrs = HeaderMap::new();
    same_site_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("document"));
    same_site_hdrs.insert("sec-fetch-site", HeaderValue::from_static("same-site"));
    assert!(!is_download_fetch_allowed(&same_site_hdrs));

    let mut cross_site_hdrs = HeaderMap::new();
    cross_site_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("document"));
    cross_site_hdrs.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    assert!(!is_download_fetch_allowed(&cross_site_hdrs));

    let mut same_origin_hdrs = HeaderMap::new();
    same_origin_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("document"));
    same_origin_hdrs.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    assert!(is_download_fetch_allowed(&same_origin_hdrs));

    let mut direct_nav_hdrs = HeaderMap::new();
    direct_nav_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("empty"));
    direct_nav_hdrs.insert("sec-fetch-site", HeaderValue::from_static("none"));
    assert!(is_download_fetch_allowed(&direct_nav_hdrs));

    // Native clients omit Fetch Metadata headers entirely.
    assert!(is_download_fetch_allowed(&HeaderMap::new()));
}

#[tokio::test]
async fn streams_contained_file_and_rejects_escape_and_non_regular() {
    let dir = std::env::temp_dir().join(format!(
        "redstart-dl-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let nested = dir.join("build/out");
    tokio::fs::create_dir_all(&nested).await.expect("mkdir");
    let artifact = nested.join("app-release.aab");
    let payload = b"PK\x03\x04demo-android-bundle-bytes";
    tokio::fs::write(&artifact, payload)
        .await
        .expect("write artifact");

    // Relative path works.
    let opened_rel = open_workspace_download(&dir, "build/out/app-release.aab")
        .await
        .expect("relative download");
    assert_eq!(opened_rel.filename, "app-release.aab");
    assert_eq!(opened_rel.size_bytes, payload.len() as u64);

    // Contained absolute path works too (e.g. file:// links).
    let abs_str = artifact.to_string_lossy().into_owned();
    let opened_abs = open_workspace_download(&dir, &abs_str)
        .await
        .expect("absolute contained download");
    assert_eq!(opened_abs.filename, "app-release.aab");
    drop(opened_abs);

    // HEAD response succeeds with Content-Length and empty body.
    let head_resp = handle_workspace_download_ex(&dir, "build/out/app-release.aab", true).await;
    assert_eq!(head_resp.status(), StatusCode::OK);
    assert_eq!(
        head_resp
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some(payload.len().to_string().as_str())
    );

    // Escape attempts return uniform sanitized error without existence oracle.
    let err_existing = open_workspace_download(&dir, "/etc/passwd")
        .await
        .err()
        .expect("reject /etc/passwd");
    let err_missing = open_workspace_download(&dir, "/etc/does-not-exist-redstart")
        .await
        .err()
        .expect("reject missing outside");
    assert_eq!(err_existing, err_missing);
    assert!(
        open_workspace_download(&dir, "../etc/passwd")
            .await
            .is_err()
    );

    // HEAD error includes sanitized error header.
    let head_err = handle_workspace_download_ex(&dir, "../etc/passwd", true).await;
    assert_eq!(head_err.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        head_err
            .headers()
            .get("x-redstart-error")
            .and_then(|v| v.to_str().ok()),
        Some("file not available in workspace")
    );

    // Directories are rejected.
    assert!(open_workspace_download(&dir, "build/out").await.is_err());

    // Response headers are hardened.
    let resp = into_download_response(opened_rel);
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        Some("attachment; filename=\"app-release.aab\"")
    );
    assert_eq!(
        resp.headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[tokio::test]
async fn allows_agent_artifact_roots_while_blocking_system_logs_and_symlink_escapes() {
    let base = std::env::temp_dir().join(format!(
        "redstart-artifact-dl-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let workspace = base.join("repo");
    let brain = base.join("fake-home/.gemini/antigravity-cli/brain");
    let conv_scratch = brain.join("conv-123/scratch");
    let sys_logs = brain.join("conv-123/.system_generated/logs");
    let outside = base.join("fake-home/.ssh");
    tokio::fs::create_dir_all(&workspace).await.unwrap();
    tokio::fs::create_dir_all(&conv_scratch).await.unwrap();
    tokio::fs::create_dir_all(&sys_logs).await.unwrap();
    tokio::fs::create_dir_all(&outside).await.unwrap();

    let plan = brain.join("conv-123/plan.md");
    let svg = conv_scratch.join("star.svg");
    let transcript = sys_logs.join("transcript.jsonl");
    let secret = outside.join("id_ed25519");
    tokio::fs::write(&plan, "# Plan\n").await.unwrap();
    tokio::fs::write(&svg, "<svg/>").await.unwrap();
    tokio::fs::write(&transcript, "{}\n").await.unwrap();
    tokio::fs::write(&secret, "PRIVATE KEY").await.unwrap();

    let roots = vec![brain.clone()];

    // Artifact and scratch files under allowed agent artifact root succeed even when outside cwd.
    let resolved_plan =
        resolve_contained_download_path_with_roots(&workspace, &plan.to_string_lossy(), &roots)
            .await
            .expect("plan.md under brain root should resolve");
    assert_eq!(resolved_plan, tokio::fs::canonicalize(&plan).await.unwrap());

    let resolved_svg =
        resolve_contained_download_path_with_roots(&workspace, &svg.to_string_lossy(), &roots)
            .await
            .expect("scratch/star.svg under brain root should resolve");
    assert_eq!(resolved_svg, tokio::fs::canonicalize(&svg).await.unwrap());

    // Internal .system_generated logs inside brain/ remain blocked (case-insensitively).
    assert!(
        resolve_contained_download_path_with_roots(
            &workspace,
            &transcript.to_string_lossy(),
            &roots
        )
        .await
        .is_err()
    );
    let mixed_case_logs = brain.join("conv-123/.System_Generated/logs");
    tokio::fs::create_dir_all(&mixed_case_logs).await.unwrap();
    let mixed_transcript = mixed_case_logs.join("transcript.jsonl");
    tokio::fs::write(&mixed_transcript, "{}\n").await.unwrap();
    assert!(
        resolve_contained_download_path_with_roots(
            &workspace,
            &mixed_transcript.to_string_lossy(),
            &roots
        )
        .await
        .is_err()
    );
    assert!(is_blocked_artifact_subpath(Path::new(
        "conv-123/.SYSTEM_GENERATED/logs/transcript.jsonl"
    )));
    assert!(is_blocked_artifact_subpath(Path::new(
        "conv-123/.System_Generated/file.txt"
    )));
    assert!(!is_blocked_artifact_subpath(Path::new(
        "conv-123/scratch/plan.md"
    )));

    // Sibling secrets outside artifact root remain blocked.
    assert!(
        resolve_contained_download_path_with_roots(&workspace, &secret.to_string_lossy(), &roots)
            .await
            .is_err()
    );

    // Parent-dir traversal out of artifact root is blocked.
    let traversal = format!("{}/../../.ssh/id_ed25519", brain.to_string_lossy());
    assert!(
        resolve_contained_download_path_with_roots(&workspace, &traversal, &roots)
            .await
            .is_err()
    );

    // Symlink inside artifact root escaping to ~/.ssh is blocked after canonicalization.
    #[cfg(unix)]
    {
        let escape_link = conv_scratch.join("evil.txt");
        std::os::unix::fs::symlink(&secret, &escape_link).unwrap();
        assert!(
            resolve_contained_download_path_with_roots(
                &workspace,
                &escape_link.to_string_lossy(),
                &roots
            )
            .await
            .is_err()
        );
    }

    let _ = tokio::fs::remove_dir_all(&base).await;
}

#[test]
fn windows_path_normalization_and_prefix_matching_handle_verbatim_case_and_file_uris() {
    // Verbatim prefix stripping (disk + UNC), preserving device paths and UTF-8 safety.
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\C:\Users\Brad\repo"),
        r"C:\Users\Brad\repo"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\UNC\fileserver\share\repo"),
        r"\\fileserver\share\repo"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\unc\fileserver\share\repo"),
        r"\\fileserver\share\repo"
    );
    assert_eq!(strip_windows_verbatim_prefix(r"\\.\COM1"), r"\\.\COM1");
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\éa\test"),
        r"\\?\éa\test"
    );
    assert_eq!(
        strip_windows_verbatim_prefix("/var/home/brad/repo"),
        "/var/home/brad/repo"
    );

    // file:///C:/... URI path normalization.
    assert_eq!(
        normalize_windows_file_uri_path("/C:/Users/Brad/repo/main.rs"),
        "C:/Users/Brad/repo/main.rs"
    );
    assert_eq!(
        normalize_windows_file_uri_path("/c:\\Users\\Brad\\repo\\main.rs"),
        "c:\\Users\\Brad\\repo\\main.rs"
    );
    assert_eq!(
        normalize_windows_file_uri_path("/C:relative.txt"),
        "/C:relative.txt"
    );
    assert_eq!(
        normalize_windows_file_uri_path("/home/brad/repo/main.rs"),
        "/home/brad/repo/main.rs"
    );

    // Verbatim disk canonical root matches case-insensitive forward/backslash requests.
    assert_eq!(
        windows_strip_prefix_str(r"c:/users/brad/repo/src/Main.rs", r"\\?\C:\Users\Brad\repo"),
        Some(PathBuf::from("src").join("Main.rs"))
    );
    assert_eq!(
        windows_strip_prefix_str(
            r"c:\users\brad\.gemini\antigravity-cli\brain\conv\plan.md",
            r"\\?\C:\Users\Brad\.gemini\antigravity-cli\brain"
        ),
        Some(PathBuf::from("conv").join("plan.md"))
    );

    // UNC verbatim canonical root matches regular UNC request case-insensitively.
    assert_eq!(
        windows_strip_prefix_str(
            r"\\FILESERVER\Share\Repo\sub\doc.md",
            r"\\?\UNC\fileserver\share\repo"
        ),
        Some(PathBuf::from("sub").join("doc.md"))
    );

    // Prefix boundaries, drive mismatches, traversals, and device namespaces are rejected.
    assert_eq!(
        windows_strip_prefix_str(
            r"C:\Users\Brad\repo-evil\secret.txt",
            r"\\?\C:\Users\Brad\repo"
        ),
        None
    );
    assert_eq!(
        windows_strip_prefix_str(r"D:\Users\Brad\repo\a.txt", r"\\?\C:\Users\Brad\repo"),
        None
    );
    assert_eq!(
        windows_strip_prefix_str(
            r"C:\Users\Brad\repo\..\.ssh\id_ed25519",
            r"\\?\C:\Users\Brad\repo"
        ),
        None
    );
    assert_eq!(
        windows_strip_prefix_str(r"\\.\C:\Users\Brad\repo\a.txt", r"\\?\C:\Users\Brad\repo"),
        None
    );
    assert_eq!(
        windows_strip_prefix_str("//?/C:/Users/Brad/repo/a.txt", r"\\?\C:\Users\Brad\repo"),
        None
    );
}
