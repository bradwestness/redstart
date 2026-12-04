use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use tokio::io::{AsyncReadExt, Take};
use tokio::sync::{Semaphore, SemaphorePermit};

/// Maximum file size permitted for streaming host-to-client downloads (512 MiB).
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_DOWNLOADS: usize = 16;

static DOWNLOAD_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_DOWNLOADS);

#[cfg(target_os = "linux")]
const UNIX_SAFE_OPEN_FLAGS: i32 = 0x0000_0800 | 0x0002_0000; // O_NONBLOCK | O_NOFOLLOW
#[cfg(target_os = "macos")]
const UNIX_SAFE_OPEN_FLAGS: i32 = 0x0000_0004 | 0x0000_0100; // O_NONBLOCK | O_NOFOLLOW
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
const UNIX_SAFE_OPEN_FLAGS: i32 = 0;

/// Validated, open workspace file ready to stream as an HTTP attachment.
pub struct OpenedWorkspaceDownload {
    pub file: tokio::fs::File,
    pub size_bytes: u64,
    pub filename: String,
    permit: SemaphorePermit<'static>,
}

/// Sanitizes a download filename for safe use inside a `Content-Disposition` header,
/// preserving the file extension when truncating long names.
#[must_use]
pub fn sanitize_download_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '"' | '\\' | '/' | ':' | ';' | '\r' | '\n' | '\0')
                && c.is_ascii()
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        return "download.bin".to_owned();
    }
    if trimmed.len() <= 160 {
        return trimmed.to_owned();
    }
    if let Some((stem, ext)) = trimmed.rsplit_once('.')
        && !ext.is_empty()
        && ext.len() <= 16
        && !stem.is_empty()
    {
        let max_stem = 160 - ext.len() - 1;
        let short_stem = stem[..max_stem.min(stem.len())].trim_end_matches([' ', '.']);
        if !short_stem.is_empty() {
            return format!("{short_stem}.{ext}");
        }
    }
    trimmed[..160].trim_end_matches([' ', '.']).to_owned()
}

/// Validates browser Fetch Metadata headers on `GET /workspace/download`:
/// - Blocks subresource embeds (`<img>`, `<script>`, `<iframe>`, etc.) to prevent zero-click abuse.
/// - When authenticated purely by session cookie (no explicit Bearer token), blocks cross-port
///   `same-site` and `cross-site` drive-by downloads.
#[must_use]
pub fn is_download_fetch_allowed(headers: &HeaderMap, cookie_only_auth: bool) -> bool {
    if let Some(dest) = headers
        .get("sec-fetch-dest")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        let low = dest.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "image"
                | "script"
                | "style"
                | "audio"
                | "video"
                | "font"
                | "iframe"
                | "object"
                | "embed"
                | "worker"
                | "sharedworker"
                | "serviceworker"
        ) {
            return false;
        }
    }
    if cookie_only_auth
        && let Some(site) = headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
    {
        let low = site.to_ascii_lowercase();
        if low != "same-origin" && low != "none" {
            return false;
        }
    }
    true
}

fn lexically_may_be_under_workspace(req: &Path, raw_cwd: &Path, canonical_cwd: &Path) -> bool {
    if req.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    req.starts_with(canonical_cwd) || req.starts_with(raw_cwd)
}

/// Resolves a requested path (relative to `cwd`, or an absolute path contained inside `cwd`)
/// after canonicalization, rejecting NUL bytes, `..` traversal, and symlink escapes without
/// leaking host file existence outside `cwd`.
///
/// # Errors
/// Returns a sanitized error message if `cwd` or `raw_path` is invalid, missing, or escapes `cwd`.
pub async fn resolve_contained_download_path(
    cwd: &Path,
    raw_path: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("invalid file path".to_owned());
    }
    let canonical_cwd = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|_| "invalid workspace directory".to_owned())?;

    let req = Path::new(trimmed);
    let candidate = if req.is_absolute() {
        if !lexically_may_be_under_workspace(req, cwd, &canonical_cwd) {
            return Err("file not available in workspace".to_owned());
        }
        req.to_path_buf()
    } else {
        for comp in req.components() {
            if matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ) {
                return Err("file not available in workspace".to_owned());
            }
        }
        canonical_cwd.join(req)
    };

    let canonical_target = tokio::fs::canonicalize(&candidate)
        .await
        .map_err(|_| "file not available in workspace".to_owned())?;
    if !canonical_target.starts_with(&canonical_cwd) {
        return Err("file not available in workspace".to_owned());
    }
    Ok(canonical_target)
}

/// Opens a regular file strictly contained within `cwd` for streaming download, enforcing a
/// concurrency semaphore, `O_NONBLOCK | O_NOFOLLOW` on Unix (preventing FIFO blocking and
/// symlink TOCTOU), regular-file metadata checks, and [`MAX_DOWNLOAD_BYTES`].
///
/// # Errors
/// Returns a `(StatusCode, &'static str)` error if saturated, invalid, non-regular, or too large.
pub async fn open_workspace_download(
    cwd: &Path,
    raw_path: &str,
) -> Result<OpenedWorkspaceDownload, (StatusCode, String)> {
    let permit = DOWNLOAD_SEMAPHORE.try_acquire().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many concurrent downloads; retry shortly".to_owned(),
        )
    })?;

    let target = resolve_contained_download_path(cwd, raw_path)
        .await
        .map_err(|msg| (StatusCode::BAD_REQUEST, msg))?;

    // Check symlink metadata BEFORE opening so FIFOs/sockets/devices are rejected early.
    let pre_meta = tokio::fs::symlink_metadata(&target).await.map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "file not available in workspace".to_owned(),
        )
    })?;
    if !pre_meta.file_type().is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            "path is not a regular file".to_owned(),
        ));
    }

    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    if UNIX_SAFE_OPEN_FLAGS != 0 {
        open_opts.custom_flags(UNIX_SAFE_OPEN_FLAGS);
    }
    let file = open_opts
        .open(&target)
        .await
        .map_err(|_| (StatusCode::BAD_REQUEST, "failed opening file".to_owned()))?;

    // Re-verify metadata on the opened file descriptor to close any TOCTOU window.
    let meta = file.metadata().await.map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "failed reading file metadata".to_owned(),
        )
    })?;
    if !meta.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            "path is not a regular file".to_owned(),
        ));
    }
    let size_bytes = meta.len();
    if size_bytes > MAX_DOWNLOAD_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "file exceeds {} MB download limit",
                MAX_DOWNLOAD_BYTES / (1024 * 1024)
            ),
        ));
    }
    let raw_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download.bin");
    Ok(OpenedWorkspaceDownload {
        file,
        size_bytes,
        filename: sanitize_download_filename(raw_name),
        permit,
    })
}

struct DownloadStreamState {
    reader: Take<tokio::fs::File>,
    _permit: SemaphorePermit<'static>,
}

/// Converts an [`OpenedWorkspaceDownload`] into a hardened, length-bounded streaming Axum response.
#[must_use]
pub fn into_download_response(opened: OpenedWorkspaceDownload) -> Response {
    let OpenedWorkspaceDownload {
        file,
        size_bytes,
        filename,
        permit,
    } = opened;

    let bounded_len = size_bytes.min(MAX_DOWNLOAD_BYTES);
    let initial_state = Some(DownloadStreamState {
        reader: file.take(bounded_len),
        _permit: permit,
    });

    let chunk_stream = stream::unfold(initial_state, |maybe_state| async move {
        let mut st = maybe_state?;
        let mut buf = vec![0_u8; STREAM_CHUNK_BYTES];
        match st.reader.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Vec<u8>, std::io::Error>(buf), Some(st)))
            }
            Err(err) => Some((Err(err), None)),
        }
    });

    let disposition = format!("attachment; filename=\"{filename}\"");
    let mut resp = Response::new(Body::from_stream(chunk_stream));
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(val) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, val);
    }
    if let Ok(val) = HeaderValue::from_str(&bounded_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, val);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Builds an HTTP response for `GET /workspace/download`.
pub async fn handle_workspace_download(cwd: &Path, raw_path: &str) -> Response {
    match open_workspace_download(cwd, raw_path).await {
        Ok(opened) => into_download_response(opened),
        Err((status, msg)) => (status, msg).into_response(),
    }
}

#[cfg(test)]
mod tests {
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
    fn fetch_metadata_blocks_subresource_and_same_site_cookie_downloads() {
        let mut img_hdrs = HeaderMap::new();
        img_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("image"));
        assert!(!is_download_fetch_allowed(&img_hdrs, true));

        let mut same_site_hdrs = HeaderMap::new();
        same_site_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        same_site_hdrs.insert("sec-fetch-site", HeaderValue::from_static("same-site"));
        assert!(!is_download_fetch_allowed(&same_site_hdrs, true));
        assert!(is_download_fetch_allowed(&same_site_hdrs, false));

        let mut same_origin_hdrs = HeaderMap::new();
        same_origin_hdrs.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        same_origin_hdrs.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(is_download_fetch_allowed(&same_origin_hdrs, true));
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
}
