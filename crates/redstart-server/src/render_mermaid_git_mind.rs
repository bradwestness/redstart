use std::collections::HashMap;
use std::fmt::Write as _;

use crate::render_svg::{SvgPalette, scaled_svg_dims, truncate_label, usize_to_f64, xml_escape};

const MAX_GIT_BRANCHES: usize = 12;
const MAX_GIT_COMMITS: usize = 48;
const MAX_MINDMAP_NODES: usize = 64;

struct GitCommitNode {
    branch: usize,
    parents: Vec<usize>,
    label: String,
    tag: Option<String>,
    highlight: bool,
}

fn extract_quoted_attr(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}:");
    let pos = line.find(&needle)?;
    let rest = line[pos + needle.len()..].trim_start();
    if let Some(after_q) = rest.strip_prefix('"') {
        let end = after_q.find('"')?;
        Some(after_q[..end].to_owned())
    } else {
        let tok = rest.split_whitespace().next()?;
        Some(tok.trim_matches('"').to_owned())
    }
}

struct GitGraphState {
    branches: Vec<String>,
    branch_idx: HashMap<String, usize>,
    heads: Vec<Option<usize>>,
    commits: Vec<GitCommitNode>,
    by_id: HashMap<String, usize>,
    cur: usize,
}

impl GitGraphState {
    fn new() -> Self {
        Self {
            branches: vec!["main".to_owned()],
            branch_idx: HashMap::from([("main".to_owned(), 0usize)]),
            heads: vec![None],
            commits: Vec::new(),
            by_id: HashMap::new(),
            cur: 0,
        }
    }

    fn push_commit(
        &mut self,
        extra_parent: Option<usize>,
        label: String,
        tag: Option<String>,
        highlight: bool,
        id: Option<String>,
    ) {
        if self.commits.len() >= MAX_GIT_COMMITS {
            return;
        }
        let mut parents: Vec<usize> = self.heads[self.cur].into_iter().collect();
        if let Some(p2) = extra_parent
            && !parents.contains(&p2)
        {
            parents.push(p2);
        }
        let idx = self.commits.len();
        if let Some(id_str) = id {
            self.by_id.insert(id_str, idx);
        }
        self.commits.push(GitCommitNode {
            branch: self.cur,
            parents,
            label,
            tag,
            highlight,
        });
        self.heads[self.cur] = Some(idx);
    }
}

fn parse_git_graph(lines: &[&str]) -> (Vec<String>, Vec<GitCommitNode>) {
    let mut st = GitGraphState::new();
    for raw in lines {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("branch ") {
            let name = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('"');
            if !name.is_empty()
                && !st.branch_idx.contains_key(name)
                && st.branches.len() < MAX_GIT_BRANCHES
            {
                let bi = st.branches.len();
                st.branches.push(truncate_label(name, 16));
                st.branch_idx.insert(name.to_owned(), bi);
                st.heads.push(st.heads[st.cur]);
                st.cur = bi;
            }
        } else if let Some(rest) = line
            .strip_prefix("checkout ")
            .or_else(|| line.strip_prefix("switch "))
        {
            let name = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('"');
            if let Some(&bi) = st.branch_idx.get(name) {
                st.cur = bi;
            }
        } else if line == "commit" || line.starts_with("commit ") {
            let id = extract_quoted_attr(line, "id");
            let tag = extract_quoted_attr(line, "tag").map(|t| truncate_label(&t, 16));
            let label = truncate_label(id.as_deref().unwrap_or(""), 14);
            st.push_commit(None, label, tag, line.contains("HIGHLIGHT"), id);
        } else if let Some(rest) = line.strip_prefix("merge ") {
            let src = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('"');
            let p2 = st.branch_idx.get(src).and_then(|&bi| st.heads[bi]);
            let tag = extract_quoted_attr(line, "tag").map(|t| truncate_label(&t, 16));
            st.push_commit(
                p2,
                truncate_label(&format!("merge {src}"), 16),
                tag,
                false,
                None,
            );
        } else if let Some(rest) = line.strip_prefix("cherry-pick ") {
            let id = extract_quoted_attr(rest, "id").unwrap_or_default();
            let p2 = st.by_id.get(&id).copied();
            st.push_commit(
                p2,
                truncate_label(&format!("pick {id}"), 14),
                None,
                true,
                None,
            );
        }
    }
    (st.branches, st.commits)
}

/// Parses and renders a Mermaid `gitGraph` diagram block to SVG.
#[must_use]
pub fn render_git_graph_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let (branches, commits) = parse_git_graph(lines);
    if commits.is_empty() {
        return None;
    }
    let (label_w, step_x, lane_h, pad_t, pad_b) = (116.0_f64, 64.0_f64, 48.0_f64, 34.0_f64, 36.0);
    let total_w = (label_w + usize_to_f64(commits.len()) * step_x + 36.0).max(280.0);
    let total_h = pad_t + usize_to_f64(branches.len()) * lane_h + pad_b;
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1400.0, 900.0);
    let colors = pal.series_colors();
    let col_x = |i: usize| label_w + (usize_to_f64(i) + 0.5) * step_x;
    let lane_y = |b: usize| pad_t + (usize_to_f64(b) + 0.5) * lane_h;

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid git graph"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );

    for (bi, name) in branches.iter().enumerate() {
        let y = lane_y(bi);
        let color = colors[bi % colors.len()];
        let _ = write!(
            svg,
            r#"<line x1="{label_w:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{color}" stroke-opacity="0.26" stroke-width="2" stroke-dasharray="4 4"/><rect x="12" y="{:.1}" width="92" height="22" rx="11" fill="{color}" fill-opacity="0.18" stroke="{color}" stroke-width="1.2"/><text x="58" y="{:.1}" text-anchor="middle" font-size="11" font-weight="600" fill="{}">{}</text>"#,
            total_w - 20.0,
            y - 11.0,
            y + 4.0,
            pal.text,
            xml_escape(name),
        );
    }

    for (ci, c) in commits.iter().enumerate() {
        let (x2, y2) = (col_x(ci), lane_y(c.branch));
        let color = colors[c.branch % colors.len()];
        for &pi in &c.parents {
            let (x1, y1) = (col_x(pi), lane_y(commits[pi].branch));
            let mx = f64::midpoint(x1, x2);
            let _ = write!(
                svg,
                r#"<path d="M {x1:.1} {y1:.1} C {mx:.1} {y1:.1}, {mx:.1} {y2:.1}, {x2:.1} {y2:.1}" fill="none" stroke="{color}" stroke-width="2.4"/>"#
            );
        }
    }

    for (ci, c) in commits.iter().enumerate() {
        let (cx, cy) = (col_x(ci), lane_y(c.branch));
        let color = colors[c.branch % colors.len()];
        if c.highlight {
            let _ = write!(
                svg,
                r#"<rect x="{:.1}" y="{:.1}" width="14" height="14" rx="3" fill="{color}" stroke="{}" stroke-width="2"/>"#,
                cx - 7.0,
                cy - 7.0,
                pal.bg,
            );
        } else {
            let _ = write!(
                svg,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="7" fill="{color}" stroke="{}" stroke-width="2"/>"#,
                pal.bg,
            );
        }
        if !c.label.is_empty() {
            let _ = write!(
                svg,
                r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="10.5" fill="{}">{}</text>"#,
                cy + 20.0,
                pal.muted,
                xml_escape(&c.label),
            );
        }
        if let Some(tag) = &c.tag {
            let tw = usize_to_f64(tag.chars().count()) * 6.4 + 12.0;
            let _ = write!(
                svg,
                r#"<rect x="{:.1}" y="{:.1}" width="{tw:.1}" height="17" rx="4" fill="{}" stroke="{color}" stroke-width="1"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="10" font-weight="600" fill="{color}">{}</text>"#,
                cx - tw * 0.5,
                cy - 28.0,
                pal.surface,
                cy - 16.0,
                xml_escape(tag),
            );
        }
    }
    svg.push_str("</g></svg>");
    Some(svg)
}

struct MindNode {
    label: String,
    depth: usize,
    children: Vec<usize>,
    branch_color_idx: usize,
    width: f64,
    x: f64,
    y: f64,
}

fn clean_mindmap_label(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("root")
        && (rest.starts_with('(') || rest.starts_with('[') || rest.starts_with('{'))
    {
        s = rest;
    }
    for (open, close) in [
        ("((", "))"),
        ("))", "(("),
        ("{{", "}}"),
        ("(", ")"),
        ("[", "]"),
        (")", "("),
    ] {
        if let Some(inner) = s.strip_prefix(open).and_then(|r| r.strip_suffix(close)) {
            s = inner.trim();
            break;
        }
    }
    truncate_label(s.trim_matches('"'), 28)
}

fn parse_mindmap(raw_lines: &[&str]) -> Vec<MindNode> {
    let mut nodes: Vec<MindNode> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();

    for raw in raw_lines {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("%%")
            || trimmed.starts_with("::icon(")
            || trimmed.starts_with(":::")
        {
            continue;
        }
        if nodes.len() >= MAX_MINDMAP_NODES {
            break;
        }
        let indent = raw
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();
        let label = clean_mindmap_label(trimmed);
        if label.is_empty() {
            continue;
        }
        while let Some(&(top_indent, _)) = stack.last() {
            if top_indent >= indent {
                stack.pop();
            } else {
                break;
            }
        }
        let idx = nodes.len();
        let depth = stack.len();
        let width = (usize_to_f64(label.chars().count()) * 7.6 + 26.0).clamp(76.0, 220.0);
        let branch_color_idx = if let Some(&(_, parent_idx)) = stack.last() {
            let ci = if parent_idx == 0 {
                nodes[0].children.len()
            } else {
                nodes[parent_idx].branch_color_idx
            };
            nodes[parent_idx].children.push(idx);
            ci
        } else {
            0
        };
        nodes.push(MindNode {
            label,
            depth,
            children: Vec::new(),
            branch_color_idx,
            width,
            x: 0.0,
            y: 0.0,
        });
        stack.push((indent, idx));
    }
    nodes
}

fn layout_mind_subtree(
    nodes: &mut [MindNode],
    idx: usize,
    depth_xs: &[f64],
    next_leaf_y: &mut f64,
) -> f64 {
    let children = nodes[idx].children.clone();
    let y = if children.is_empty() {
        let cur = *next_leaf_y;
        *next_leaf_y += 42.0;
        cur
    } else {
        let mut first = f64::INFINITY;
        let mut last = f64::NEG_INFINITY;
        for c in children {
            let cy = layout_mind_subtree(nodes, c, depth_xs, next_leaf_y);
            first = first.min(cy);
            last = last.max(cy);
        }
        f64::midpoint(first, last)
    };
    nodes[idx].x = depth_xs[nodes[idx].depth];
    nodes[idx].y = y;
    y
}

/// Parses and renders a Mermaid `mindmap` block (receiving untrimmed lines for indentation) to SVG.
#[must_use]
pub fn render_mindmap_svg(raw_lines: &[&str], pal: SvgPalette) -> Option<String> {
    let mut nodes = parse_mindmap(raw_lines);
    if nodes.is_empty() {
        return None;
    }
    let max_depth = nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    let mut col_w = vec![0.0_f64; max_depth + 1];
    for n in &nodes {
        col_w[n.depth] = col_w[n.depth].max(n.width);
    }
    let mut depth_xs = vec![28.0_f64; max_depth + 1];
    for d in 1..=max_depth {
        depth_xs[d] = depth_xs[d - 1] + col_w[d - 1] + 54.0;
    }
    let mut next_y = 40.0_f64;
    for i in 0..nodes.len() {
        if nodes[i].depth == 0 {
            let _ = layout_mind_subtree(&mut nodes, i, &depth_xs, &mut next_y);
        }
    }

    let total_w = (depth_xs[max_depth] + col_w[max_depth] + 28.0).max(260.0);
    let total_h = (next_y + 12.0).max(110.0);
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1400.0, 1200.0);
    let colors = pal.series_colors();

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid mindmap diagram"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    for p in &nodes {
        for &ci in &p.children {
            let c = &nodes[ci];
            let color = colors[c.branch_color_idx % colors.len()];
            let (sx, sy, ex, ey) = (p.x + p.width, p.y, c.x, c.y);
            let mx = f64::midpoint(sx, ex);
            let _ = write!(
                svg,
                r#"<path d="M {sx:.1} {sy:.1} C {mx:.1} {sy:.1}, {mx:.1} {ey:.1}, {ex:.1} {ey:.1}" fill="none" stroke="{color}" stroke-width="2" stroke-opacity="0.82"/>"#
            );
        }
    }
    for (i, n) in nodes.iter().enumerate() {
        let color = colors[n.branch_color_idx % colors.len()];
        let (fill, stroke, rx) = if i == 0 {
            (pal.accent_soft, pal.accent, "16")
        } else if n.depth == 1 {
            (pal.surface, color, "14")
        } else {
            (pal.surface, pal.border, "8")
        };
        let _ = write!(
            svg,
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="30" rx="{rx}" fill="{fill}" stroke="{stroke}" stroke-width="1.6"/><text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="12" font-weight="{}" fill="{}">{}</text>"#,
            n.x,
            n.y - 15.0,
            n.width,
            n.x + n.width * 0.5,
            n.y + 4.0,
            if i == 0 { "700" } else { "500" },
            pal.text,
            xml_escape(&n.label),
        );
    }
    svg.push_str("</g></svg>");
    Some(svg)
}
