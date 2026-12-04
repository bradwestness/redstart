use std::collections::HashMap;
use std::fmt::Write as _;

use crate::render_svg::{SvgPalette, scaled_svg_dims, truncate_label, usize_to_f64, xml_escape};

const MAX_ACTORS: usize = 12;
const MAX_MESSAGES: usize = 128;

struct SeqMessage {
    from: usize,
    to: usize,
    label: String,
    dashed: bool,
}

fn ensure_actor(
    id: &str,
    label: Option<&str>,
    actors: &mut Vec<(String, String)>,
    idx: &mut HashMap<String, usize>,
) -> Option<usize> {
    let key = id.trim();
    if key.is_empty() {
        return None;
    }
    if let Some(&i) = idx.get(key) {
        return Some(i);
    }
    if actors.len() >= MAX_ACTORS {
        return None;
    }
    let i = actors.len();
    idx.insert(key.to_owned(), i);
    actors.push((key.to_owned(), truncate_label(label.unwrap_or(key), 40)));
    Some(i)
}

fn parse_sequence(lines: &[&str]) -> (Vec<(String, String)>, Vec<SeqMessage>) {
    let mut actors: Vec<(String, String)> = Vec::new();
    let mut actor_idx: HashMap<String, usize> = HashMap::new();
    let mut msgs: Vec<SeqMessage> = Vec::new();

    for raw in lines {
        let line = raw.trim();
        if let Some(rest) = line
            .strip_prefix("participant ")
            .or_else(|| line.strip_prefix("actor "))
        {
            if let Some((id, lbl)) = rest.split_once(" as ") {
                let _ = ensure_actor(id, Some(lbl), &mut actors, &mut actor_idx);
            } else {
                let _ = ensure_actor(rest, None, &mut actors, &mut actor_idx);
            }
            continue;
        }
        for &(arrow, dashed) in &[("-->>", true), ("-->", true), ("->>", false), ("->", false)] {
            if let Some(pos) = line.find(arrow) {
                let lhs = line[..pos].trim();
                let rhs_full = line[pos + arrow.len()..].trim();
                let (rhs, label) = rhs_full
                    .split_once(':')
                    .map_or((rhs_full, ""), |(r, l)| (r.trim(), l.trim()));
                if let (Some(u), Some(v)) = (
                    ensure_actor(lhs, None, &mut actors, &mut actor_idx),
                    ensure_actor(rhs, None, &mut actors, &mut actor_idx),
                ) && msgs.len() < MAX_MESSAGES
                {
                    msgs.push(SeqMessage {
                        from: u,
                        to: v,
                        label: truncate_label(label, 56),
                        dashed,
                    });
                }
                break;
            }
        }
    }
    (actors, msgs)
}

/// Parses and renders a Mermaid `sequenceDiagram` block to SVG.
#[must_use]
pub fn render_sequence_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let (actors, msgs) = parse_sequence(lines);
    if actors.is_empty() {
        return None;
    }

    let (col_w, pad_x, pad_y, box_h, row_h) = (160.0_f64, 24.0_f64, 20.0_f64, 36.0_f64, 42.0_f64);
    let total_w = (usize_to_f64(actors.len()) * col_w + pad_x * 2.0).max(260.0);
    let total_h = pad_y * 2.0 + box_h + usize_to_f64(msgs.len().max(1)) * row_h + 24.0;
    let xs: Vec<f64> = (0..actors.len())
        .map(|i| pad_x + (usize_to_f64(i) + 0.5) * col_w)
        .collect();

    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1400.0, 1200.0);
    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid sequence diagram"><defs><marker id="sarr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 1 L 10 5 L 0 9 z" fill="{accent}"/></marker></defs><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#,
        accent = pal.accent,
    );

    let lifeline_top = pad_y + box_h;
    let lifeline_bot = total_h - pad_y;
    for (i, (_, label)) in actors.iter().enumerate() {
        let cx = xs[i];
        let bw = (usize_to_f64(label.chars().count()) * 8.2 + 28.0).clamp(80.0, col_w - 16.0);
        let _ = write!(
            svg,
            r#"<line x1="{cx:.1}" y1="{lifeline_top:.1}" x2="{cx:.1}" y2="{lifeline_bot:.1}" stroke="{}" stroke-width="1.2" stroke-dasharray="4 4"/><rect x="{:.1}" y="{pad_y:.1}" width="{bw:.1}" height="{box_h:.1}" rx="7" fill="{}" stroke="{}" stroke-width="1.5"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="13" font-weight="600" fill="{}">{}</text>"#,
            pal.border,
            cx - bw * 0.5,
            pal.surface,
            pal.border,
            pad_y + 22.5,
            pal.text,
            xml_escape(label)
        );
    }

    for (idx, m) in msgs.iter().enumerate() {
        let y = lifeline_top + 28.0 + usize_to_f64(idx) * row_h;
        let (x1, x2) = (xs[m.from], xs[m.to]);
        let dash = if m.dashed {
            r#" stroke-dasharray="5 4""#
        } else {
            ""
        };
        if m.from == m.to {
            let _ = write!(
                svg,
                r#"<path d="M {x1:.1} {y:.1} C {:.1} {y:.1}, {:.1} {:.1}, {x1:.1} {:.1}" fill="none" stroke="{}" stroke-width="1.5"{dash} marker-end="url(#sarr)"/>"#,
                x1 + 38.0,
                x1 + 38.0,
                y + 18.0,
                y + 18.0,
                pal.accent
            );
            if !m.label.is_empty() {
                let _ = write!(
                    svg,
                    r#"<text x="{:.1}" y="{:.1}" font-size="11.5" fill="{}">{}</text>"#,
                    x1 + 42.0,
                    y + 12.0,
                    pal.muted,
                    xml_escape(&m.label)
                );
            }
        } else {
            let _ = write!(
                svg,
                r#"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="{}" stroke-width="1.5"{dash} marker-end="url(#sarr)"/>"#,
                pal.accent
            );
            if !m.label.is_empty() {
                let _ = write!(
                    svg,
                    r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="11.5" fill="{}">{}</text>"#,
                    f64::midpoint(x1, x2),
                    y - 7.0,
                    pal.text,
                    xml_escape(&m.label)
                );
            }
        }
    }

    svg.push_str("</g></svg>");
    Some(svg)
}
