use std::fmt::Write as _;

use crate::render_math_parse::{MathNode, parse_latex_nodes};
use crate::render_svg::{MAX_SVG_OUTPUT_BYTES, SvgPalette, scaled_svg_dims, xml_escape};

#[derive(Debug, Clone, Copy)]
struct BoxMetrics {
    width: f64,
    ascent: f64,
    descent: f64,
}

fn measure_text(text: &str, font_size: f64) -> BoxMetrics {
    let width: f64 = text
        .chars()
        .map(|c| match c {
            ' ' | '\u{00A0}' => font_size * 0.28,
            'i' | 'l' | '1' | '(' | ')' | '[' | ']' | '|' | '.' | ',' | ':' | ';' | '·' => {
                font_size * 0.36
            }
            '∑' | '∏' | '∫' | '∮' | '∞' | 'W' | 'M' | 'Ω' | 'Φ' | 'Ψ' => {
                font_size * 0.85
            }
            _ => font_size * 0.58,
        })
        .sum();
    BoxMetrics {
        width,
        ascent: font_size * 0.82,
        descent: font_size * 0.28,
    }
}

fn measure_seq(nodes: &[MathNode], font_size: f64) -> BoxMetrics {
    let mut width = 0.0;
    let mut ascent = font_size * 0.72;
    let mut descent = font_size * 0.24;
    for node in nodes {
        let m = measure_node(node, font_size);
        width += m.width;
        ascent = ascent.max(m.ascent);
        descent = descent.max(m.descent);
    }
    BoxMetrics {
        width,
        ascent,
        descent,
    }
}

fn measure_node(node: &MathNode, font_size: f64) -> BoxMetrics {
    match node {
        MathNode::Text(t) => measure_text(t, font_size),
        MathNode::Row(items) => measure_seq(items, font_size),
        MathNode::Frac(num, den) => {
            let sub_sz = (font_size * 0.78).max(11.0);
            let nm = measure_seq(num, sub_sz);
            let dm = measure_seq(den, sub_sz);
            let bar_w = nm.width.max(dm.width) + 12.0;
            let mid_offset = font_size * 0.30;
            BoxMetrics {
                width: bar_w + 6.0,
                ascent: mid_offset + 5.0 + nm.ascent + nm.descent,
                descent: (5.0 + dm.ascent + dm.descent - mid_offset).max(font_size * 0.35),
            }
        }
        MathNode::Sqrt(inner) => {
            let im = measure_seq(inner, font_size);
            BoxMetrics {
                width: font_size * 0.65 + im.width + 6.0,
                ascent: im.ascent + 5.0,
                descent: im.descent,
            }
        }
        MathNode::Script { base, sup, sub } => {
            let bm = measure_node(base, font_size);
            let sc_sz = (font_size * 0.68).max(10.0);
            let upper = sup.as_ref().map(|s| measure_seq(s, sc_sz));
            let lower = sub.as_ref().map(|s| measure_seq(s, sc_sz));
            let script_w = upper
                .map_or(0.0, |m| m.width)
                .max(lower.map_or(0.0, |m| m.width));
            BoxMetrics {
                width: bm.width + script_w + 2.0,
                ascent: bm
                    .ascent
                    .max(upper.map_or(0.0, |m| font_size * 0.45 + m.ascent)),
                descent: bm
                    .descent
                    .max(lower.map_or(0.0, |m| font_size * 0.25 + m.descent)),
            }
        }
    }
}

fn emit_seq(
    nodes: &[MathNode],
    x: f64,
    baseline_y: f64,
    font_size: f64,
    pal: SvgPalette,
    out: &mut String,
) -> f64 {
    let mut cx = x;
    for node in nodes {
        cx += emit_node(node, cx, baseline_y, font_size, pal, out);
    }
    cx - x
}

fn emit_node(
    node: &MathNode,
    x: f64,
    baseline_y: f64,
    font_size: f64,
    pal: SvgPalette,
    out: &mut String,
) -> f64 {
    let metrics = measure_node(node, font_size);
    match node {
        MathNode::Text(t) if !t.is_empty() => {
            let _ = write!(
                out,
                r#"<text x="{x:.1}" y="{baseline_y:.1}" font-size="{font_size:.1}" fill="{}">{}</text>"#,
                pal.text,
                xml_escape(t)
            );
        }
        MathNode::Text(_) => {}
        MathNode::Row(items) => {
            emit_seq(items, x, baseline_y, font_size, pal, out);
        }
        MathNode::Frac(num, den) => {
            let sub_sz = (font_size * 0.78).max(11.0);
            let (nm, dm) = (measure_seq(num, sub_sz), measure_seq(den, sub_sz));
            let bar_w = nm.width.max(dm.width) + 12.0;
            let bar_x = x + 3.0;
            let bar_y = baseline_y - font_size * 0.30;
            let _ = write!(
                out,
                r#"<line x1="{bar_x:.1}" y1="{bar_y:.1}" x2="{:.1}" y2="{bar_y:.1}" stroke="{}" stroke-width="1.35" stroke-linecap="round"/>"#,
                bar_x + bar_w,
                pal.text
            );
            emit_seq(
                num,
                bar_x + (bar_w - nm.width) * 0.5,
                bar_y - 5.0 - nm.descent,
                sub_sz,
                pal,
                out,
            );
            emit_seq(
                den,
                bar_x + (bar_w - dm.width) * 0.5,
                bar_y + 5.0 + dm.ascent,
                sub_sz,
                pal,
                out,
            );
        }
        MathNode::Sqrt(inner) => {
            let im = measure_seq(inner, font_size);
            let rad_w = font_size * 0.65;
            let top_y = baseline_y - im.ascent - 4.0;
            let mid_y = baseline_y - font_size * 0.30;
            let bot_y = baseline_y + im.descent * 0.4;
            let (x1, x2, x3, x4) = (x + 1.0, x + rad_w * 0.32, x + rad_w * 0.62, x + rad_w);
            let x5 = x4 + im.width + 4.0;
            let _ = write!(
                out,
                r#"<polyline points="{x1:.1},{mid_y:.1} {x2:.1},{mid_y:.1} {x3:.1},{bot_y:.1} {x4:.1},{top_y:.1} {x5:.1},{top_y:.1}" fill="none" stroke="{}" stroke-width="1.35" stroke-linejoin="round" stroke-linecap="round"/>"#,
                pal.text
            );
            emit_seq(inner, x4 + 2.0, baseline_y, font_size, pal, out);
        }
        MathNode::Script { base, sup, sub } => {
            let bm = measure_node(base, font_size);
            emit_node(base, x, baseline_y, font_size, pal, out);
            let sc_sz = (font_size * 0.68).max(10.0);
            let sx = x + bm.width + 1.0;
            if let Some(s) = sup {
                emit_seq(s, sx, baseline_y - font_size * 0.44, sc_sz, pal, out);
            }
            if let Some(s) = sub {
                emit_seq(s, sx, baseline_y + font_size * 0.28, sc_sz, pal, out);
            }
        }
    }
    metrics.width
}

/// Renders a LaTeX math expression into a crisp, self-contained themed SVG.
#[must_use]
pub fn render_math_svg(raw_latex: &str, dark: bool) -> Option<String> {
    let trimmed = raw_latex.trim();
    if trimmed.is_empty() {
        return None;
    }
    let pal = SvgPalette::for_theme(dark);
    let nodes = parse_latex_nodes(trimmed);
    if nodes.is_empty() {
        return None;
    }
    let font_size = 20.0;
    let metrics = measure_seq(&nodes, font_size);
    let (pad_x, pad_y) = (20.0, 14.0);
    let raw_w = (metrics.width + pad_x * 2.0).max(80.0);
    let raw_h = (metrics.ascent + metrics.descent + pad_y * 2.0).max(44.0);
    let (dw, dh, vbw, vbh) = scaled_svg_dims(raw_w, raw_h, 1200.0, 480.0);
    let baseline_y = pad_y + metrics.ascent;

    let mut body = String::with_capacity(512);
    emit_seq(&nodes, pad_x, baseline_y, font_size, pal, &mut body);
    if body.len() > MAX_SVG_OUTPUT_BYTES {
        return None;
    }

    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Math equation"><g font-family="Georgia, 'Times New Roman', serif">{body}</g></svg>"#,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_quadratic_formula_to_valid_svg() {
        let svg = render_math_svg(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}", true)
            .expect("quadratic formula SVG");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("±"));
        assert!(svg.contains("<polyline "));
        assert!(svg.contains("<line "));
        assert!(!svg.contains("<script"));
    }

    #[test]
    fn escapes_xml_in_math_text() {
        let svg = render_math_svg(r"\text{<img onerror=alert(1)>}", false).expect("escaped math");
        assert!(!svg.contains("<img"));
        assert!(svg.contains("&lt;img"));
    }
}
