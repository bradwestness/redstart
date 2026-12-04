use std::collections::HashMap;

use crate::render_svg::truncate_label;

const MAX_BOXES: usize = 40;
const MAX_MEMBERS: usize = 16;
const MAX_RELATIONS: usize = 80;

#[derive(Default)]
pub(crate) struct StructBox {
    pub(crate) title: String,
    pub(crate) stereotype: Option<String>,
    pub(crate) section_a: Vec<String>,
    pub(crate) section_b: Vec<String>,
}

pub(crate) struct StructEdge {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) label: String,
    pub(crate) dashed: bool,
    pub(crate) marker: &'static str,
}

fn ensure_box(
    id: &str,
    boxes: &mut Vec<StructBox>,
    index: &mut HashMap<String, usize>,
) -> Option<usize> {
    let key = id.trim().trim_matches('"');
    if key.is_empty() {
        return None;
    }
    if let Some(&i) = index.get(key) {
        return Some(i);
    }
    if boxes.len() >= MAX_BOXES {
        return None;
    }
    let i = boxes.len();
    index.insert(key.to_owned(), i);
    boxes.push(StructBox {
        title: truncate_label(key, 32),
        ..StructBox::default()
    });
    Some(i)
}

fn push_class_member(b: &mut StructBox, raw: &str) {
    let m = raw.trim();
    if m.is_empty() {
        return;
    }
    if m.starts_with("<<") && m.ends_with(">>") {
        b.stereotype = Some(truncate_label(m, 24));
        return;
    }
    if m.contains('(') {
        if b.section_b.len() < MAX_MEMBERS {
            b.section_b.push(truncate_label(m, 36));
        }
    } else if b.section_a.len() < MAX_MEMBERS {
        b.section_a.push(truncate_label(m, 36));
    }
}

fn parse_class_relation(line: &str) -> Option<(&str, &str, String, bool, &'static str)> {
    const OPS: &[(&str, bool, bool, &str)] = &[
        ("<|..", true, true, "m_inh"),
        ("..|>", true, false, "m_inh"),
        ("<|--", false, true, "m_inh"),
        ("--|>", false, false, "m_inh"),
        ("*--", false, true, "m_comp"),
        ("--*", false, false, "m_comp"),
        ("o--", false, true, "m_agg"),
        ("--o", false, false, "m_agg"),
        ("<..", true, true, "m_arr"),
        ("..>", true, false, "m_arr"),
        ("<--", false, true, "m_arr"),
        ("-->", false, false, "m_arr"),
        ("..", true, false, ""),
        ("--", false, false, ""),
    ];
    let (head, label) = line
        .split_once(':')
        .map_or((line, ""), |(h, l)| (h.trim(), l.trim()));
    for &(op, dashed, rev, marker) in OPS {
        if let Some(pos) = head.find(op) {
            let lhs = head[..pos]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('"');
            let rhs = head[pos + op.len()..]
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_matches('"');
            if !lhs.is_empty() && !rhs.is_empty() {
                let (from, to) = if rev { (rhs, lhs) } else { (lhs, rhs) };
                return Some((from, to, truncate_label(label, 30), dashed, marker));
            }
        }
    }
    None
}

pub(crate) fn parse_class_diagram(lines: &[&str]) -> (Vec<StructBox>, Vec<StructEdge>) {
    let mut boxes = Vec::new();
    let mut index = HashMap::new();
    let mut edges = Vec::new();
    let mut current: Option<usize> = None;

    for raw in lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("direction ") || line.starts_with("note ") {
            continue;
        }
        if let Some(ci) = current {
            if line == "}" {
                current = None;
            } else {
                push_class_member(&mut boxes[ci], line);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("class ") {
            let opens = rest.ends_with('{');
            let clean = rest.trim_end_matches('{').trim();
            let id = clean.split([' ', '[', '~']).next().unwrap_or(clean);
            if let Some(ci) = ensure_box(id, &mut boxes, &mut index) {
                if let Some(s) = clean.find("[\"")
                    && let Some(e) = clean[s + 2..].find("\"]")
                {
                    boxes[ci].title = truncate_label(&clean[s + 2..s + 2 + e], 32);
                }
                if opens {
                    current = Some(ci);
                }
            }
            continue;
        }
        if line.starts_with("<<")
            && let Some(end) = line.find(">>")
        {
            let stereo = &line[..end + 2];
            let target = line[end + 2..].trim();
            if let Some(ci) = ensure_box(target, &mut boxes, &mut index) {
                boxes[ci].stereotype = Some(truncate_label(stereo, 24));
            }
            continue;
        }
        if let Some((from, to, label, dashed, marker)) = parse_class_relation(line) {
            if let (Some(u), Some(v)) = (
                ensure_box(from, &mut boxes, &mut index),
                ensure_box(to, &mut boxes, &mut index),
            ) && edges.len() < MAX_RELATIONS
            {
                edges.push(StructEdge {
                    from: u,
                    to: v,
                    label,
                    dashed,
                    marker,
                });
            }
            continue;
        }
        if let Some((cls, member)) = line.split_once(':')
            && !cls.contains(' ')
            && let Some(ci) = ensure_box(cls, &mut boxes, &mut index)
        {
            push_class_member(&mut boxes[ci], member);
        }
    }
    (boxes, edges)
}

fn card_symbol(raw: &str) -> &'static str {
    if raw.contains('{') || raw.contains('}') {
        if raw.contains('o') { "0..*" } else { "1..*" }
    } else if raw.contains('o') {
        "0..1"
    } else {
        "1"
    }
}

fn parse_er_relation(line: &str) -> Option<(&str, &str, String, bool)> {
    let (head, label_raw) = line
        .split_once(':')
        .map_or((line, ""), |(h, l)| (h.trim(), l.trim().trim_matches('"')));
    let (dashed, sep) = if head.contains("..") {
        (true, "..")
    } else if head.contains("--") {
        (false, "--")
    } else {
        return None;
    };
    let sep_pos = head.find(sep)?;
    let left_part = head[..sep_pos].trim();
    let right_part = head[sep_pos + sep.len()..].trim();
    let mut left_tokens = left_part.split_whitespace();
    let lhs = left_tokens.next()?.trim_matches('"');
    let left_card = left_tokens.last().unwrap_or("||");
    let mut right_tokens = right_part.split_whitespace();
    let right_card = right_tokens.next().unwrap_or("||");
    let rhs = right_tokens.next()?.trim_matches('"');
    let card = format!("{} : {}", card_symbol(left_card), card_symbol(right_card));
    let label = if label_raw.is_empty() {
        card
    } else {
        truncate_label(&format!("{label_raw} ({card})"), 34)
    };
    Some((lhs, rhs, label, dashed))
}

pub(crate) fn parse_er_diagram(lines: &[&str]) -> (Vec<StructBox>, Vec<StructEdge>) {
    let mut boxes: Vec<StructBox> = Vec::new();
    let mut index = HashMap::new();
    let mut edges = Vec::new();
    let mut current: Option<usize> = None;

    for raw in lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("direction ") {
            continue;
        }
        if let Some(ci) = current {
            if line == "}" {
                current = None;
            } else if boxes[ci].section_a.len() < MAX_MEMBERS {
                boxes[ci].section_a.push(truncate_label(line, 36));
            }
            continue;
        }
        if line.ends_with('{') && !line.contains("--") && !line.contains("..") {
            let name = line.trim_end_matches('{').trim().trim_matches('"');
            if let Some(ci) = ensure_box(name, &mut boxes, &mut index) {
                current = Some(ci);
            }
            continue;
        }
        if let Some((lhs, rhs, label, dashed)) = parse_er_relation(line)
            && let (Some(u), Some(v)) = (
                ensure_box(lhs, &mut boxes, &mut index),
                ensure_box(rhs, &mut boxes, &mut index),
            )
            && edges.len() < MAX_RELATIONS
        {
            edges.push(StructEdge {
                from: u,
                to: v,
                label,
                dashed,
                marker: "m_arr",
            });
        }
    }
    (boxes, edges)
}
