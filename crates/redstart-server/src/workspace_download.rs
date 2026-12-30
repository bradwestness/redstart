use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use tokio::io::{AsyncReadExt, Take};
use tokio::sync::{Semaphore, SemaphorePermit};

#[cfg(test)]
use crate::workspace_paths::{
    is_blocked_artifact_subpath, normalize_windows_file_uri_path,
    resolve_contained_download_path_with_roots, windows_strip_prefix_str,
};
pub(crate) use crate::workspace_paths::{path_strip_prefix_compat, strip_windows_verbatim_prefix};
pub use crate::workspace_paths::{
    resolve_contained_download_path, resolve_contained_download_path_with_extra_roots,
    set_configured_read_roots,
};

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

/// Validates browser Fetch Metadata headers on `GET`/`HEAD /workspace/download`:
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

/// Opens a regular file strictly contained within `cwd` (or allowlisted agent artifact roots)
/// for streaming download, enforcing a concurrency semaphore, `O_NONBLOCK | O_NOFOLLOW` on Unix,
/// regular-file metadata checks, and [`MAX_DOWNLOAD_BYTES`].
///
/// # Errors
/// Returns a `(StatusCode, String)` error if saturated, invalid, non-regular, or too large.
pub async fn open_workspace_download(
    cwd: &Path,
    raw_path: &str,
) -> Result<OpenedWorkspaceDownload, (StatusCode, String)> {
    open_workspace_download_with_roots(cwd, raw_path, &[]).await
}

/// Same as [`open_workspace_download`], additionally permitting files inside `extra_roots`.
///
/// # Errors
/// Returns a `(StatusCode, String)` error if saturated, invalid, non-regular, or too large.
pub async fn open_workspace_download_with_roots(
    cwd: &Path,
    raw_path: &str,
    extra_roots: &[PathBuf],
) -> Result<OpenedWorkspaceDownload, (StatusCode, String)> {
    let permit = DOWNLOAD_SEMAPHORE.try_acquire().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many concurrent downloads; retry shortly".to_owned(),
        )
    })?;

    let target = resolve_contained_download_path_with_extra_roots(cwd, raw_path, extra_roots)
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
    into_download_response_ex(opened, false)
}

/// Converts an [`OpenedWorkspaceDownload`] into a hardened `GET` or `HEAD` Axum response.
#[must_use]
pub fn into_download_response_ex(opened: OpenedWorkspaceDownload, head_only: bool) -> Response {
    let OpenedWorkspaceDownload {
        file,
        size_bytes,
        filename,
        permit,
    } = opened;

    let bounded_len = size_bytes.min(MAX_DOWNLOAD_BYTES);
    let body = if head_only {
        drop(file);
        drop(permit);
        Body::empty()
    } else {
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
        Body::from_stream(chunk_stream)
    };

    let disposition = format!("attachment; filename=\"{filename}\"");
    let mut resp = Response::new(body);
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
    handle_workspace_download_ex(cwd, raw_path, false).await
}

/// Builds an HTTP response for `GET` or `HEAD /workspace/download`.
pub async fn handle_workspace_download_ex(cwd: &Path, raw_path: &str, head_only: bool) -> Response {
    handle_workspace_download_with_roots(cwd, raw_path, head_only, &[]).await
}

/// Builds an HTTP response for `GET` or `HEAD /workspace/download` with extra trusted roots.
pub async fn handle_workspace_download_with_roots(
    cwd: &Path,
    raw_path: &str,
    head_only: bool,
    extra_roots: &[PathBuf],
) -> Response {
    match open_workspace_download_with_roots(cwd, raw_path, extra_roots).await {
        Ok(opened) => into_download_response_ex(opened, head_only),
        Err((status, msg)) => {
            if head_only {
                let mut resp = status.into_response();
                if let Ok(val) = HeaderValue::from_str(&msg) {
                    resp.headers_mut().insert("x-redstart-error", val);
                }
                resp
            } else {
                (status, msg).into_response()
            }
        }
    }
}

/// Validates Fetch Metadata & query params and serves `GET`/`HEAD /workspace/download`.
pub async fn serve_workspace_download(
    method: &axum::http::Method,
    headers: &HeaderMap,
    cwd: &Path,
    path: Option<&str>,
) -> Response {
    serve_workspace_download_with_roots(method, headers, cwd, path, &[]).await
}

/// Validates Fetch Metadata & query params and serves `GET`/`HEAD /workspace/download` with extra trusted roots.
pub async fn serve_workspace_download_with_roots(
    method: &axum::http::Method,
    headers: &HeaderMap,
    cwd: &Path,
    path: Option<&str>,
    extra_roots: &[PathBuf],
) -> Response {
    if !is_download_fetch_allowed(headers) {
        return (
            StatusCode::FORBIDDEN,
            "cross-origin or subresource download blocked",
        )
            .into_response();
    }
    let Some(path) = path else {
        return (StatusCode::BAD_REQUEST, "missing path query param").into_response();
    };
    handle_workspace_download_with_roots(
        cwd,
        path,
        *method == axum::http::Method::HEAD,
        extra_roots,
    )
    .await
}

#[cfg(test)]
#[path = "workspace_download_tests.rs"]
mod tests;
