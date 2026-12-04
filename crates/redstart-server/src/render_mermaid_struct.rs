use std::collections::VecDeque;
use std::fmt::Write as _;

use crate::render_mermaid_struct_parse::{
    StructBox, StructEdge, parse_class_diagram, parse_er_diagram,
};
use crate::render_svg::{SvgPalette, scaled_svg_dims, usize_to_f64, xml_escape};

fn measure_box(box_node: &StructBox) -> (f64, f64) {
    let max_chars = box_node
        .title
        .chars()
        .count()
        .max(
            box_node
                .stereotype
                .as_deref()
                .map_or(0, |s| s.chars().count()),
        )
        .max(
            box_node
                .section_a
                .iter()
                .chain(box_node.section_b.iter())
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(0),
        );
    let w = (usize_to_f64(max_chars) * 7.6 + 28.0).clamp(132.0, 290.0);
    let hdr_h = if box_node.stereotype.is_some() {
        44.0
    } else {
        32.0
    };
    let section_h = |v: &[String]| {
        if v.is_empty() {
            0.0
        } else {
            usize_to_f64(v.len()) * 18.0 + 12.0
        }
    };
    (
        w,
        hdr_h + section_h(&box_node.section_a) + section_h(&box_node.section_b),
    )
}

fn compute_layers(n: usize, edges: &[StructEdge]) -> Vec<Vec<usize>> {
    let mut adj = vec![Vec::new(); n];
    let mut indeg = vec![0usize; n];
    for e in edges {
        if e.from != e.to {
            adj[e.from].push(e.to);
            indeg[e.to] += 1;
        }
    }
    let mut depth = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    if q.is_empty() && n > 0 {
        q.push_back(0);
    }
    let mut visited = vec![false; n];
    while let Some(u) = q.pop_front() {
        visited[u] = true;
        for &v in &adj[u] {
            if depth[v] < depth[u] + 1 && depth[u] < 10 {
                depth[v] = depth[u] + 1;
            }
            if indeg[v] > 0 {
                indeg[v] -= 1;
                if indeg[v] == 0 {
                    q.push_back(v);
                }
            }
        }
    }
    for i in 0..n {
        if !visited[i] {
            depth[i] = depth.iter().copied().max().unwrap_or(0);
        }
    }
    let max_d = depth.iter().copied().max().unwrap_or(0);
    let mut layers = vec![Vec::new(); max_d + 1];
    for (i, &d) in depth.iter().enumerate() {
        layers[d].push(i);
    }
    layers.into_iter().filter(|l| !l.is_empty()).collect()
}

fn emit_struct_edge(
    svg: &mut String,
    edge_labels: &mut String,
    edge: &StructEdge,
    pos: &[(f64, f64)],
    dims: &[(f64, f64)],
    pal: SvgPalette,
) {
    let ((x1, y1), (w1, h1)) = (pos[edge.from], dims[edge.from]);
    let ((x2, y2), (w2, h2)) = (pos[edge.to], dims[edge.to]);
    let (sx, sy, ex, ey) = if (y1 + h1 * 0.5 - (y2 + h2 * 0.5)).abs() < 8.0 {
        if x1 < x2 {
            (x1 + w1, y1 + h1 * 0.5, x2, y2 + h2 * 0.5)
        } else {
            (x1, y1 + h1 * 0.5, x2 + w2, y2 + h2 * 0.5)
        }
    } else if y1 < y2 {
        (x1 + w1 * 0.5, y1 + h1, x2 + w2 * 0.5, y2)
    } else {
        (x1 + w1 * 0.5, y1, x2 + w2 * 0.5, y2 + h2)
    };
    let dash = if edge.dashed {
        r#" stroke-dasharray="5 4""#
    } else {
        ""
    };
    let mk = if edge.marker.is_empty() {
        String::new()
    } else {
        format!(r#" marker-end="url(#{})""#, edge.marker)
    };
    let my = f64::midpoint(sy, ey);
    let _ = write!(
        svg,
        r#"<path d="M {sx:.1} {sy:.1} C {sx:.1} {my:.1}, {ex:.1} {my:.1}, {ex:.1} {ey:.1}" fill="none" stroke="{}" stroke-width="1.6"{dash}{mk}/>"#,
        pal.muted,
    );
    if !edge.label.is_empty() {
        let lx = f64::midpoint(sx, ex);
        let lw = usize_to_f64(edge.label.chars().count()) * 6.5 + 14.0;
        let _ = write!(
            edge_labels,
            r#"<rect x="{:.1}" y="{:.1}" width="{lw:.1}" height="19" rx="4" fill="{}" stroke="{}" stroke-width="1"/><text x="{lx:.1}" y="{:.1}" text-anchor="middle" font-size="11" fill="{}">{}</text>"#,
            lx - lw * 0.5,
            my - 9.5,
            pal.bg,
            pal.border,
            my + 3.5,
            pal.muted,
            xml_escape(&edge.label),
        );
    }
}

fn emit_struct_box(
    svg: &mut String,
    box_node: &StructBox,
    (x, y): (f64, f64),
    (w, h): (f64, f64),
    pal: SvgPalette,
) {
    let hdr_h = if box_node.stereotype.is_some() {
        44.0
    } else {
        32.0
    };
    let _ = write!(
        svg,
        r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1.5"/><rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{hdr_h:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1.5"/>"#,
        pal.surface, pal.border, pal.accent_soft, pal.accent,
    );
    if let Some(st) = &box_node.stereotype {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="10.5" fill="{}">{}</text><text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="13" font-weight="700" fill="{}">{}</text>"#,
            x + w * 0.5,
            y + 15.0,
            pal.muted,
            xml_escape(st),
            x + w * 0.5,
            y + 33.0,
            pal.text,
            xml_escape(&box_node.title),
        );
    } else {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="13" font-weight="700" fill="{}">{}</text>"#,
            x + w * 0.5,
            y + 20.5,
            pal.text,
            xml_escape(&box_node.title),
        );
    }
    let mut cy = y + hdr_h;
    for (si, section) in [&box_node.section_a, &box_node.section_b]
        .iter()
        .enumerate()
    {
        if section.is_empty() {
            continue;
        }
        if si == 1 && !box_node.section_a.is_empty() {
            let _ = write!(
                svg,
                r#"<line x1="{x:.1}" y1="{cy:.1}" x2="{:.1}" y2="{cy:.1}" stroke="{}" stroke-width="1"/>"#,
                x + w,
                pal.border,
            );
        }
        cy += 17.0;
        for item in *section {
            let _ = write!(
                svg,
                r#"<text x="{:.1}" y="{cy:.1}" font-size="11.5" font-family="ui-monospace,SFMono-Regular,Menlo,monospace" fill="{}">{}</text>"#,
                x + 11.0,
                pal.text,
                xml_escape(item),
            );
            cy += 18.0;
        }
        cy -= 5.0;
    }
}

fn render_struct_svg(
    boxes: &[StructBox],
    edges: &[StructEdge],
    pal: SvgPalette,
    aria: &str,
) -> Option<String> {
    if boxes.is_empty() {
        return None;
    }
    let dims: Vec<(f64, f64)> = boxes.iter().map(measure_box).collect();
    let layers = compute_layers(boxes.len(), edges);
    let (pad, gap_x, gap_y) = (28.0_f64, 40.0_f64, 62.0_f64);
    let row_widths: Vec<f64> = layers
        .iter()
        .map(|l| {
            l.iter().map(|&i| dims[i].0).sum::<f64>()
                + gap_x * usize_to_f64(l.len().saturating_sub(1))
        })
        .collect();
    let max_row_w = row_widths.iter().copied().fold(260.0_f64, f64::max);
    let total_w = max_row_w + pad * 2.0;

    let mut pos = vec![(0.0_f64, 0.0_f64); boxes.len()];
    let mut cur_y = pad;
    for (li, layer) in layers.iter().enumerate() {
        let row_h = layer.iter().map(|&i| dims[i].1).fold(36.0_f64, f64::max);
        let mut cur_x = pad + (max_row_w - row_widths[li]) * 0.5;
        for &i in layer {
            pos[i] = (cur_x, cur_y + (row_h - dims[i].1) * 0.5);
            cur_x += dims[i].0 + gap_x;
        }
        cur_y += row_h + gap_y;
    }
    let total_h = (cur_y - gap_y + pad).max(120.0);
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1400.0, 1400.0);
    let mut svg = String::with_capacity(4096);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="{aria}"><defs><marker id="m_arr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M 0 1 L 10 5 L 0 9 z" fill="{m}"/></marker><marker id="m_inh" viewBox="0 0 12 12" refX="11" refY="6" markerWidth="9" markerHeight="9" orient="auto"><path d="M 1 1 L 11 6 L 1 11 z" fill="{s}" stroke="{a}" stroke-width="1.5"/></marker><marker id="m_comp" viewBox="0 0 12 12" refX="11" refY="6" markerWidth="9" markerHeight="9" orient="auto"><path d="M 1 6 L 6 2 L 11 6 L 6 10 z" fill="{a}"/></marker><marker id="m_agg" viewBox="0 0 12 12" refX="11" refY="6" markerWidth="9" markerHeight="9" orient="auto"><path d="M 1 6 L 6 2 L 11 6 L 6 10 z" fill="{s}" stroke="{a}" stroke-width="1.5"/></marker></defs><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#,
        m = pal.muted,
        s = pal.surface,
        a = pal.accent,
    );
    let mut edge_labels = String::new();
    for edge in edges {
        emit_struct_edge(&mut svg, &mut edge_labels, edge, &pos, &dims, pal);
    }
    for (i, box_node) in boxes.iter().enumerate() {
        emit_struct_box(&mut svg, box_node, pos[i], dims[i], pal);
    }
    svg.push_str(&edge_labels);
    svg.push_str("</g></svg>");
    Some(svg)
}

/// Parses and renders a Mermaid `classDiagram` block to SVG.
#[must_use]
pub fn render_class_diagram_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let (boxes, edges) = parse_class_diagram(lines);
    render_struct_svg(&boxes, &edges, pal, "Mermaid class diagram")
}

/// Parses and renders a Mermaid `erDiagram` block to SVG.
#[must_use]
pub fn render_er_diagram_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let (boxes, edges) = parse_er_diagram(lines);
    render_struct_svg(&boxes, &edges, pal, "Mermaid entity relationship diagram")
}
