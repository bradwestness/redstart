use std::fmt::Write as _;

use crate::host_metrics::HostMetricSample;
use crate::render_svg::{usize_to_f64, xml_escape};

const CHART_W: f64 = 320.0;
const CHART_H: f64 = 114.0;
const PLOT_LEFT: f64 = 10.0;
const PLOT_RIGHT: f64 = 276.0;
const PLOT_TOP: f64 = 24.0;
const PLOT_BOTTOM: f64 = 92.0;
const MIN_DISPLAY_SLOTS: usize = 10;

/// Concrete hex palette for server-rendered host telemetry SVGs (`AndroidSVG` + browser safe).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChartPalette {
    pub dark: bool,
    pub plot_bg: &'static str,
    pub border: &'static str,
    pub grid: &'static str,
    pub axis_text: &'static str,
    pub legend_text: &'static str,
    pub cpu: &'static str,
    pub load: &'static str,
    pub mem_ok: &'static str,
    pub mem_warn: &'static str,
    pub mem_high: &'static str,
    pub gpu_vram: &'static str,
    pub gpu_util: &'static str,
    pub gpu_temp: &'static str,
}

impl ChartPalette {
    pub(crate) const fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                plot_bg: "#0c1322",
                border: "#22304a",
                grid: "#1f2e47",
                axis_text: "#94a3b8",
                legend_text: "#e2e8f0",
                cpu: "#f05a28",
                load: "#38bdf8",
                mem_ok: "#34d399",
                mem_warn: "#fbbf24",
                mem_high: "#f87171",
                gpu_vram: "#a78bfa",
                gpu_util: "#fbbf24",
                gpu_temp: "#fb7185",
            }
        } else {
            Self {
                dark: false,
                plot_bg: "#f8fafc",
                border: "#cbd5e1",
                grid: "#e2e8f0",
                axis_text: "#475569",
                legend_text: "#0f172a",
                cpu: "#d9481c",
                load: "#0284c7",
                mem_ok: "#059669",
                mem_warn: "#d97706",
                mem_high: "#dc2626",
                gpu_vram: "#7c3aed",
                gpu_util: "#d97706",
                gpu_temp: "#e11d48",
            }
        }
    }
}

pub(crate) struct LegendItem<'a> {
    pub color: &'a str,
    pub label: String,
    pub dashed: bool,
}

pub(crate) struct PlotSeries<'a> {
    pub color: &'a str,
    pub gradient_id: Option<&'a str>,
    pub stroke_width: f64,
    pub dashed: bool,
    pub values: Vec<Option<f64>>,
}

/// Renders a complete, self-contained `<svg>` time-series plot canvas.
pub(crate) fn render_svg_frame(
    samples: &[HostMetricSample],
    bucket_secs: u64,
    legend: &[LegendItem<'_>],
    series: &[PlotSeries<'_>],
    palette: ChartPalette,
) -> String {
    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{CHART_W:.0}" height="{CHART_H:.0}" viewBox="0 0 {CHART_W:.0} {CHART_H:.0}">"#,
    );

    write_gradients(&mut svg, series, palette.dark);

    let _ = write!(
        svg,
        r#"<rect x="0.5" y="0.5" width="{bw:.0}" height="{bh:.0}" rx="8" fill="{bg}" stroke="{border}" stroke-width="1"/>"#,
        bw = CHART_W - 1.0,
        bh = CHART_H - 1.0,
        bg = palette.plot_bg,
        border = palette.border,
    );

    write_legend(&mut svg, legend, palette.legend_text);
    write_grid_and_axes(&mut svg, samples, bucket_secs, palette);

    let slot_count = samples.len().max(MIN_DISPLAY_SLOTS);
    for s in series {
        write_series(&mut svg, s, slot_count);
    }

    if samples.len() <= 1 {
        let _ = write!(
            svg,
            r#"<text x="{x:.1}" y="{y:.1}" font-family="sans-serif" font-size="10" fill="{c}" fill-opacity="0.78">Collecting live samples…</text>"#,
            x = PLOT_LEFT + 2.0,
            y = PLOT_BOTTOM - 6.0,
            c = palette.axis_text,
        );
    }

    svg.push_str("</svg>");
    svg
}

fn write_gradients(svg: &mut String, series: &[PlotSeries<'_>], dark: bool) {
    if !series.iter().any(|s| s.gradient_id.is_some()) {
        return;
    }
    let top_opacity = if dark { "0.30" } else { "0.22" };
    svg.push_str("<defs>");
    for s in series {
        if let Some(id) = s.gradient_id {
            let _ = write!(
                svg,
                r#"<linearGradient id="{id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{c}" stop-opacity="{top_opacity}"/><stop offset="100%" stop-color="{c}" stop-opacity="0.02"/></linearGradient>"#,
                c = s.color,
            );
        }
    }
    svg.push_str("</defs>");
}

fn write_legend(svg: &mut String, legend: &[LegendItem<'_>], text_color: &str) {
    let mut cursor_x = PLOT_LEFT;
    let cy = 13.5;
    for item in legend {
        if item.dashed {
            let _ = write!(
                svg,
                r#"<line x1="{x1:.1}" y1="{cy:.1}" x2="{x2:.1}" y2="{cy:.1}" stroke="{c}" stroke-width="2" stroke-dasharray="3,2" stroke-linecap="round"/>"#,
                x1 = cursor_x,
                x2 = cursor_x + 9.0,
                c = item.color,
            );
            cursor_x += 13.0;
        } else {
            let _ = write!(
                svg,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="3.2" fill="{c}"/>"#,
                cx = cursor_x + 3.2,
                c = item.color,
            );
            cursor_x += 10.0;
        }
        let escaped = xml_escape(&item.label);
        let _ = write!(
            svg,
            r#"<text x="{cursor_x:.1}" y="17.0" font-family="sans-serif" font-size="10.5" font-weight="600" fill="{text_color}">{escaped}</text>"#,
        );
        cursor_x += usize_to_f64(item.label.chars().count()) * 6.5 + 12.0;
        if cursor_x > CHART_W - 24.0 {
            break;
        }
    }
}

fn write_grid_and_axes(
    svg: &mut String,
    samples: &[HostMetricSample],
    bucket_secs: u64,
    palette: ChartPalette,
) {
    let ticks: [(f64, &str, bool); 3] = [
        (PLOT_TOP, "100%", true),
        (f64::midpoint(PLOT_TOP, PLOT_BOTTOM), "50%", true),
        (PLOT_BOTTOM, "0%", false),
    ];
    for (y, label, dashed) in ticks {
        let dash = if dashed {
            r#" stroke-dasharray="3,3""#
        } else {
            ""
        };
        let _ = write!(
            svg,
            r#"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="{g}" stroke-width="1"{dash}/>"#,
            x1 = PLOT_LEFT,
            x2 = PLOT_RIGHT,
            g = palette.grid,
        );
        let _ = write!(
            svg,
            r#"<text x="{tx:.1}" y="{ty:.1}" font-family="monospace" font-size="9.5" fill="{tc}">{label}</text>"#,
            tx = PLOT_RIGHT + 8.0,
            ty = y + 3.2,
            tc = palette.axis_text,
        );
    }

    let window_secs = compute_window_secs(samples, bucket_secs);
    let left_label = format_relative_span(window_secs);
    let mid_label = format_relative_span(window_secs / 2);
    let axis_y = CHART_H - 7.5;
    let mid_x = f64::midpoint(PLOT_LEFT, PLOT_RIGHT);
    let _ = write!(
        svg,
        r#"<text x="{x1:.1}" y="{ay:.1}" font-family="monospace" font-size="9.5" fill="{tc}">{left_label}</text>"#,
        x1 = PLOT_LEFT,
        ay = axis_y,
        tc = palette.axis_text,
    );
    if window_secs >= 12 {
        let _ = write!(
            svg,
            r#"<text x="{xm:.1}" y="{ay:.1}" text-anchor="middle" font-family="monospace" font-size="9.5" fill="{tc}">{mid_label}</text>"#,
            xm = mid_x,
            ay = axis_y,
            tc = palette.axis_text,
        );
    }
    let _ = write!(
        svg,
        r#"<text x="{x2:.1}" y="{ay:.1}" text-anchor="end" font-family="monospace" font-size="9.5" fill="{tc}">now</text>"#,
        x2 = PLOT_RIGHT,
        ay = axis_y,
        tc = palette.axis_text,
    );
}

fn write_series(svg: &mut String, series: &PlotSeries<'_>, slot_count: usize) {
    let segments = build_segments(&series.values, slot_count);
    if segments.is_empty() {
        return;
    }

    if segments.len() == 1 && segments[0].len() == 1 {
        let (x, y) = segments[0][0];
        let _ = write!(
            svg,
            r#"<line x1="{x1:.1}" y1="{y:.1}" x2="{x:.1}" y2="{y:.1}" stroke="{c}" stroke-width="1.2" stroke-opacity="0.45" stroke-dasharray="4,4"/>"#,
            x1 = PLOT_LEFT,
            c = series.color,
        );
        write_endpoint_dot(svg, x, y, series.color, series.gradient_id.is_some());
        return;
    }

    if let Some(grad_id) = series.gradient_id {
        for seg in &segments {
            if seg.len() < 2 {
                continue;
            }
            let mut d = build_polyline_path(seg);
            if let (Some(&(first_x, _)), Some(&(last_x, _))) = (seg.first(), seg.last()) {
                let _ = write!(
                    d,
                    "L{last_x:.1},{PLOT_BOTTOM:.1}L{first_x:.1},{PLOT_BOTTOM:.1}Z",
                );
                let _ = write!(svg, r#"<path d="{d}" fill="url(#{grad_id})"/>"#);
            }
        }
    }

    let dash_attr = if series.dashed {
        r#" stroke-dasharray="4,3""#
    } else {
        ""
    };
    for seg in &segments {
        if seg.len() < 2 {
            continue;
        }
        let d = build_polyline_path(seg);
        let _ = write!(
            svg,
            r#"<path d="{d}" fill="none" stroke="{c}" stroke-width="{sw:.1}" stroke-linecap="round" stroke-linejoin="round"{dash_attr}/>"#,
            c = series.color,
            sw = series.stroke_width,
        );
    }

    if let Some(&(lx, ly)) = segments.last().and_then(|seg| seg.last()) {
        write_endpoint_dot(svg, lx, ly, series.color, series.gradient_id.is_some());
    }
}

fn build_segments(values: &[Option<f64>], slot_count: usize) -> Vec<Vec<(f64, f64)>> {
    let n = values.len();
    if n == 0 {
        return Vec::new();
    }
    let denom = usize_to_f64(slot_count.saturating_sub(1).max(1));
    let offset = slot_count.saturating_sub(n);
    let plot_w = PLOT_RIGHT - PLOT_LEFT;
    let plot_h = PLOT_BOTTOM - PLOT_TOP;

    let mut segments = Vec::new();
    let mut current = Vec::new();
    for (idx, maybe_val) in values.iter().enumerate() {
        if let Some(raw) = maybe_val.filter(|v| v.is_finite()) {
            let pct = raw.clamp(0.0, 100.0);
            let x = PLOT_LEFT + (usize_to_f64(offset + idx) / denom) * plot_w;
            let y = PLOT_BOTTOM - (pct / 100.0) * plot_h;
            current.push((x, y));
        } else if !current.is_empty() {
            segments.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

fn build_polyline_path(seg: &[(f64, f64)]) -> String {
    let mut d = String::with_capacity(seg.len() * 14 + 32);
    for (i, (x, y)) in seg.iter().enumerate() {
        let cmd = if i == 0 { 'M' } else { 'L' };
        let _ = write!(d, "{cmd}{x:.1},{y:.1}");
    }
    d
}

fn write_endpoint_dot(svg: &mut String, x: f64, y: f64, color: &str, primary: bool) {
    if primary {
        let _ = write!(
            svg,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="4.6" fill="{color}" fill-opacity="0.24"/><circle cx="{x:.1}" cy="{y:.1}" r="2.6" fill="{color}"/>"#
        );
    } else {
        let _ = write!(
            svg,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="2.2" fill="{color}"/>"#
        );
    }
}

fn compute_window_secs(samples: &[HostMetricSample], bucket_secs: u64) -> u64 {
    let step = bucket_secs.max(1);
    let slot_count = samples.len().max(MIN_DISPLAY_SLOTS);
    let fallback = u64::try_from(slot_count.saturating_sub(1))
        .unwrap_or(1)
        .saturating_mul(step);
    if samples.len() >= MIN_DISPLAY_SLOTS
        && let (Some(first), Some(last)) = (samples.first(), samples.last())
    {
        let span = last.timestamp_secs.saturating_sub(first.timestamp_secs);
        if span >= step {
            return span;
        }
    }
    fallback.max(step)
}

pub(crate) fn format_relative_span(secs: u64) -> String {
    if secs < 60 {
        format!("-{secs}s")
    } else if secs < 3600 {
        if secs.is_multiple_of(60) {
            format!("-{}m", secs / 60)
        } else {
            format!("-{}m{}s", secs / 60, secs % 60)
        }
    } else {
        let hours = secs / 3600;
        let rem_mins = (secs % 3600) / 60;
        if rem_mins == 0 {
            format!("-{hours}h")
        } else {
            format!("-{hours}h{rem_mins}m")
        }
    }
}
