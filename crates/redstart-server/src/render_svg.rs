use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::render_math_svg::render_math_svg;
use crate::render_mermaid_charts::{render_pie_svg, render_xychart_svg};
use crate::render_mermaid_flow::render_mermaid_flow_svg;
use crate::render_mermaid_git_mind::{render_git_graph_svg, render_mindmap_svg};
use crate::render_mermaid_quadrant::render_quadrant_svg;
use crate::render_mermaid_seq::render_sequence_svg;
use crate::render_mermaid_struct::{render_class_diagram_svg, render_er_diagram_svg};
use crate::render_mermaid_time::{render_gantt_svg, render_journey_svg, render_timeline_svg};
use crate::render_svg_sanitize::sanitize_raw_svg;
use crate::server::{RouterState, is_authorized};

/// Maximum JSON request body accepted by `POST /api/render/svg`.
pub const MAX_RENDER_BODY_BYTES: usize = 64 * 1024;
/// Maximum Mermaid/LaTeX source text length accepted for host rendering.
pub const MAX_RENDER_SOURCE_BYTES: usize = 32 * 1024;
/// Maximum rendered SVG payload size emitted by the host.
pub const MAX_SVG_OUTPUT_BYTES: usize = 256 * 1024;

const MAX_SVG_CACHE_ENTRIES: usize = 256;
const MAX_SVG_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_KIND_BYTES: usize = 32;
const MAX_THEME_BYTES: usize = 16;
const RENDER_QUEUE_TIMEOUT: Duration = Duration::from_secs(5);

static RENDER_SEMAPHORE: Semaphore = Semaphore::const_new(4);

/// Visual palette for themed SVG output matching Redstart's dark and light themes.
#[derive(Debug, Clone, Copy)]
pub struct SvgPalette {
    pub dark: bool,
    pub bg: &'static str,
    pub surface: &'static str,
    pub border: &'static str,
    pub text: &'static str,
    pub muted: &'static str,
    pub accent: &'static str,
    pub accent_soft: &'static str,
}

impl SvgPalette {
    #[must_use]
    pub const fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                bg: "#0b1220",
                surface: "#111b2e",
                border: "#2a3b55",
                text: "#e2e8f0",
                muted: "#94a3b8",
                accent: "#f05a28",
                accent_soft: "#2b1d1a",
            }
        } else {
            Self {
                dark: false,
                bg: "#f8fafc",
                surface: "#ffffff",
                border: "#cbd5e1",
                text: "#0f172a",
                muted: "#475569",
                accent: "#d9481c",
                accent_soft: "#fff1eb",
            }
        }
    }

    /// Theme-aware categorical series colors for multi-series charts and diagrams.
    #[must_use]
    pub const fn series_colors(&self) -> [&'static str; 8] {
        if self.dark {
            [
                "#f05a28", "#38bdf8", "#34d399", "#a78bfa", "#fbbf24", "#f472b6", "#2dd4bf",
                "#fb923c",
            ]
        } else {
            [
                "#d9481c", "#0284c7", "#059669", "#7c3aed", "#d97706", "#db2777", "#0d9488",
                "#ea580c",
            ]
        }
    }
}

/// Losslessly converts small layout counts to `f64` without `as` casts.
#[must_use]
pub fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Formats a positive SVG pixel dimension rounded up to an integer string (clamped to `1..=16384`).
#[must_use]
pub fn ceil_px(v: f64) -> String {
    let safe = if v.is_finite() { v } else { 1.0 };
    format!("{:.0}", safe.ceil().clamp(1.0, 16_384.0))
}

/// Computes `(display_w, display_h, viewbox_w, viewbox_h)` so oversized layouts scale proportionally
/// instead of clipping inside the SVG `viewBox`.
#[must_use]
pub fn scaled_svg_dims(
    raw_w: f64,
    raw_h: f64,
    max_w: f64,
    max_h: f64,
) -> (String, String, String, String) {
    let vw = if raw_w.is_finite() {
        raw_w.clamp(1.0, 16_384.0)
    } else {
        200.0
    };
    let vh = if raw_h.is_finite() {
        raw_h.clamp(1.0, 16_384.0)
    } else {
        100.0
    };
    let scale = (max_w / vw).min(max_h / vh).min(1.0);
    (
        ceil_px(vw * scale),
        ceil_px(vh * scale),
        ceil_px(vw),
        ceil_px(vh),
    )
}

/// Truncates diagram labels to `max_chars` Unicode scalar values so SVG boxes stay bounded.
#[must_use]
pub fn truncate_label(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

/// Escapes text for safe inclusion inside XML 1.0 / SVG text nodes and attribute values.
#[must_use]
pub fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => out.push(c),
        }
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct RenderSvgRequest {
    pub kind: String,
    pub source: String,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub max_width: Option<u32>,
}

type CacheKey = [u8; 32];

struct SvgCache {
    order: VecDeque<CacheKey>,
    map: HashMap<CacheKey, Arc<str>>,
    total_bytes: usize,
}

impl SvgCache {
    fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(MAX_SVG_CACHE_ENTRIES),
            map: HashMap::with_capacity(MAX_SVG_CACHE_ENTRIES),
            total_bytes: 0,
        }
    }

    fn get(&self, key: &CacheKey) -> Option<Arc<str>> {
        self.map.get(key).map(Arc::clone)
    }

    fn insert(&mut self, key: CacheKey, svg: Arc<str>) {
        if self.map.contains_key(&key) || svg.len() > MAX_SVG_OUTPUT_BYTES {
            return;
        }
        while self.order.len() >= MAX_SVG_CACHE_ENTRIES
            || self.total_bytes.saturating_add(svg.len()) > MAX_SVG_CACHE_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.map.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(svg.len());
        self.order.push_back(key);
        self.map.insert(key, svg);
    }
}

static SVG_CACHE: LazyLock<Mutex<SvgCache>> = LazyLock::new(|| Mutex::new(SvgCache::new()));

fn bucket_max_width(max_width: Option<u32>) -> Option<u32> {
    max_width.map(|w| ((w.clamp(240, 2000) + 40) / 80) * 80)
}

fn cache_key(kind: &str, dark: bool, max_width: Option<u32>, source: &str) -> CacheKey {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update([u8::from(dark), 0xff]);
    hasher.update(max_width.unwrap_or(0).to_le_bytes());
    hasher.update(source.as_bytes());
    hasher.finalize().into()
}

/// Renders a supported Mermaid diagram, LaTeX math expression, or sanitized raw SVG.
#[must_use]
pub fn render_svg_cached(kind: &str, source: &str, dark: bool) -> Option<Arc<str>> {
    render_svg_cached_with_width(kind, source, dark, None)
}

/// Same as [`render_svg_cached`], accepting an optional viewport `max_width` hint so wide
/// horizontal Mermaid diagrams can adapt to vertical layout on narrow mobile screens.
#[must_use]
pub fn render_svg_cached_with_width(
    kind: &str,
    source: &str,
    dark: bool,
    max_width: Option<u32>,
) -> Option<Arc<str>> {
    if kind.len() > MAX_KIND_BYTES
        || source.len() > MAX_RENDER_SOURCE_BYTES
        || source.trim().is_empty()
    {
        return None;
    }
    let norm_kind = kind.trim().to_ascii_lowercase();
    let norm_w = if norm_kind == "mermaid" {
        bucket_max_width(max_width)
    } else {
        None
    };
    let key = cache_key(&norm_kind, dark, norm_w, source);
    if let Ok(guard) = SVG_CACHE.lock()
        && let Some(hit) = guard.get(&key)
    {
        return Some(hit);
    }
    let rendered = match norm_kind.as_str() {
        "math" | "latex" => render_math_svg(source, dark),
        "mermaid" => render_mermaid_svg_with_width(source, dark, norm_w),
        "svg" => sanitize_raw_svg(source),
        _ => None,
    }?;
    if rendered.len() > MAX_SVG_OUTPUT_BYTES {
        return None;
    }
    let shared: Arc<str> = Arc::from(rendered);
    if let Ok(mut guard) = SVG_CACHE.lock() {
        guard.insert(key, Arc::clone(&shared));
    }
    Some(shared)
}

/// Strips optional Mermaid YAML frontmatter (`---\n...\n---`) before diagram dispatch.
fn strip_mermaid_frontmatter(src: &str) -> &str {
    let trimmed = src.trim_start();
    let Some(after_open) = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
    else {
        return src;
    };
    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "---" {
            return &after_open[offset..];
        }
    }
    src
}

/// Renders any supported standard Mermaid diagram type to SVG.
#[must_use]
pub fn render_mermaid_svg(src: &str, dark: bool) -> Option<String> {
    render_mermaid_svg_with_width(src, dark, None)
}

/// Renders a Mermaid diagram with an optional viewport width hint for adaptive orientation.
#[must_use]
pub fn render_mermaid_svg_with_width(
    src: &str,
    dark: bool,
    max_width: Option<u32>,
) -> Option<String> {
    let body_src = strip_mermaid_frontmatter(src);
    let raw_lines: Vec<&str> = body_src
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with("%%")
        })
        .collect();
    let first = raw_lines.first()?.trim();
    let pal = SvgPalette::for_theme(dark);
    if first == "mindmap" || first.starts_with("mindmap ") {
        let svg = render_mindmap_svg(&raw_lines[1..], pal)?;
        return (svg.len() <= MAX_SVG_OUTPUT_BYTES).then_some(svg);
    }
    let trimmed: Vec<&str> = raw_lines[1..].iter().map(|l| l.trim()).collect();
    let svg = if first.starts_with("sequenceDiagram") {
        render_sequence_svg(&trimmed, pal)
    } else if first.starts_with("classDiagram") {
        render_class_diagram_svg(&trimmed, pal)
    } else if first.starts_with("erDiagram") {
        render_er_diagram_svg(&trimmed, pal)
    } else if first == "pie" || first.starts_with("pie ") {
        render_pie_svg(first, &trimmed, pal)
    } else if first.starts_with("xychart") {
        render_xychart_svg(&trimmed, pal)
    } else if first.starts_with("quadrantChart") {
        render_quadrant_svg(&trimmed, pal)
    } else if first == "gantt" || first.starts_with("gantt ") {
        render_gantt_svg(&trimmed, pal)
    } else if first == "timeline" || first.starts_with("timeline ") {
        render_timeline_svg(&trimmed, pal)
    } else if first == "journey" || first.starts_with("journey ") {
        render_journey_svg(&trimmed, pal)
    } else if first.starts_with("gitGraph") {
        render_git_graph_svg(&trimmed, pal)
    } else {
        render_mermaid_flow_svg(first, &trimmed, pal, max_width)
    }?;
    (svg.len() <= MAX_SVG_OUTPUT_BYTES).then_some(svg)
}

/// Authenticated routes for `POST /api/render/svg` and `/acp/api/render/svg`.
pub(crate) fn routes() -> Router<RouterState> {
    let limit = DefaultBodyLimit::max(MAX_RENDER_BODY_BYTES);
    Router::new()
        .route("/api/render/svg", post(render_svg_handler).layer(limit))
        .route("/acp/api/render/svg", post(render_svg_handler).layer(limit))
}

/// Acquires a permit from `sem` within `timeout`, re-checks `fast_hit`, and moves the permit
/// into `spawn_blocking` so client disconnects cannot release the worker slot prematurely.
///
/// # Errors
/// Returns `StatusCode::SERVICE_UNAVAILABLE` if acquiring a permit times out or the semaphore
/// is closed.
#[doc(hidden)]
pub async fn acquire_and_run_blocking<F>(
    sem: &'static Semaphore,
    timeout: Duration,
    fast_hit: impl FnOnce() -> Option<Arc<str>>,
    work: F,
) -> Result<Option<Arc<str>>, StatusCode>
where
    F: FnOnce() -> Option<Arc<str>> + Send + 'static,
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

/// Authenticated Axum handler for `POST /api/render/svg` (and `/acp/api/render/svg`).
pub(crate) async fn render_svg_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !is_authorized(state.app.token.as_deref(), &headers, &query) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if body.len() > MAX_RENDER_BODY_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response();
    }
    let Ok(req) = serde_json::from_slice::<RenderSvgRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    if req.kind.len() > MAX_KIND_BYTES
        || req
            .theme
            .as_deref()
            .is_some_and(|t| t.len() > MAX_THEME_BYTES)
    {
        return (StatusCode::BAD_REQUEST, "invalid render parameters").into_response();
    }
    if req.source.len() > MAX_RENDER_SOURCE_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "source too large").into_response();
    }
    let dark = !req
        .theme
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("light"));
    let norm_kind = req.kind.trim().to_ascii_lowercase();
    let norm_w = if norm_kind == "mermaid" {
        bucket_max_width(req.max_width)
    } else {
        None
    };
    let key = cache_key(&norm_kind, dark, norm_w, &req.source);
    let cached = SVG_CACHE.lock().ok().and_then(|g| g.get(&key));
    let svg = if let Some(hit) = cached {
        Some(hit)
    } else {
        let kind = req.kind;
        let source = req.source;
        match acquire_and_run_blocking(
            &RENDER_SEMAPHORE,
            RENDER_QUEUE_TIMEOUT,
            || SVG_CACHE.lock().ok().and_then(|g| g.get(&key)),
            move || render_svg_cached_with_width(&kind, &source, dark, norm_w),
        )
        .await
        {
            Ok(rendered) => rendered,
            Err(status) => return status.into_response(),
        }
    };
    let Some(svg) = svg else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported diagram syntax",
        )
            .into_response();
    };
    let mut resp = (StatusCode::OK, svg.as_ref().to_owned()).into_response();
    let resp_headers = resp.headers_mut();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml; charset=utf-8"),
    );
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp_headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    resp_headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp_headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'; sandbox"),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    resp
}
