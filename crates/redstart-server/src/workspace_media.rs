use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use tokio::io::{AsyncReadExt, AsyncSeekExt, Take};
use tokio::sync::{Semaphore, SemaphorePermit};

use crate::render_svg_sanitize::sanitize_raw_svg;
use crate::workspace_download::{
    open_regular_file_hardened, resolve_contained_download_path_with_extra_roots,
};

/// Infers a MIME type from a file path's extension.
#[must_use]
pub fn infer_mime_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "zip" | "jar" | "apk" => "application/zip",
        "wasm" => "application/wasm",
        _ => "text/plain; charset=utf-8",
    }
}

/// Maximum file size for non-streaming raw previews (images, documents): 16 MiB.
pub const MAX_RAW_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum file size for streaming audio/video over `/workspace/raw` with HTTP `Range`: 128 MiB.
pub const MAX_RAW_STREAM_MEDIA_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum local `.svg` source size accepted for inline host sanitization: 256 KiB.
pub const MAX_RAW_SVG_BYTES: u64 = 256 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_FAST_MEDIA: usize = 32;
const MAX_CONCURRENT_MEDIA_STREAMS: usize = 16;
const MAX_CONCURRENT_SVG_SANITIZE: usize = 8;
const MEDIA_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

static FAST_MEDIA_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_FAST_MEDIA);
static STREAM_MEDIA_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_MEDIA_STREAMS);
static SVG_SANITIZE_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_SVG_SANITIZE);

/// Validates browser Fetch Metadata headers on `/workspace/raw`:
/// when `Sec-Fetch-Site` is present, permits only `same-origin` or `none`, blocking cross-site
/// and cross-port `same-site` authenticated subresource embeds while allowing native clients
/// that omit Fetch Metadata headers.
#[must_use]
pub fn is_raw_media_fetch_allowed(headers: &HeaderMap) -> bool {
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

/// Classification of an HTTP `Range` header per RFC 9110 §14.1.2 / §14.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedByteRange {
    /// A satisfiable single byte range `(start, end)` (inclusive).
    Single(u64, u64),
    /// Unknown unit, multi-range list, or syntactically invalid range; server MUST ignore and
    /// return `200 OK` with the full representation.
    Ignore,
    /// Syntactically valid single `bytes=` range with no overlap against `total_len`;
    /// server returns `416 Range Not Satisfiable`.
    Unsatisfiable,
}

fn parse_ascii_digits_u64(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// Parses an RFC 9110 `Range` header against `total_len`, distinguishing syntactically invalid,
/// unsupported-unit, or multi-range headers (`Ignore` -> `200 OK`) from valid single `bytes=`
/// ranges that cannot be satisfied (`Unsatisfiable` -> `416`).
#[must_use]
pub fn parse_byte_range_rfc9110(range_header: &str, total_len: u64) -> ParsedByteRange {
    let trimmed = range_header.trim();
    let Some((unit, rest)) = trimmed.split_once('=') else {
        return ParsedByteRange::Ignore;
    };
    if !unit.trim().eq_ignore_ascii_case("bytes") {
        return ParsedByteRange::Ignore;
    }
    let spec = rest.trim();
    if spec.is_empty() || spec.contains(',') {
        return ParsedByteRange::Ignore;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return ParsedByteRange::Ignore;
    };
    let start_s = start_str.trim();
    let end_s = end_str.trim();
    if start_s.is_empty() {
        let Some(suffix) = parse_ascii_digits_u64(end_s) else {
            return ParsedByteRange::Ignore;
        };
        if total_len == 0 || suffix == 0 {
            return ParsedByteRange::Unsatisfiable;
        }
        return ParsedByteRange::Single(total_len.saturating_sub(suffix), total_len - 1);
    }
    let Some(start) = parse_ascii_digits_u64(start_s) else {
        return ParsedByteRange::Ignore;
    };
    if end_s.is_empty() {
        if total_len == 0 || start >= total_len {
            return ParsedByteRange::Unsatisfiable;
        }
        return ParsedByteRange::Single(start, total_len - 1);
    }
    let Some(end_raw) = parse_ascii_digits_u64(end_s) else {
        return ParsedByteRange::Ignore;
    };
    if end_raw < start {
        return ParsedByteRange::Ignore;
    }
    if total_len == 0 || start >= total_len {
        return ParsedByteRange::Unsatisfiable;
    }
    ParsedByteRange::Single(start, end_raw.min(total_len - 1))
}

/// Parses a single RFC 9110 `bytes=` Range header against `total_len`.
/// Returns `Some((start, end))` only for satisfiable single byte ranges.
#[must_use]
pub fn parse_single_byte_range(range_header: &str, total_len: u64) -> Option<(u64, u64)> {
    match parse_byte_range_rfc9110(range_header, total_len) {
        ParsedByteRange::Single(start, end) => Some((start, end)),
        ParsedByteRange::Ignore | ParsedByteRange::Unsatisfiable => None,
    }
}

async fn acquire_media_permit(
    sem: &'static Semaphore,
) -> Result<SemaphorePermit<'static>, Response> {
    if let Ok(Ok(permit)) = tokio::time::timeout(MEDIA_ACQUIRE_TIMEOUT, sem.acquire()).await {
        return Ok(permit);
    }
    let mut resp = (
        StatusCode::SERVICE_UNAVAILABLE,
        "too many concurrent media requests; retry shortly",
    )
        .into_response();
    resp.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    Err(resp)
}

struct MediaStreamState {
    reader: Take<tokio::fs::File>,
    _permit: SemaphorePermit<'static>,
}

fn stream_file_body(file: tokio::fs::File, len: u64, permit: SemaphorePermit<'static>) -> Body {
    let initial = Some(MediaStreamState {
        reader: file.take(len),
        _permit: permit,
    });
    let chunk_stream = stream::unfold(initial, |maybe_state| async move {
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
}

fn apply_common_media_headers(headers: &mut HeaderMap, content_type: &'static str, len: u64) {
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, v);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=60"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
}

async fn serve_sanitized_svg(file: tokio::fs::File, size_bytes: u64, is_head: bool) -> Response {
    if size_bytes > MAX_RAW_SVG_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "SVG file exceeds 256 KB inline sanitization limit",
        )
            .into_response();
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size_bytes).unwrap_or(0));
    if file
        .take(MAX_RAW_SVG_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .is_err()
    {
        return (StatusCode::BAD_REQUEST, "failed reading SVG file").into_response();
    }
    if bytes.len() as u64 > MAX_RAW_SVG_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "SVG file exceeds 256 KB inline sanitization limit",
        )
            .into_response();
    }
    let Ok(raw_utf8) = String::from_utf8(bytes) else {
        return (StatusCode::UNPROCESSABLE_ENTITY, "invalid UTF-8 SVG file").into_response();
    };
    let sanitized = tokio::task::spawn_blocking(move || sanitize_raw_svg(&raw_utf8))
        .await
        .ok()
        .flatten();
    let Some(clean_svg) = sanitized else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SVG failed security sanitization",
        )
            .into_response();
    };
    let len = clean_svg.len() as u64;
    let body = if is_head {
        Body::empty()
    } else {
        Body::from(clean_svg)
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    apply_common_media_headers(resp.headers_mut(), "image/svg+xml; charset=utf-8", len);
    resp
}

/// Serves authenticated `/workspace/raw` (and `/acp/workspace/raw`) with strict workspace
/// containment, regular-file hardening, RFC 9110 HTTP `Range` streaming (`206 Partial Content` /
/// `416 Range Not Satisfiable`) for audio/video scrubbing, `HEAD` probing, and optional strict
/// host sanitization (`?sanitize=1`) for local `.svg` files.
pub async fn handle_workspace_raw(
    cwd: &Path,
    raw_path: &str,
    sanitize_svg: bool,
    is_head: bool,
    req_headers: &HeaderMap,
    extra_roots: &[PathBuf],
) -> Response {
    let fast_permit = match acquire_media_permit(&FAST_MEDIA_SEMAPHORE).await {
        Ok(permit) => permit,
        Err(resp) => return resp,
    };

    let target =
        match resolve_contained_download_path_with_extra_roots(cwd, raw_path, extra_roots).await {
            Ok(p) => p,
            Err(msg) => return (StatusCode::BAD_REQUEST, msg).into_response(),
        };
    let (file, meta) = match open_regular_file_hardened(&target).await {
        Ok(v) => v,
        Err(msg) => return (StatusCode::BAD_REQUEST, msg).into_response(),
    };

    let size_bytes = meta.len();
    let target_name = target.to_string_lossy();
    let mime = infer_mime_type(&target_name);

    if mime == "image/svg+xml" && sanitize_svg {
        let _svg_permit = match acquire_media_permit(&SVG_SANITIZE_SEMAPHORE).await {
            Ok(permit) => permit,
            Err(resp) => return resp,
        };
        let resp = serve_sanitized_svg(file, size_bytes, is_head).await;
        drop(fast_permit);
        return resp;
    }

    let is_streamable_av = mime.starts_with("audio/") || mime.starts_with("video/");
    let max_bytes = if is_streamable_av {
        MAX_RAW_STREAM_MEDIA_BYTES
    } else {
        MAX_RAW_PREVIEW_BYTES
    };
    if size_bytes > max_bytes {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "file exceeds {} MB media preview limit",
                max_bytes / (1024 * 1024)
            ),
        )
            .into_response();
    }

    let is_active_content = mime.starts_with("text/html")
        || mime.starts_with("image/svg+xml")
        || mime.starts_with("application/xml")
        || mime.starts_with("text/xml");
    let effective_mime = if is_active_content {
        "application/octet-stream"
    } else {
        mime
    };

    if is_head {
        drop(fast_permit);
        return build_full_media_response(
            Body::empty(),
            effective_mime,
            size_bytes,
            is_active_content,
        );
    }

    let body_permit = if is_streamable_av {
        drop(fast_permit);
        match acquire_media_permit(&STREAM_MEDIA_SEMAPHORE).await {
            Ok(permit) => permit,
            Err(resp) => return resp,
        }
    } else {
        fast_permit
    };

    if let Some(range_str) = req_headers
        .get(header::RANGE)
        .and_then(|val| val.to_str().ok())
    {
        match parse_byte_range_rfc9110(range_str, size_bytes) {
            ParsedByteRange::Single(start, end) => {
                return serve_partial_media_response(
                    file,
                    start,
                    end,
                    size_bytes,
                    effective_mime,
                    is_active_content,
                    body_permit,
                )
                .await;
            }
            ParsedByteRange::Unsatisfiable => return range_not_satisfiable(size_bytes),
            ParsedByteRange::Ignore => {}
        }
    }

    build_full_media_response(
        stream_file_body(file, size_bytes, body_permit),
        effective_mime,
        size_bytes,
        is_active_content,
    )
}

async fn serve_partial_media_response(
    mut file: tokio::fs::File,
    start: u64,
    end: u64,
    size_bytes: u64,
    effective_mime: &'static str,
    is_active_content: bool,
    permit: SemaphorePermit<'static>,
) -> Response {
    let len = end - start + 1;
    if file.seek(SeekFrom::Start(start)).await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let mut resp = Response::new(stream_file_body(file, len, permit));
    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
    let headers = resp.headers_mut();
    apply_common_media_headers(headers, effective_mime, len);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size_bytes}")) {
        headers.insert(header::CONTENT_RANGE, cr);
    }
    if is_active_content {
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment"),
        );
    }
    resp
}

fn build_full_media_response(
    body: Body,
    effective_mime: &'static str,
    size_bytes: u64,
    is_active_content: bool,
) -> Response {
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    apply_common_media_headers(headers, effective_mime, size_bytes);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if is_active_content {
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment"),
        );
    }
    resp
}

fn range_not_satisfiable(total_len: u64) -> Response {
    let mut resp = (StatusCode::RANGE_NOT_SATISFIABLE, "invalid byte range").into_response();
    if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
        resp.headers_mut().insert(header::CONTENT_RANGE, cr);
    }
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp
}

pub(crate) fn is_likely_binary(path: &str, bytes: &[u8]) -> bool {
    let mime = infer_mime_type(path);
    if mime.starts_with("image/") && mime != "image/svg+xml" {
        return true;
    }
    if mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime == "application/pdf"
        || mime == "application/zip"
        || mime == "application/wasm"
    {
        return true;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    sample.contains(&0)
}

pub(crate) fn synthesize_untracked_diff(rel_path: &str, bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let hdr = format!("diff --git a/{rel_path} b/{rel_path}\nnew file mode 100644\n");
    if is_likely_binary(rel_path, bytes) {
        return format!("{hdr}Binary files /dev/null and b/{rel_path} differ\n");
    }
    let preview = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = preview.lines().collect();
    let mut synth = format!("{hdr}--- /dev/null\n+++ b/{rel_path}\n");
    if !lines.is_empty() {
        let _ = writeln!(synth, "@@ -0,0 +1,{} @@", lines.len());
        for line in lines {
            let _ = writeln!(synth, "+{line}");
        }
    }
    synth
}
