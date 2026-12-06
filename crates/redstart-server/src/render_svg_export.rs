use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

pub use crate::render_svg_raster::export_svg_bytes;

pub(crate) async fn acquire_and_run_blocking_typed<T, F>(
    sem: &'static Semaphore,
    timeout: Duration,
    fast_hit: impl FnOnce() -> Option<T>,
    work: F,
) -> Result<Option<T>, StatusCode>
where
    T: Send + 'static,
    F: FnOnce() -> Option<T> + Send + 'static,
{
    let Ok(Ok(permit)) = tokio::time::timeout(timeout, sem.acquire()).await else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    if let Some(hit) = fast_hit() {
        return Ok(Some(hit));
    }
    Ok(tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .ok()
    .flatten())
}

/// Maximum encoded raster export size (8 MiB).
pub const MAX_RASTER_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
/// Maximum single pixel edge for server-side SVG rasterization.
pub const MAX_RASTER_DIM: u32 = 3200;
/// Maximum total pixel area for server-side SVG rasterization (~24 MiB RGBA pixmap).
pub const MAX_RASTER_PIXELS: u64 = 6_000_000;
/// Default raster scale multiplier when not specified by the caller.
pub const DEFAULT_EXPORT_SCALE: f32 = 2.0;
/// Default logical padding (in SVG units before scaling) around raster exports.
pub const DEFAULT_EXPORT_PADDING: u32 = 16;
/// Maximum logical padding accepted on export requests.
pub const MAX_EXPORT_PADDING: u32 = 64;
const MAX_EXPORT_CACHE_ENTRIES: usize = 64;
const MAX_EXPORT_CACHE_BYTES: usize = 16 * 1024 * 1024;

/// Supported output formats for `POST /api/render/svg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    Svg,
    Webp,
    Png,
    Jpg,
}

impl ExportFormat {
    /// Parses an optional `format` wire field (`svg`, `webp`, `png`, `jpg`/`jpeg`).
    ///
    /// # Errors
    /// Returns an error string if a non-empty unknown format is supplied.
    pub fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Svg);
        };
        if val.len() > 16 {
            return Err("invalid format");
        }
        match val.to_ascii_lowercase().as_str() {
            "svg" => Ok(Self::Svg),
            "webp" => Ok(Self::Webp),
            "png" => Ok(Self::Png),
            "jpg" | "jpeg" => Ok(Self::Jpg),
            _ => Err("unsupported export format"),
        }
    }

    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Svg => "image/svg+xml; charset=utf-8",
            Self::Webp => "image/webp",
            Self::Png => "image/png",
            Self::Jpg => "image/jpeg",
        }
    }

    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Webp => "webp",
            Self::Png => "png",
            Self::Jpg => "jpg",
        }
    }

    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Svg => 0,
            Self::Webp => 1,
            Self::Png => 2,
            Self::Jpg => 3,
        }
    }

    #[must_use]
    pub const fn supports_transparency(self) -> bool {
        !matches!(self, Self::Jpg)
    }
}

/// Optional backdrop mode for exported diagrams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportBackground {
    Transparent,
    Theme,
}

impl ExportBackground {
    /// Parses an optional `background` field (`transparent` or `theme`).
    ///
    /// # Errors
    /// Returns an error string if an unsupported value is provided.
    pub fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Transparent);
        };
        if val.len() > 16 {
            return Err("invalid background");
        }
        match val.to_ascii_lowercase().as_str() {
            "transparent" | "none" => Ok(Self::Transparent),
            "theme" | "solid" => Ok(Self::Theme),
            _ => Err("unsupported background option"),
        }
    }

    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Transparent => 0,
            Self::Theme => 1,
        }
    }
}

/// Validated export parameters for server-side SVG conversion & rasterization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub background: ExportBackground,
    pub scale: f32,
    pub padding: u32,
    pub dark: bool,
}

impl ExportOptions {
    /// Builds validated export options from raw request fields.
    ///
    /// # Errors
    /// Returns an error description if `format`, `background`, or `scale` is invalid.
    pub fn from_request(
        format_raw: Option<&str>,
        background_raw: Option<&str>,
        scale_raw: Option<f32>,
        padding_raw: Option<u32>,
        dark: bool,
    ) -> Result<Self, &'static str> {
        let format = ExportFormat::parse(format_raw)?;
        let requested_bg = ExportBackground::parse(background_raw)?;
        let background = if format.supports_transparency() {
            requested_bg
        } else {
            ExportBackground::Theme
        };
        let scale = match scale_raw {
            None => DEFAULT_EXPORT_SCALE,
            Some(s) if s.is_finite() && s > 0.0 => s.clamp(1.0, 3.0),
            Some(_) => return Err("invalid scale"),
        };
        let padding = padding_raw
            .unwrap_or(DEFAULT_EXPORT_PADDING)
            .min(MAX_EXPORT_PADDING);
        Ok(Self {
            format,
            background,
            scale,
            padding,
            dark,
        })
    }

    #[must_use]
    pub const fn theme_backdrop_rgb(self) -> (u8, u8, u8) {
        if self.dark {
            (11, 18, 32)
        } else {
            (255, 255, 255)
        }
    }

    #[must_use]
    pub const fn theme_backdrop_hex(self) -> &'static str {
        if self.dark { "#0b1220" } else { "#ffffff" }
    }
}

type ExportCacheKey = [u8; 32];

struct ExportCache {
    order: VecDeque<ExportCacheKey>,
    map: HashMap<ExportCacheKey, Arc<[u8]>>,
    total_bytes: usize,
}

impl ExportCache {
    fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(MAX_EXPORT_CACHE_ENTRIES),
            map: HashMap::with_capacity(MAX_EXPORT_CACHE_ENTRIES),
            total_bytes: 0,
        }
    }

    fn get(&self, key: &ExportCacheKey) -> Option<Arc<[u8]>> {
        self.map.get(key).map(Arc::clone)
    }

    fn insert(&mut self, key: ExportCacheKey, data: Arc<[u8]>) {
        if self.map.contains_key(&key) || data.len() > MAX_RASTER_OUTPUT_BYTES {
            return;
        }
        while self.order.len() >= MAX_EXPORT_CACHE_ENTRIES
            || self.total_bytes.saturating_add(data.len()) > MAX_EXPORT_CACHE_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.map.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(data.len());
        self.order.push_back(key);
        self.map.insert(key, data);
    }
}

static EXPORT_CACHE: LazyLock<Mutex<ExportCache>> =
    LazyLock::new(|| Mutex::new(ExportCache::new()));

/// Computes the deterministic SHA-256 export cache key from an SVG payload and export options.
#[must_use]
pub fn export_cache_key(svg_xml: &str, opts: ExportOptions) -> ExportCacheKey {
    let mut hasher = Sha256::new();
    hasher.update([
        opts.format.tag(),
        opts.background.tag(),
        u8::from(opts.dark),
        0xee,
    ]);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let scale_u16 = (f64::from(opts.scale) * 100.0).round().clamp(100.0, 300.0) as u16;
    hasher.update(scale_u16.to_le_bytes());
    hasher.update(opts.padding.to_le_bytes());
    hasher.update(svg_xml.as_bytes());
    hasher.finalize().into()
}

/// Looks up a previously cached exported payload.
#[must_use]
pub fn get_cached_export(key: &ExportCacheKey) -> Option<Arc<[u8]>> {
    EXPORT_CACHE.lock().ok().and_then(|g| g.get(key))
}

/// Exports a sanitized SVG string to the requested format (with bounded caching).
#[must_use]
pub fn export_svg_cached(svg_xml: &str, opts: ExportOptions) -> Option<Arc<[u8]>> {
    let key = export_cache_key(svg_xml, opts);
    if let Some(hit) = get_cached_export(&key) {
        return Some(hit);
    }
    let bytes = export_svg_bytes(svg_xml, opts)?;
    let shared: Arc<[u8]> = Arc::from(bytes);
    if let Ok(mut guard) = EXPORT_CACHE.lock() {
        guard.insert(key, Arc::clone(&shared));
    }
    Some(shared)
}

/// Serves a rendered SVG in the requested format under the shared blocking semaphore.
pub(crate) async fn serve_exported_svg(
    sem: &'static Semaphore,
    timeout: Duration,
    svg: Arc<str>,
    opts: ExportOptions,
    norm_kind: &str,
    as_attachment: bool,
) -> Response {
    if opts.format == ExportFormat::Svg && opts.background == ExportBackground::Transparent {
        return build_render_response(
            svg.as_bytes().to_vec(),
            ExportFormat::Svg,
            norm_kind,
            as_attachment,
        );
    }
    let exp_key = export_cache_key(&svg, opts);
    let exported = if let Some(hit) = get_cached_export(&exp_key) {
        Some(hit)
    } else {
        let svg_owned = Arc::clone(&svg);
        match acquire_and_run_blocking_typed(
            sem,
            timeout,
            || get_cached_export(&exp_key),
            move || export_svg_cached(&svg_owned, opts),
        )
        .await
        {
            Ok(data) => data,
            Err(status) => return status.into_response(),
        }
    };
    let Some(bytes) = exported else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "failed to rasterize diagram",
        )
            .into_response();
    };
    build_render_response(
        bytes.as_ref().to_vec(),
        opts.format,
        norm_kind,
        as_attachment,
    )
}

/// Builds the hardened HTTP response for rendered SVG or rasterized diagram exports.
#[must_use]
pub fn build_render_response(
    bytes: Vec<u8>,
    format: ExportFormat,
    norm_kind: &str,
    as_attachment: bool,
) -> Response {
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(format.content_type()),
    );
    if as_attachment {
        let safe_kind = match norm_kind {
            "math" | "latex" => "math",
            "svg" => "svg",
            _ => "mermaid",
        };
        let disp = format!(
            "attachment; filename=\"redstart-{safe_kind}.{}\"",
            format.extension()
        );
        if let Ok(val) = HeaderValue::from_str(&disp) {
            h.insert(header::CONTENT_DISPOSITION, val);
        }
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'; sandbox"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    resp
}
