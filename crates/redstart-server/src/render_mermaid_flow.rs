use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

use crate::render_mermaid_parse::{EdgeStyle, FlowEdge, FlowNode, NodeShape, parse_flow_graph};
use crate::render_svg::{SvgPalette, scaled_svg_dims, usize_to_f64, xml_escape};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowDir {
    Td,
    Lr,
}

struct FlowLayout {
    centers: Vec<(f64, f64)>,
    sizes: Vec<(f64, f64)>,
    width: f64,
    height: f64,
}

/// Parses and renders Mermaid `flowchart`, `graph`, and `stateDiagram` blocks to SVG.
/// When `max_width` indicates a narrow viewport (e.g. phone portrait) and a horizontal `LR`
/// chart would render much wider than the screen, automatically flips to vertical `TD` layout.
#[must_use]
pub fn render_mermaid_flow_svg(
    header: &str,
    lines: &[&str],
    pal: SvgPalette,
    max_width: Option<u32>,
) -> Option<String> {
    let (dir, is_state) = if header.starts_with("flowchart") || header.starts_with("graph") {
        let d = if header.ends_with("LR") || header.ends_with("RL") {
            FlowDir::Lr
        } else {
            FlowDir::Td
        };
        (d, false)
    } else if header.starts_with("stateDiagram") {
        (FlowDir::Td, true)
    } else {
        return None;
    };
    let graph = parse_flow_graph(lines, is_state);
    (!graph.nodes.is_empty()).then(|| {
        emit_flow_svg(
            &graph.nodes,
            &graph.node_map,
            &graph.edges,
            dir,
            pal,
            max_width,
        )
    })
}

fn assign_layers(
    nodes: &[FlowNode],
    node_map: &HashMap<String, usize>,
    edges: &[FlowEdge],
) -> Vec<usize> {
    let n = nodes.len();
    let mut in_degree = vec![0usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        if let (Some(&u), Some(&v)) = (node_map.get(&e.from), node_map.get(&e.to))
            && u != v
        {
            adj[u].push(v);
            in_degree[v] += 1;
        }
    }
    let mut layers = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();
    if q.is_empty() {
        q.push_back(0);
    }
    let mut visited = HashSet::new();
    for seed in 0..n {
        if q.is_empty() && !visited.contains(&seed) {
            q.push_back(seed);
        }
        while let Some(u) = q.pop_front() {
            if !visited.insert(u) {
                continue;
            }
            for &v in &adj[u] {
                if layers[v] <= layers[u] && layers[u] + 1 < n {
                    layers[v] = layers[u] + 1;
                }
                in_degree[v] = in_degree[v].saturating_sub(1);
                if in_degree[v] == 0 {
                    q.push_back(v);
                }
            }
        }
    }
    layers
}

fn measure_node_size(node: &FlowNode) -> (f64, f64) {
    let chars = usize_to_f64(node.label.chars().count());
    match node.shape {
        NodeShape::Circle if node.label == "●" => (26.0, 26.0),
        NodeShape::Circle => {
            let d = (chars * 8.5 + 28.0).clamp(48.0, 120.0);
            (d, d)
        }
        NodeShape::Diamond => ((chars * 8.5 + 54.0).clamp(96.0, 220.0), 56.0),
        _ => ((chars * 8.2 + 34.0).clamp(84.0, 240.0), 42.0),
    }
}

fn edge_label_box_width(label: &str) -> f64 {
    (usize_to_f64(label.chars().count()) * 7.2 + 22.0).max(32.0)
}

fn compute_layout(
    nodes: &[FlowNode],
    node_map: &HashMap<String, usize>,
    edges: &[FlowEdge],
    dir: FlowDir,
) -> FlowLayout {
    let layers = assign_layers(nodes, node_map, edges);
    let max_layer = layers.iter().copied().max().unwrap_or(0);
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); max_layer + 1];
    for (idx, &layer) in layers.iter().enumerate() {
        buckets[layer].push(idx);
    }
    let sizes: Vec<(f64, f64)> = nodes.iter().map(measure_node_size).collect();
    let has_labels = edges.iter().any(|e| !e.label.is_empty());
    let gap_cross = match (dir, has_labels) {
        (FlowDir::Td, true) => 56.0,
        (FlowDir::Lr, true) => 42.0,
        _ => 28.0,
    };
    let (base_gap_main, pad) = (68.0, 26.0);
    let mut layer_gaps = vec![base_gap_main; max_layer + 1];
    for e in edges {
        if e.label.is_empty() {
            continue;
        }
        if let (Some(&u), Some(&v)) = (node_map.get(&e.from), node_map.get(&e.to)) {
            let (lo, hi) = (layers[u].min(layers[v]), layers[u].max(layers[v]));
            if hi > lo {
                let needed = if dir == FlowDir::Lr {
                    edge_label_box_width(&e.label) + 38.0
                } else {
                    82.0
                };
                let span_layers = usize_to_f64(hi - lo);
                let per_gap = (needed / span_layers).max(base_gap_main);
                for g in &mut layer_gaps[lo..hi] {
                    *g = g.max(per_gap);
                }
            }
        }
    }
    let cross_of = |sz: (f64, f64)| if dir == FlowDir::Td { sz.0 } else { sz.1 };
    let main_of = |sz: (f64, f64)| if dir == FlowDir::Td { sz.1 } else { sz.0 };
    let bucket_totals: Vec<f64> = buckets
        .iter()
        .map(|b| {
            let sum: f64 = b.iter().map(|&i| cross_of(sizes[i])).sum();
            sum + gap_cross * usize_to_f64(b.len().saturating_sub(1))
        })
        .collect();
    let max_cross = bucket_totals.iter().copied().fold(0.0_f64, f64::max);
    let mut centers = vec![(0.0_f64, 0.0_f64); nodes.len()];
    let mut cursor_main = pad;
    for (layer_idx, bucket) in buckets.iter().enumerate() {
        let depth = bucket
            .iter()
            .map(|&i| main_of(sizes[i]))
            .fold(40.0_f64, f64::max);
        let mut cross = pad + (max_cross - bucket_totals[layer_idx]) * 0.5;
        for &i in bucket {
            let (w, h) = sizes[i];
            if dir == FlowDir::Td {
                centers[i] = (cross + w * 0.5, cursor_main + depth * 0.5);
                cross += w + gap_cross;
            } else {
                centers[i] = (cursor_main + depth * 0.5, cross + h * 0.5);
                cross += h + gap_cross;
            }
        }
        cursor_main += depth
            + if layer_idx < max_layer {
                layer_gaps[layer_idx]
            } else {
                0.0
            };
    }
    let (span_main, span_cross) = (cursor_main + pad, max_cross + pad * 2.0);
    let (width, height) = if dir == FlowDir::Td {
        (span_cross.max(200.0), span_main.max(120.0))
    } else {
        (span_main.max(200.0), span_cross.max(120.0))
    };
    FlowLayout {
        centers,
        sizes,
        width,
        height,
    }
}

fn edge_endpoints(layout: &FlowLayout, u: usize, v: usize, dir: FlowDir) -> (f64, f64, f64, f64) {
    let ((x1, y1), (x2, y2)) = (layout.centers[u], layout.centers[v]);
    let ((uw, uh), (vw, vh)) = (layout.sizes[u], layout.sizes[v]);
    if dir == FlowDir::Td {
        if y2 >= y1 {
            (x1, y1 + uh * 0.5, x2, y2 - vh * 0.5 - 2.0)
        } else {
            (x1, y1 - uh * 0.5, x2, y2 + vh * 0.5 + 2.0)
        }
    } else if x2 >= x1 {
        (x1 + uw * 0.5, y1, x2 - vw * 0.5 - 2.0, y2)
    } else {
        (x1 - uw * 0.5, y1, x2 + vw * 0.5 + 2.0, y2)
    }
}

type CubicBezier = [(f64, f64); 4];

fn cubic_bezier_pt(pts: CubicBezier, t: f64) -> (f64, f64) {
    let [p0, p1, p2, p3] = pts;
    let inv = 1.0 - t;
    let c0 = inv * inv * inv;
    let c1 = 3.0 * inv * inv * t;
    let c2 = 3.0 * inv * t * t;
    let c3 = t * t * t;
    (
        c0 * p0.0 + c1 * p1.0 + c2 * p2.0 + c3 * p3.0,
        c0 * p0.1 + c1 * p1.1 + c2 * p2.1 + c3 * p3.1,
    )
}

fn edge_bezier(layout: &FlowLayout, u: usize, v: usize, dir: FlowDir) -> CubicBezier {
    let (sx, sy, ex, ey) = edge_endpoints(layout, u, v, dir);
    let (c1, c2) = if dir == FlowDir::Td {
        let my = f64::midpoint(sy, ey);
        ((sx, my), (ex, my))
    } else {
        let mx = f64::midpoint(sx, ex);
        ((mx, sy), (mx, ey))
    };
    [(sx, sy), c1, c2, (ex, ey)]
}

fn emit_flow_edge_path(
    svg: &mut String,
    e: &FlowEdge,
    layout: &FlowLayout,
    u: usize,
    v: usize,
    dir: FlowDir,
    pal: SvgPalette,
) {
    let [(sx, sy), (cx1, cy1), (cx2, cy2), (ex, ey)] = edge_bezier(layout, u, v, dir);
    let (stroke_w, dash) = match e.style {
        EdgeStyle::Thick => ("2.4", ""),
        EdgeStyle::Dashed => ("1.5", r#" stroke-dasharray="5 4""#),
        EdgeStyle::Solid => ("1.5", ""),
    };
    let _ = write!(
        svg,
        r#"<path d="M {sx:.1} {sy:.1} C {cx1:.1} {cy1:.1}, {cx2:.1} {cy2:.1}, {ex:.1} {ey:.1}" fill="none" stroke="{}" stroke-width="{stroke_w}"{dash} marker-end="url(#arr)"/>"#,
        pal.muted
    );
}

fn emit_flow_edge_labels(
    svg: &mut String,
    edges: &[FlowEdge],
    node_map: &HashMap<String, usize>,
    layout: &FlowLayout,
    dir: FlowDir,
    pal: SvgPalette,
) {
    let mut placed: Vec<(f64, f64, f64, f64)> = Vec::new();
    let lh = 22.0_f64;
    for e in edges {
        if e.label.is_empty() {
            continue;
        }
        let (Some(&u), Some(&v)) = (node_map.get(&e.from), node_map.get(&e.to)) else {
            continue;
        };
        let bez = edge_bezier(layout, u, v, dir);
        let is_forked = if dir == FlowDir::Td {
            (bez[3].0 - bez[0].0).abs() > 2.0
        } else {
            (bez[3].1 - bez[0].1).abs() > 2.0
        };
        let t = if is_forked { 0.64 } else { 0.5 };
        let (mut lx, mut ly) = cubic_bezier_pt(bez, t);
        let lw = edge_label_box_width(&e.label);
        for _ in 0..8 {
            let hit = placed.iter().find(|&&(px, py, pw, ph)| {
                (lx - px).abs() < f64::midpoint(lw, pw) + 8.0
                    && (ly - py).abs() < f64::midpoint(lh, ph) + 4.0
            });
            let Some(&(px, py, pw, ph)) = hit else { break };
            if dir == FlowDir::Td {
                let push = f64::midpoint(lw, pw) + 10.0 - (lx - px).abs();
                if lx >= px {
                    lx += push;
                } else {
                    lx -= push;
                }
            } else {
                let push = f64::midpoint(lh, ph) + 6.0 - (ly - py).abs();
                if ly >= py {
                    ly += push;
                } else {
                    ly -= push;
                }
            }
        }
        let half_w = lw * 0.5;
        lx = lx.clamp(
            half_w + 6.0,
            (layout.width - half_w - 6.0).max(half_w + 6.0),
        );
        placed.push((lx, ly, lw, lh));
        let _ = write!(
            svg,
            r#"<rect x="{:.1}" y="{:.1}" width="{lw:.1}" height="{lh:.0}" rx="6" fill="{}" stroke="{}" stroke-width="1"/><text x="{lx:.1}" y="{:.1}" text-anchor="middle" font-size="11.5" fill="{}">{}</text>"#,
            lx - half_w,
            ly - lh * 0.5,
            pal.bg,
            pal.border,
            ly + 4.0,
            pal.text,
            xml_escape(&e.label)
        );
    }
}

fn emit_flow_node(
    svg: &mut String,
    node: &FlowNode,
    center: (f64, f64),
    size: (f64, f64),
    is_accent: bool,
    pal: SvgPalette,
) {
    let ((cx, cy), (w, h)) = (center, size);
    let (x, y) = (cx - w * 0.5, cy - h * 0.5);
    let is_dot = node.shape == NodeShape::Circle && node.label == "●";
    let stroke = if is_accent { pal.accent } else { pal.border };
    let fill = if is_dot {
        pal.accent
    } else if is_accent {
        pal.accent_soft
    } else {
        pal.surface
    };
    let attrs = format!(r#"fill="{fill}" stroke="{stroke}" stroke-width="1.5""#);
    match node.shape {
        NodeShape::Diamond => {
            let (rx, by) = (x + w, y + h);
            let _ = write!(
                svg,
                r#"<polygon points="{cx:.1},{y:.1} {rx:.1},{cy:.1} {cx:.1},{by:.1} {x:.1},{cy:.1}" {attrs}/>"#
            );
        }
        NodeShape::Circle => {
            let radius = w.min(h) * 0.5;
            let _ = write!(
                svg,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{radius:.1}" {attrs}/>"#
            );
        }
        NodeShape::Pill | NodeShape::Database | NodeShape::Rounded | NodeShape::Rect => {
            let rx = match node.shape {
                NodeShape::Pill => h * 0.5,
                NodeShape::Database | NodeShape::Rounded => 10.0,
                _ => 6.0,
            };
            let _ = write!(
                svg,
                r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{rx:.1}" {attrs}/>"#
            );
            if node.shape == NodeShape::Database {
                let (ey, erx) = (y + 6.0, w * 0.5);
                let _ = write!(
                    svg,
                    r#"<ellipse cx="{cx:.1}" cy="{ey:.1}" rx="{erx:.1}" ry="6" fill="{fill}" stroke="{stroke}" stroke-width="1.2"/>"#
                );
            }
        }
    }
    if !is_dot {
        let ty = cy + 4.5;
        let lbl = xml_escape(&node.label);
        let _ = write!(
            svg,
            r#"<text x="{cx:.1}" y="{ty:.1}" text-anchor="middle" font-size="13" font-weight="500" fill="{}">{lbl}</text>"#,
            pal.text
        );
    }
}

fn emit_flow_svg(
    nodes: &[FlowNode],
    node_map: &HashMap<String, usize>,
    edges: &[FlowEdge],
    requested_dir: FlowDir,
    pal: SvgPalette,
    max_width: Option<u32>,
) -> String {
    let mut dir = requested_dir;
    let mut layout = compute_layout(nodes, node_map, edges, dir);
    if dir == FlowDir::Lr
        && let Some(mw) = max_width
        && layout.width > f64::from(mw) * 1.25
    {
        let td = compute_layout(nodes, node_map, edges, FlowDir::Td);
        if td.width < layout.width * 0.85 {
            dir = FlowDir::Td;
            layout = td;
        }
    }
    let (dw, dh, vbw, vbh) = scaled_svg_dims(layout.width, layout.height, 1400.0, 1200.0);
    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid diagram"><defs><marker id="arr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M 0 1 L 10 5 L 0 9 z" fill="{muted}"/></marker></defs><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#,
        muted = pal.muted,
    );
    for e in edges {
        if let (Some(&u), Some(&v)) = (node_map.get(&e.from), node_map.get(&e.to)) {
            emit_flow_edge_path(&mut svg, e, &layout, u, v, dir, pal);
        }
    }
    for (i, node) in nodes.iter().enumerate() {
        emit_flow_node(
            &mut svg,
            node,
            layout.centers[i],
            layout.sizes[i],
            i == 0 || node.shape == NodeShape::Diamond,
            pal,
        );
    }
    emit_flow_edge_labels(&mut svg, edges, node_map, &layout, dir, pal);
    svg.push_str("</g></svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forked_td_edge_labels_do_not_overlap() {
        let svg = render_mermaid_flow_svg(
            "flowchart LR",
            &[
                "MD[Markdown Fence] -->|POST /api/render/svg| Host(Rust SVG Engine)",
                "Host -->|image/svg+xml| Web([Web UI img])",
                "Host -->|image/svg+xml| Phone([Android SVG])",
            ],
            SvgPalette::for_theme(true),
            Some(360),
        )
        .expect("forked td svg");
        // Extract all label pill rects (`height="22"`) and confirm none overlap.
        let mut rects: Vec<(f64, f64, f64)> = Vec::new();
        for part in svg.split("<rect ").skip(1) {
            if !part.contains(r#"height="22""#) {
                continue;
            }
            let grab = |attr: &str| -> f64 {
                let pat = format!(r#"{attr}=""#);
                let after = part.split(&pat).nth(1).expect("attr");
                after.split('"').next().expect("val").parse().expect("f64")
            };
            rects.push((grab("x"), grab("y"), grab("width")));
        }
        assert_eq!(rects.len(), 3);
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let (x1, y1, w1) = rects[i];
                let (x2, y2, w2) = rects[j];
                let overlap_x = x1 < x2 + w2 && x2 < x1 + w1;
                let overlap_y = (y1 - y2).abs() < 22.0;
                assert!(!(overlap_x && overlap_y), "overlapping labels: {rects:?}");
            }
        }
    }
}
