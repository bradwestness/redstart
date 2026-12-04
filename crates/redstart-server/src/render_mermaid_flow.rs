use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

use crate::render_svg::{SvgPalette, ceil_px, usize_to_f64, xml_escape};

const MAX_DIAGRAM_NODES: usize = 64;
const MAX_DIAGRAM_EDGES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeShape {
    Rect,
    Rounded,
    Pill,
    Diamond,
    Circle,
    Database,
}

#[derive(Debug, Clone)]
struct FlowNode {
    id: String,
    label: String,
    shape: NodeShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeStyle {
    Solid,
    Dashed,
    Thick,
}

#[derive(Debug, Clone)]
struct FlowEdge {
    from: String,
    to: String,
    label: String,
    style: EdgeStyle,
}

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
#[must_use]
pub fn render_mermaid_flow_svg(header: &str, lines: &[&str], pal: SvgPalette) -> Option<String> {
    if header.starts_with("flowchart") || header.starts_with("graph") {
        let dir = if header.ends_with("LR") || header.ends_with("RL") {
            FlowDir::Lr
        } else {
            FlowDir::Td
        };
        return parse_and_render_flow(lines, dir, false, pal);
    }
    if header.starts_with("stateDiagram") {
        return parse_and_render_flow(lines, FlowDir::Td, true, pal);
    }
    None
}

fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    t.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| t.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
        .unwrap_or(t)
        .to_owned()
}

fn parse_node_token(raw: &str, is_state: bool) -> Option<FlowNode> {
    let t = raw.trim().trim_end_matches(';').trim();
    if t.is_empty() {
        return None;
    }
    if is_state && t == "[*]" {
        return Some(FlowNode {
            id: "__star__".to_owned(),
            label: "●".to_owned(),
            shape: NodeShape::Circle,
        });
    }
    let patterns: &[(&str, &str, NodeShape)] = &[
        ("([", "])", NodeShape::Pill),
        ("[(", ")]", NodeShape::Database),
        ("((", "))", NodeShape::Circle),
        ("[", "]", NodeShape::Rect),
        ("(", ")", NodeShape::Rounded),
        ("{", "}", NodeShape::Diamond),
    ];
    for &(open, close, shape) in patterns {
        if let Some(open_idx) = t.find(open)
            && t.ends_with(close)
            && open_idx + open.len() <= t.len() - close.len()
        {
            let id = t[..open_idx].trim();
            if !id.is_empty() && !id.contains(' ') {
                let inner = &t[open_idx + open.len()..t.len() - close.len()];
                return Some(FlowNode {
                    id: id.to_owned(),
                    label: strip_quotes(inner),
                    shape,
                });
            }
        }
    }
    let id = t.split_whitespace().next()?;
    (!id.is_empty()).then(|| FlowNode {
        id: id.to_owned(),
        label: id.to_owned(),
        shape: if is_state {
            NodeShape::Rounded
        } else {
            NodeShape::Rect
        },
    })
}

fn split_flow_edge(line: &str) -> Option<(&str, &str, String, EdgeStyle)> {
    let arrows: &[(&str, EdgeStyle)] = &[
        ("-.->", EdgeStyle::Dashed),
        ("==>", EdgeStyle::Thick),
        ("-->", EdgeStyle::Solid),
        ("---", EdgeStyle::Solid),
    ];
    for &(arrow, style) in arrows {
        if let Some(pos) = line.find(arrow) {
            let lhs = line[..pos].trim();
            let rhs_full = line[pos + arrow.len()..].trim();
            if let Some(rest) = rhs_full.strip_prefix('|')
                && let Some(end_pipe) = rest.find('|')
            {
                let label = strip_quotes(&rest[..end_pipe]);
                return Some((lhs, rest[end_pipe + 1..].trim(), label, style));
            }
            if let Some(dash_pos) = lhs.find(" -- ") {
                let label = strip_quotes(&lhs[dash_pos + 4..]);
                return Some((lhs[..dash_pos].trim(), rhs_full, label, style));
            }
            return Some((lhs, rhs_full, String::new(), style));
        }
    }
    None
}

fn upsert_node(nodes: &mut Vec<FlowNode>, node_map: &mut HashMap<String, usize>, node: FlowNode) {
    if let Some(&idx) = node_map.get(&node.id) {
        if nodes[idx].label == nodes[idx].id && node.label != node.id {
            nodes[idx] = node;
        }
    } else if nodes.len() < MAX_DIAGRAM_NODES {
        node_map.insert(node.id.clone(), nodes.len());
        nodes.push(node);
    }
}

fn parse_and_render_flow(
    lines: &[&str],
    dir: FlowDir,
    is_state: bool,
    pal: SvgPalette,
) -> Option<String> {
    let mut nodes: Vec<FlowNode> = Vec::new();
    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();
    let mut star_counter = 0usize;

    for raw_line in lines {
        let line = raw_line.trim().trim_end_matches(';').trim();
        let skip = line.is_empty()
            || line == "end"
            || ["subgraph ", "style ", "classDef ", "class ", "direction "]
                .iter()
                .any(|p| line.starts_with(p));
        if skip {
            continue;
        }
        if let Some((lhs, rhs_raw, mut label, style)) = split_flow_edge(line) {
            let (rhs, colon_lbl) = if is_state && label.is_empty() {
                rhs_raw
                    .split_once(':')
                    .map_or((rhs_raw, String::new()), |(r, l)| {
                        (r.trim(), l.trim().to_owned())
                    })
            } else {
                (rhs_raw, String::new())
            };
            if label.is_empty() {
                label = colon_lbl;
            }
            let (Some(mut from_n), Some(mut to_n)) = (
                parse_node_token(lhs, is_state),
                parse_node_token(rhs, is_state),
            ) else {
                continue;
            };
            if from_n.id == "__star__" {
                star_counter += 1;
                from_n.id = format!("__start_{star_counter}");
            }
            if to_n.id == "__star__" {
                star_counter += 1;
                to_n.id = format!("__end_{star_counter}");
            }
            let (from_id, to_id) = (from_n.id.clone(), to_n.id.clone());
            upsert_node(&mut nodes, &mut node_map, from_n);
            upsert_node(&mut nodes, &mut node_map, to_n);
            if edges.len() < MAX_DIAGRAM_EDGES {
                edges.push(FlowEdge {
                    from: from_id,
                    to: to_id,
                    label,
                    style,
                });
            }
        } else if let Some(single) = parse_node_token(line, is_state) {
            upsert_node(&mut nodes, &mut node_map, single);
        }
    }
    (!nodes.is_empty()).then(|| emit_flow_svg(&nodes, &node_map, &edges, dir, pal))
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
    let (gap_main, gap_cross, pad) = (64.0, 28.0, 24.0);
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
        cursor_main += depth + gap_main;
    }
    let (span_main, span_cross) = (cursor_main - gap_main + pad, max_cross + pad * 2.0);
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

fn emit_flow_edge(
    svg: &mut String,
    e: &FlowEdge,
    layout: &FlowLayout,
    u: usize,
    v: usize,
    dir: FlowDir,
    pal: SvgPalette,
) {
    let ((x1, y1), (x2, y2)) = (layout.centers[u], layout.centers[v]);
    let ((uw, uh), (vw, vh)) = (layout.sizes[u], layout.sizes[v]);
    let (sx, sy, ex, ey) = if dir == FlowDir::Td {
        if y2 >= y1 {
            (x1, y1 + uh * 0.5, x2, y2 - vh * 0.5 - 2.0)
        } else {
            (x1, y1 - uh * 0.5, x2, y2 + vh * 0.5 + 2.0)
        }
    } else if x2 >= x1 {
        (x1 + uw * 0.5, y1, x2 - vw * 0.5 - 2.0, y2)
    } else {
        (x1 - uw * 0.5, y1, x2 + vw * 0.5 + 2.0, y2)
    };
    let (cx1, cy1, cx2, cy2) = if dir == FlowDir::Td {
        let my = f64::midpoint(sy, ey);
        (sx, my, ex, my)
    } else {
        let mx = f64::midpoint(sx, ex);
        (mx, sy, mx, ey)
    };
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
    if !e.label.is_empty() {
        let (lx, ly) = (f64::midpoint(sx, ex), f64::midpoint(sy, ey));
        let lw = (usize_to_f64(e.label.chars().count()) * 6.8 + 14.0).max(28.0);
        let _ = write!(
            svg,
            r#"<rect x="{:.1}" y="{:.1}" width="{lw:.1}" height="20" rx="5" fill="{}" stroke="{}" stroke-width="1"/><text x="{lx:.1}" y="{:.1}" text-anchor="middle" font-size="11.5" fill="{}">{}</text>"#,
            lx - lw * 0.5,
            ly - 10.0,
            pal.bg,
            pal.border,
            ly + 4.0,
            pal.muted,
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
    dir: FlowDir,
    pal: SvgPalette,
) -> String {
    let layout = compute_layout(nodes, node_map, edges, dir);
    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="Mermaid diagram"><defs><marker id="arr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 1 L 10 5 L 0 9 z" fill="{muted}"/></marker></defs><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#,
        w = ceil_px(layout.width),
        h = ceil_px(layout.height),
        muted = pal.muted,
    );
    for e in edges {
        if let (Some(&u), Some(&v)) = (node_map.get(&e.from), node_map.get(&e.to)) {
            emit_flow_edge(&mut svg, e, &layout, u, v, dir, pal);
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
    svg.push_str("</g></svg>");
    svg
}
