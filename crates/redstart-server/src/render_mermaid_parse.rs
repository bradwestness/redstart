use std::collections::HashMap;

use crate::render_svg::truncate_label;

const MAX_DIAGRAM_NODES: usize = 64;
const MAX_DIAGRAM_EDGES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeShape {
    Rect,
    Rounded,
    Pill,
    Diamond,
    Circle,
    Database,
}

#[derive(Debug, Clone)]
pub(crate) struct FlowNode {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) shape: NodeShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EdgeStyle {
    Solid,
    Dashed,
    Thick,
}

#[derive(Debug, Clone)]
pub(crate) struct FlowEdge {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) label: String,
    pub(crate) style: EdgeStyle,
}

pub(crate) struct ParsedFlowGraph {
    pub(crate) nodes: Vec<FlowNode>,
    pub(crate) node_map: HashMap<String, usize>,
    pub(crate) edges: Vec<FlowEdge>,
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
                    label: truncate_label(&strip_quotes(inner), 64),
                    shape,
                });
            }
        }
    }
    let id = t.split_whitespace().next()?;
    (!id.is_empty()).then(|| FlowNode {
        id: id.to_owned(),
        label: truncate_label(id, 64),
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

pub(crate) fn parse_flow_graph(lines: &[&str], is_state: bool) -> ParsedFlowGraph {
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
                    label: truncate_label(&label, 48),
                    style,
                });
            }
        } else if let Some(single) = parse_node_token(line, is_state) {
            upsert_node(&mut nodes, &mut node_map, single);
        }
    }
    ParsedFlowGraph {
        nodes,
        node_map,
        edges,
    }
}
