use std::fmt::Write as _;

use crate::render_mermaid_charts::parse_bracket_list;
use crate::render_svg::{SvgPalette, scaled_svg_dims, truncate_label, xml_escape};

const MAX_QUAD_POINTS: usize = 48;

struct QuadrantData {
    title: Option<String>,
    x_axis: (String, String),
    y_axis: (String, String),
    quads: [String; 4],
    points: Vec<(String, f64, f64)>,
}

fn parse_quadrant(lines: &[&str]) -> QuadrantData {
    let mut data = QuadrantData {
        title: None,
        x_axis: ("Low".to_owned(), "High".to_owned()),
        y_axis: ("Low".to_owned(), "High".to_owned()),
        quads: [String::new(), String::new(), String::new(), String::new()],
        points: Vec::new(),
    };
    for raw in lines {
        let line = raw.trim();
        if let Some(t) = line.strip_prefix("title ") {
            data.title = Some(truncate_label(t.trim().trim_matches('"'), 48));
        } else if let Some(rest) = line.strip_prefix("x-axis ") {
            if let Some((a, b)) = rest.split_once("-->") {
                data.x_axis = (truncate_label(a, 24), truncate_label(b, 24));
            }
        } else if let Some(rest) = line.strip_prefix("y-axis ") {
            if let Some((a, b)) = rest.split_once("-->") {
                data.y_axis = (truncate_label(a, 24), truncate_label(b, 24));
            }
        } else if let Some(rest) = line.strip_prefix("quadrant-")
            && let Some((num, lbl)) = rest.split_once(' ')
            && let Ok(q) = num.parse::<usize>()
            && (1..=4).contains(&q)
        {
            data.quads[q - 1] = truncate_label(lbl, 28);
        } else if let Some((lbl, coords)) = line.rsplit_once(':')
            && let Some(vals) = parse_bracket_list(coords)
            && vals.len() >= 2
            && let (Ok(px), Ok(py)) = (vals[0].parse::<f64>(), vals[1].parse::<f64>())
            && px.is_finite()
            && py.is_finite()
            && data.points.len() < MAX_QUAD_POINTS
        {
            data.points.push((
                truncate_label(lbl.trim().trim_matches('"'), 24),
                px.clamp(0.0, 1.0),
                py.clamp(0.0, 1.0),
            ));
        }
    }
    data
}

/// Parses and renders a Mermaid `quadrantChart` block to SVG.
#[must_use]
pub fn render_quadrant_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let QuadrantData {
        title,
        x_axis,
        y_axis,
        quads,
        points,
    } = parse_quadrant(lines);
    if points.is_empty() && quads.iter().all(String::is_empty) {
        return None;
    }

    let (pad_l, pad_t, size) = (44.0_f64, 44.0_f64, 340.0_f64);
    let total_w = pad_l + size + 28.0;
    let total_h = pad_t + size + 44.0;
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 900.0, 900.0);
    let half = size * 0.5;
    let colors = pal.series_colors();
    let tints = if pal.dark {
        ["#1e293b", "#172554", "#14262b", "#2a1c1a"]
    } else {
        ["#fff7ed", "#eff6ff", "#f0fdf4", "#f8fafc"]
    };

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid quadrant chart"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    if let Some(t) = &title {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="24" text-anchor="middle" font-size="14.5" font-weight="700" fill="{}">{}</text>"#,
            pad_l + half,
            pal.text,
            xml_escape(t),
        );
    }
    let q_rects = [
        (pad_l + half, pad_t, tints[0], &quads[0]),
        (pad_l, pad_t, tints[1], &quads[1]),
        (pad_l, pad_t + half, tints[2], &quads[2]),
        (pad_l + half, pad_t + half, tints[3], &quads[3]),
    ];
    for (qx, qy, fill, lbl) in q_rects {
        let _ = write!(
            svg,
            r#"<rect x="{qx:.1}" y="{qy:.1}" width="{half:.1}" height="{half:.1}" fill="{fill}" stroke="{}" stroke-width="1"/>"#,
            pal.border,
        );
        if !lbl.is_empty() {
            let _ = write!(
                svg,
                r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="11" font-weight="600" fill="{}">{}</text>"#,
                qx + half * 0.5,
                qy + 18.0,
                pal.muted,
                xml_escape(lbl),
            );
        }
    }
    let _ = write!(
        svg,
        r#"<text x="{pad_l:.1}" y="{:.1}" font-size="11" fill="{}">{}</text><text x="{:.1}" y="{:.1}" text-anchor="end" font-size="11" fill="{}">{}</text><text x="16" y="{:.1}" text-anchor="middle" font-size="11" fill="{}" transform="rotate(-90 16 {:.1})">{} → {}</text>"#,
        pad_t + size + 22.0,
        pal.muted,
        xml_escape(&x_axis.0),
        pad_l + size,
        pad_t + size + 22.0,
        pal.muted,
        xml_escape(&x_axis.1),
        pad_t + half,
        pal.muted,
        pad_t + half,
        xml_escape(&y_axis.0),
        xml_escape(&y_axis.1),
    );
    for (i, (lbl, px, py)) in points.iter().enumerate() {
        let cx = pad_l + 14.0 + px * (size - 28.0);
        let cy = pad_t + size - 14.0 - py * (size - 28.0);
        let color = colors[i % colors.len()];
        let _ = write!(
            svg,
            r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="5.5" fill="{color}" stroke="{}" stroke-width="1.5"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="11" font-weight="600" fill="{}">{}</text>"#,
            pal.bg,
            cy - 10.0,
            pal.text,
            xml_escape(lbl),
        );
    }
    svg.push_str("</g></svg>");
    Some(svg)
}
