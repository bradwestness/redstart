use std::f64::consts::{FRAC_PI_2, TAU};
use std::fmt::Write as _;

use crate::render_svg::{SvgPalette, scaled_svg_dims, truncate_label, usize_to_f64, xml_escape};

const MAX_PIE_SLICES: usize = 24;
const MAX_XY_POINTS: usize = 48;
const MAX_XY_SERIES: usize = 8;
const MAX_CHART_VALUE: f64 = 1e15;

fn format_num(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    if v.abs() >= 1e9 {
        return format!("{v:.2e}");
    }
    if (v - v.round()).abs() < 1e-6 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

fn parse_pie(header: &str, lines: &[&str]) -> (Option<String>, Vec<(String, f64)>) {
    let mut title = header
        .split_once("title ")
        .map(|(_, t)| truncate_label(t.trim().trim_matches('"'), 48));
    let mut slices: Vec<(String, f64)> = Vec::new();
    for raw in lines {
        let line = raw.trim();
        if let Some(t) = line.strip_prefix("title ") {
            title = Some(truncate_label(t.trim().trim_matches('"'), 48));
            continue;
        }
        if let Some((lbl_raw, val_raw)) = line.rsplit_once(':')
            && let Ok(val) = val_raw.trim().parse::<f64>()
            && val.is_finite()
            && val > 0.0
            && val <= MAX_CHART_VALUE
            && slices.len() < MAX_PIE_SLICES
        {
            let lbl = truncate_label(lbl_raw.trim().trim_matches('"'), 28);
            if !lbl.is_empty() {
                slices.push((lbl, val));
            }
        }
    }
    (title, slices)
}

/// Parses and renders a Mermaid `pie` chart block to SVG.
#[must_use]
pub fn render_pie_svg(header: &str, lines: &[&str], pal: SvgPalette) -> Option<String> {
    let show_data = header.contains("showData");
    let (title, slices) = parse_pie(header, lines);
    if slices.is_empty() {
        return None;
    }
    let total: f64 = slices.iter().map(|(_, v)| *v).sum();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }

    let title_h: f64 = if title.is_some() { 34.0 } else { 8.0 };
    let (r, cx, cy) = (96.0_f64, 132.0_f64, title_h + 114.0);
    let legend_h = usize_to_f64(slices.len()) * 24.0 + 16.0;
    let total_w = 500.0_f64;
    let total_h = (title_h + 236.0).max(title_h + legend_h + 24.0);
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 960.0, 960.0);
    let colors = pal.series_colors();

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid pie chart"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    if let Some(t) = &title {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="24" text-anchor="middle" font-size="15" font-weight="700" fill="{}">{}</text>"#,
            total_w * 0.5,
            pal.text,
            xml_escape(t),
        );
    }

    let mut angle = -FRAC_PI_2;
    let legend_x = 262.0_f64;
    let legend_top = title_h + ((total_h - title_h - legend_h) * 0.5).max(16.0);
    for (i, (label, val)) in slices.iter().enumerate() {
        let frac = val / total;
        let sweep = frac * TAU;
        let color = colors[i % colors.len()];
        if slices.len() == 1 || frac >= 0.9999 {
            let _ = write!(
                svg,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{color}" stroke="{}" stroke-width="1.5"/>"#,
                pal.bg,
            );
        } else {
            let (x1, y1) = (cx + r * angle.cos(), cy + r * angle.sin());
            let end = angle + sweep;
            let (x2, y2) = (cx + r * end.cos(), cy + r * end.sin());
            let large = i32::from(sweep > std::f64::consts::PI);
            let _ = write!(
                svg,
                r#"<path d="M {cx:.1} {cy:.1} L {x1:.1} {y1:.1} A {r:.1} {r:.1} 0 {large} 1 {x2:.1} {y2:.1} Z" fill="{color}" stroke="{}" stroke-width="1.5"/>"#,
                pal.bg,
            );
            if frac >= 0.07 {
                let mid = angle + sweep * 0.5;
                let (tx, ty) = (cx + r * 0.64 * mid.cos(), cy + r * 0.64 * mid.sin() + 4.0);
                let _ = write!(
                    svg,
                    r##"<text x="{tx:.1}" y="{ty:.1}" text-anchor="middle" font-size="11.5" font-weight="700" fill="#ffffff">{:.0}%</text>"##,
                    frac * 100.0,
                );
            }
        }
        angle += sweep;

        let ly = legend_top + usize_to_f64(i) * 24.0;
        let detail = if show_data {
            format!("{label} ({}, {:.0}%)", format_num(*val), frac * 100.0)
        } else {
            format!("{label} ({:.0}%)", frac * 100.0)
        };
        let _ = write!(
            svg,
            r#"<rect x="{legend_x:.1}" y="{:.1}" width="12" height="12" rx="3" fill="{color}"/><text x="{:.1}" y="{:.1}" font-size="12" fill="{}">{}</text>"#,
            ly,
            legend_x + 18.0,
            ly + 10.0,
            pal.text,
            xml_escape(&truncate_label(&detail, 32)),
        );
    }
    svg.push_str("</g></svg>");
    Some(svg)
}

pub(crate) fn parse_bracket_list(raw: &str) -> Option<Vec<String>> {
    let s = raw.find('[')?;
    let e = raw.rfind(']')?;
    if e <= s {
        return None;
    }
    Some(
        raw[s + 1..e]
            .split(',')
            .map(|p| p.trim().trim_matches('"').trim_matches('\'').to_owned())
            .filter(|p| !p.is_empty())
            .take(MAX_XY_POINTS)
            .collect(),
    )
}

fn parse_num_series(raw: &str) -> Vec<f64> {
    parse_bracket_list(raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| {
            s.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && v.abs() <= MAX_CHART_VALUE)
        })
        .collect()
}

fn parse_range_bounds(raw: &str) -> Option<(f64, f64)> {
    let (lhs, rhs) = raw.split_once("-->")?;
    let min_v = lhs.split_whitespace().last()?.parse::<f64>().ok()?;
    let max_v = rhs.split_whitespace().next()?.parse::<f64>().ok()?;
    (min_v.is_finite()
        && max_v.is_finite()
        && min_v.abs() <= MAX_CHART_VALUE
        && max_v.abs() <= MAX_CHART_VALUE
        && max_v > min_v)
        .then_some((min_v, max_v))
}

struct XyChartData {
    title: Option<String>,
    x_labels: Vec<String>,
    y_title: Option<String>,
    y_bounds: Option<(f64, f64)>,
    bars: Vec<Vec<f64>>,
    lines: Vec<Vec<f64>>,
}

fn parse_xy_chart(lines: &[&str]) -> XyChartData {
    let mut data = XyChartData {
        title: None,
        x_labels: Vec::new(),
        y_title: None,
        y_bounds: None,
        bars: Vec::new(),
        lines: Vec::new(),
    };
    for raw in lines {
        let line = raw.trim();
        if let Some(t) = line.strip_prefix("title ") {
            data.title = Some(truncate_label(t.trim().trim_matches('"'), 48));
        } else if let Some(rest) = line.strip_prefix("x-axis ") {
            if let Some(list) = parse_bracket_list(rest) {
                data.x_labels = list.into_iter().map(|s| truncate_label(&s, 14)).collect();
            }
        } else if let Some(rest) = line.strip_prefix("y-axis ") {
            if let Some(s) = rest.find('"')
                && let Some(e) = rest[s + 1..].find('"')
            {
                data.y_title = Some(truncate_label(&rest[s + 1..s + 1 + e], 28));
            }
            if let Some(bounds) = parse_range_bounds(rest) {
                data.y_bounds = Some(bounds);
            }
        } else if let Some(rest) = line.strip_prefix("bar ") {
            let vals = parse_num_series(rest);
            if !vals.is_empty() && data.bars.len() < MAX_XY_SERIES {
                data.bars.push(vals);
            }
        } else if let Some(rest) = line.strip_prefix("line ") {
            let vals = parse_num_series(rest);
            if !vals.is_empty() && data.lines.len() < MAX_XY_SERIES {
                data.lines.push(vals);
            }
        }
    }
    data
}

fn emit_xy_axes(
    svg: &mut String,
    data: &XyChartData,
    pal: SvgPalette,
    y_min: f64,
    y_max: f64,
    geom: (f64, f64, f64, f64, f64),
    count: usize,
) {
    let (pad_l, pad_t, plot_w, plot_h, total_w) = geom;
    if let Some(t) = &data.title {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="24" text-anchor="middle" font-size="14.5" font-weight="700" fill="{}">{}</text>"#,
            total_w * 0.5,
            pal.text,
            xml_escape(t),
        );
    }
    for tick in 0..=4 {
        let frac = usize_to_f64(tick) / 4.0;
        let val = y_min + (y_max - y_min) * frac;
        let y = pad_t + plot_h - frac * plot_h;
        let _ = write!(
            svg,
            r#"<line x1="{pad_l:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{}" stroke-width="1" stroke-dasharray="3 3"/><text x="{:.1}" y="{:.1}" text-anchor="end" font-size="11" fill="{}">{}</text>"#,
            pad_l + plot_w,
            pal.border,
            pad_l - 8.0,
            y + 4.0,
            pal.muted,
            xml_escape(&format_num(val)),
        );
    }
    let _ = write!(
        svg,
        r#"<line x1="{pad_l:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{}" stroke-width="1.4"/><line x1="{pad_l:.1}" y1="{pad_t:.1}" x2="{pad_l:.1}" y2="{:.1}" stroke="{}" stroke-width="1.4"/>"#,
        pad_t + plot_h,
        pad_l + plot_w,
        pad_t + plot_h,
        pal.muted,
        pad_t + plot_h,
        pal.muted,
    );
    if let Some(yt) = &data.y_title {
        let _ = write!(
            svg,
            r#"<text x="16" y="{:.1}" text-anchor="middle" font-size="11" fill="{}" transform="rotate(-90 16 {:.1})">{}</text>"#,
            pad_t + plot_h * 0.5,
            pal.muted,
            pad_t + plot_h * 0.5,
            xml_escape(yt),
        );
    }
    let slot_w = plot_w / usize_to_f64(count);
    for i in 0..count {
        let cx = pad_l + (usize_to_f64(i) + 0.5) * slot_w;
        let lbl = data
            .x_labels
            .get(i)
            .cloned()
            .unwrap_or_else(|| (i + 1).to_string());
        let _ = write!(
            svg,
            r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="11" fill="{}">{}</text>"#,
            pad_t + plot_h + 20.0,
            pal.muted,
            xml_escape(&lbl),
        );
    }
}

fn compute_xy_y_range(data: &XyChartData) -> Option<(f64, f64, f64)> {
    let all_vals = data.bars.iter().chain(data.lines.iter()).flatten().copied();
    let (y_min, mut y_max) = data.y_bounds.unwrap_or_else(|| {
        let lo = all_vals.clone().fold(f64::INFINITY, f64::min).min(0.0);
        let hi = all_vals.fold(f64::NEG_INFINITY, f64::max).max(1.0);
        (lo, hi)
    });
    let initial_span = y_max - y_min;
    if !y_min.is_finite() || !y_max.is_finite() || !initial_span.is_finite() {
        return None;
    }
    if initial_span.abs() < 1e-6 {
        y_max = y_min + 1.0;
    } else if data.y_bounds.is_none() {
        y_max += initial_span * 0.1;
    }
    let y_span = y_max - y_min;
    (y_max.is_finite() && y_span.is_finite() && y_span > 0.0).then_some((y_min, y_max, y_span))
}

/// Parses and renders a Mermaid `xychart-beta` / `xychart` block to SVG.
#[must_use]
pub fn render_xychart_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let data = parse_xy_chart(lines);
    let count = data
        .x_labels
        .len()
        .max(data.bars.iter().map(Vec::len).max().unwrap_or(0))
        .max(data.lines.iter().map(Vec::len).max().unwrap_or(0));
    if count == 0 || (data.bars.is_empty() && data.lines.is_empty()) {
        return None;
    }
    let (y_min, y_max, y_span) = compute_xy_y_range(&data)?;

    let (pad_l, pad_r, pad_t, pad_b) = (62.0_f64, 26.0_f64, 44.0_f64, 46.0_f64);
    let plot_w = (usize_to_f64(count) * 56.0).clamp(320.0, 920.0);
    let plot_h = 220.0_f64;
    let total_w = pad_l + plot_w + pad_r;
    let total_h = pad_t + plot_h + pad_b;
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1200.0, 900.0);
    let colors = pal.series_colors();
    let y_of = |v: f64| {
        let ratio = (v - y_min) / y_span;
        let safe_ratio = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        pad_t + plot_h - safe_ratio * plot_h
    };
    let slot_w = plot_w / usize_to_f64(count);

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid XY chart"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    emit_xy_axes(
        &mut svg,
        &data,
        pal,
        y_min,
        y_max,
        (pad_l, pad_t, plot_w, plot_h, total_w),
        count,
    );

    let zero_y = y_of(0.0_f64.clamp(y_min, y_max));
    let bar_groups = data.bars.len().max(1);
    let group_w = (slot_w * 0.64).min(54.0);
    let single_bar_w = (group_w / usize_to_f64(bar_groups)).max(6.0);
    for (si, series) in data.bars.iter().enumerate() {
        let color = colors[si % colors.len()];
        for (i, &v) in series.iter().enumerate() {
            let cx = pad_l + (usize_to_f64(i) + 0.5) * slot_w;
            let bx = cx - group_w * 0.5 + usize_to_f64(si) * single_bar_w;
            let vy = y_of(v);
            let top = vy.min(zero_y);
            let h = (zero_y - vy).abs().max(2.0);
            let _ = write!(
                svg,
                r#"<rect x="{bx:.1}" y="{top:.1}" width="{:.1}" height="{h:.1}" rx="3" fill="{color}" fill-opacity="0.86"/>"#,
                (single_bar_w - 2.0).max(4.0),
            );
        }
    }

    for (si, series) in data.lines.iter().enumerate() {
        let color = colors[(data.bars.len() + si) % colors.len()];
        let mut pts = String::new();
        for (i, &v) in series.iter().enumerate() {
            let cx = pad_l + (usize_to_f64(i) + 0.5) * slot_w;
            let vy = y_of(v);
            if !pts.is_empty() {
                pts.push(' ');
            }
            let _ = write!(pts, "{cx:.1},{vy:.1}");
        }
        let _ = write!(
            svg,
            r#"<polyline points="{pts}" fill="none" stroke="{color}" stroke-width="2.4" stroke-linejoin="round" stroke-linecap="round"/>"#
        );
        for (i, &v) in series.iter().enumerate() {
            let cx = pad_l + (usize_to_f64(i) + 0.5) * slot_w;
            let vy = y_of(v);
            let _ = write!(
                svg,
                r#"<circle cx="{cx:.1}" cy="{vy:.1}" r="4" fill="{}" stroke="{color}" stroke-width="2"/>"#,
                pal.bg,
            );
        }
    }

    svg.push_str("</g></svg>");
    Some(svg)
}
