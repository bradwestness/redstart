use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::render_math_svg::render_math_svg;
use crate::render_mermaid_flow::render_mermaid_flow_svg;
use crate::render_mermaid_seq::render_sequence_svg;

const MAX_RENDER_SOURCE_BYTES: usize = 32 * 1024;
const MAX_SVG_CACHE_ENTRIES: usize = 256;

/// Visual palette for themed SVG output matching Redstart's dark and light themes.
#[derive(Debug, Clone, Copy)]
pub struct SvgPalette {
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
}

/// Losslessly converts small layout counts to `f64` without `as` casts.
#[must_use]
pub fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Formats a positive SVG pixel dimension rounded up to an integer string (clamped to `1..=4096`).
#[must_use]
pub fn ceil_px(v: f64) -> String {
    format!("{:.0}", v.ceil().clamp(1.0, 4096.0))
}

/// Escapes text for safe inclusion inside XML/SVG text nodes and attribute values.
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
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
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
}

struct SvgCache {
    order: VecDeque<u64>,
    map: HashMap<u64, String>,
}

impl SvgCache {
    fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(MAX_SVG_CACHE_ENTRIES),
            map: HashMap::with_capacity(MAX_SVG_CACHE_ENTRIES),
        }
    }

    fn get(&self, key: u64) -> Option<String> {
        self.map.get(&key).cloned()
    }

    fn insert(&mut self, key: u64, svg: String) {
        if self.map.contains_key(&key) {
            return;
        }
        if self.order.len() >= MAX_SVG_CACHE_ENTRIES
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
        self.order.push_back(key);
        self.map.insert(key, svg);
    }
}

static SVG_CACHE: LazyLock<Mutex<SvgCache>> = LazyLock::new(|| Mutex::new(SvgCache::new()));

fn cache_key(kind: &str, dark: bool, source: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in kind
        .as_bytes()
        .iter()
        .chain(&[u8::from(dark), 0xff])
        .chain(source.as_bytes())
    {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Renders a supported Mermaid diagram (`flowchart`, `graph`, `stateDiagram`, `sequenceDiagram`)
/// or LaTeX display math expression into a themed, self-contained SVG string.
#[must_use]
pub fn render_svg_cached(kind: &str, source: &str, dark: bool) -> Option<String> {
    if source.len() > MAX_RENDER_SOURCE_BYTES || source.trim().is_empty() {
        return None;
    }
    let norm_kind = kind.trim().to_ascii_lowercase();
    let key = cache_key(&norm_kind, dark, source);
    if let Ok(guard) = SVG_CACHE.lock()
        && let Some(hit) = guard.get(key)
    {
        return Some(hit);
    }
    let rendered = match norm_kind.as_str() {
        "math" | "latex" => render_math_svg(source, dark),
        "mermaid" => render_mermaid_svg(source, dark),
        _ => None,
    }?;
    if let Ok(mut guard) = SVG_CACHE.lock() {
        guard.insert(key, rendered.clone());
    }
    Some(rendered)
}

/// Renders a Mermaid flowchart, state diagram, or sequence diagram to SVG.
#[must_use]
pub fn render_mermaid_svg(src: &str, dark: bool) -> Option<String> {
    let lines: Vec<&str> = src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
        .collect();
    let first = *lines.first()?;
    let pal = SvgPalette::for_theme(dark);
    if first.starts_with("sequenceDiagram") {
        return render_sequence_svg(&lines[1..], pal);
    }
    render_mermaid_flow_svg(first, &lines[1..], pal)
}

/// Axum handler for `POST /api/render/svg` (and `/acp/api/render/svg`).
pub async fn render_svg_handler(Json(req): Json<RenderSvgRequest>) -> Response {
    if req.source.len() > MAX_RENDER_SOURCE_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "source too large").into_response();
    }
    let dark = !req
        .theme
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("light"));
    let Some(svg) = render_svg_cached(&req.kind, &req.source, dark) else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported diagram syntax",
        )
            .into_response();
    };
    let mut resp = (StatusCode::OK, svg).into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml; charset=utf-8"),
    );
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
        HeaderValue::from_static("private, max-age=300"),
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_flowchart_and_sequence_to_sanitized_svg() {
        let flow = render_svg_cached(
            "mermaid",
            "flowchart LR\n  A[Client] -->|WebSocket| B{Server}\n  B -.-> C[(SQLite)]",
            true,
        )
        .expect("flowchart svg");
        assert!(flow.starts_with("<svg "));
        assert!(flow.contains("WebSocket"));
        assert!(flow.contains("SQLite"));
        assert!(flow.contains("<polygon "));

        let seq = render_svg_cached(
            "mermaid",
            "sequenceDiagram\n  participant W as Web\n  participant S as Server\n  W->>S: POST /api/render/svg\n  S-->>W: image/svg+xml",
            false,
        )
        .expect("sequence svg");
        assert!(seq.contains("POST /api/render/svg"));
        assert!(seq.contains("image/svg+xml"));
    }

    #[test]
    fn rejects_unsupported_mermaid_and_escapes_xss() {
        assert!(render_svg_cached("mermaid", "gantt\n  title Demo", true).is_none());
        let xss = render_svg_cached(
            "mermaid",
            "flowchart TD\n  A[\"<script>alert(1)</script>\"] --> B[Safe]",
            true,
        )
        .expect("escaped flowchart");
        assert!(!xss.contains("<script>"));
        assert!(xss.contains("&lt;script&gt;"));
    }
}
