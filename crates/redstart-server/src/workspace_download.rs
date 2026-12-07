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

#[cfg(unix)]
const UNIX_SAFE_OPEN_FLAGS: i32 = libc::O_NONBLOCK | libc::O_NOFOLLOW;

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
/// - When `Sec-Fetch-Dest` is present, allows only top-level navigations (`document`) or
///   programmatic fetches (`empty`), blocking subresource and frame embeds (`<img>`, `<iframe>`,
///   `<frame>`, `<fencedframe>`, `<script>`, etc.).
/// - When `Sec-Fetch-Site` is present, unconditionally requires `same-origin` or `none`, blocking
///   cross-site and cross-port `same-site` drive-by downloads regardless of query parameters.
#[must_use]
pub fn is_download_fetch_allowed(headers: &HeaderMap) -> bool {
    for raw in headers.get_all("sec-fetch-dest") {
        let Ok(dest) = raw.to_str() else {
            return false;
        };
        let low = dest.trim().to_ascii_lowercase();
        if !matches!(low.as_str(), "document" | "empty") {
            return false;
        }
    }
    for raw in headers.get_all("sec-fetch-site") {
        let Ok(site) = raw.to_str() else {
            return false;
        };
        let low = site.trim().to_ascii_lowercase();
        if low != "same-origin" && low != "none" {
            return false;
        }
    }
    true
}

fn strip_var_home_alias(p: &Path) -> Option<&Path> {
    p.strip_prefix("/var/home")
        .or_else(|_| p.strip_prefix("/home"))
        .ok()
}

fn lexically_may_be_under_workspace(req: &Path, raw_cwd: &Path, canonical_cwd: &Path) -> bool {
    if req.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    if req.starts_with(canonical_cwd) || req.starts_with(raw_cwd) {
        return true;
    }
    if let Some(req_tail) = strip_var_home_alias(req) {
        if strip_var_home_alias(canonical_cwd).is_some_and(|c| req_tail.starts_with(c)) {
            return true;
        }
        if strip_var_home_alias(raw_cwd).is_some_and(|c| req_tail.starts_with(c)) {
            return true;
        }
    }
    false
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

/// Opens a canonicalized path strictly as a regular file: checks `symlink_metadata` before
/// opening so FIFOs/sockets/devices are rejected early, opens with `O_NONBLOCK | O_NOFOLLOW` on
/// Unix to prevent FIFO hangs and symlink TOCTOU, and re-verifies `is_file()` on the open handle.
pub(crate) async fn open_regular_file_hardened(
    target: &Path,
) -> Result<(tokio::fs::File, std::fs::Metadata), String> {
    let pre_meta = tokio::fs::symlink_metadata(target)
        .await
        .map_err(|_| "file not available in workspace".to_owned())?;
    if !pre_meta.file_type().is_file() {
        return Err("path is not a regular file".to_owned());
    }

    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    open_opts.custom_flags(UNIX_SAFE_OPEN_FLAGS);
    let file = open_opts
        .open(target)
        .await
        .map_err(|_| "failed opening file".to_owned())?;

    let meta = file
        .metadata()
        .await
        .map_err(|_| "failed reading file metadata".to_owned())?;
    if !meta.is_file() {
        return Err("path is not a regular file".to_owned());
    }
    Ok((file, meta))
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

    let (file, meta) = open_regular_file_hardened(&target)
        .await
        .map_err(|msg| (StatusCode::BAD_REQUEST, msg))?;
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
