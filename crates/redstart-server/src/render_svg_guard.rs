//! Pre-parse XML resource guards for pure-Rust SVG rasterization (`usvg`/`resvg`).
//!
//! Prevents exponential `<marker>`/`<mask>`/`<clipPath>` DAG expansion and unbounded
//! `<text>`/`<tspan>` glyph-outline / `PathStroker` work inside `usvg::Tree::from_str`
//! before `usvg` parses the document. Post-parse `usvg::Tree` guards live in
//! `render_svg_tree_guard` and `render_svg_stroke_guard`.

use std::borrow::Cow;

use crate::render_svg_text_guard::{TextStyleGuard, TextTagAttrs, is_text_style_attr};
use crate::render_svg_xml::decode_xml_entities;

/// Strict nesting limit passed to `usvg::Options::max_depth` and enforced during tree walks.
pub(crate) const MAX_USVG_DEPTH: u32 = 32;
pub(crate) const MAX_USVG_NODES: usize = 4_000;
pub(crate) const MAX_RESOURCE_DEF_CHILDREN: usize = 32;
pub(crate) const MAX_TOTAL_RESOURCE_DEF_CHILDREN: usize = 128;
pub(crate) const MAX_MARKER_REFS: usize = 256;
pub(crate) const MAX_MASK_REFS: usize = 32;
pub(crate) const MAX_CLIP_PATH_REFS: usize = 32;

const MAX_RASTER_TEXT_CHARS: usize = 4_096;
const MAX_RASTER_TEXT_TOTAL_CHARS: usize = 8_192;
const MAX_STROKED_TEXT_CHARS: usize = 512;

fn is_disallowed_raster_tag(tag_lower: &str) -> bool {
    matches!(
        tag_lower,
        "use"
            | "image"
            | "feimage"
            | "filter"
            | "pattern"
            | "script"
            | "foreignobject"
            | "style"
            | "textpath"
            | "tref"
    )
}

pub(crate) fn is_resource_def_tag(tag_lower: &str) -> bool {
    matches!(tag_lower, "marker" | "mask" | "clippath" | "clipPath")
}

pub(crate) fn is_resource_parent_tag(tag_lower: &str) -> bool {
    matches!(tag_lower, "svg" | "defs" | "g")
}

pub(crate) fn is_marker_target_tag(tag_lower: &str) -> bool {
    matches!(
        tag_lower,
        "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse"
    )
}

#[derive(Default)]
struct PreParseState {
    stack: Vec<String>,
    text_guard: TextStyleGuard,
    tag_count: usize,
    current_resource_children: usize,
    total_resource_children: usize,
    marker_refs: usize,
    mask_refs: usize,
    clip_path_refs: usize,
    text_non_ws_chars: usize,
    text_total_chars: usize,
    stroked_text_chars: usize,
}

fn decode_attr_if_needed(raw: &str) -> Option<Cow<'_, str>> {
    if raw.contains('&') {
        decode_xml_entities(raw, true).map(Cow::Owned)
    } else {
        Some(Cow::Borrowed(raw))
    }
}

fn inspect_tag_attrs(
    attr_src: &str,
    tag_lower: &str,
    forbid_resource_refs: bool,
    state: &mut PreParseState,
    text_attrs: &mut TextTagAttrs,
) -> bool {
    let mut rest = attr_src.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else {
            return false;
        };
        let raw_name = rest[..eq].trim();
        let local_name = raw_name.rsplit_once(':').map_or(raw_name, |(_, n)| n);
        let lower = local_name.to_ascii_lowercase();
        let after_eq = rest[eq + 1..].trim_start();
        let Some(quote) = after_eq.chars().next() else {
            return false;
        };
        if quote != '"' && quote != '\'' {
            return false;
        }
        let val_rest = &after_eq[1..];
        let Some(end_q) = val_rest.find(quote) else {
            return false;
        };
        let raw_val = &val_rest[..end_q];
        rest = val_rest[end_q + 1..].trim_start();

        if is_text_style_attr(&lower) {
            let Some(decoded) = decode_attr_if_needed(raw_val) else {
                return false;
            };
            text_attrs.record(&lower, &decoded);
        }

        match lower.as_str() {
            "style" | "marker" | "marker-mid" => return false,
            "marker-start" | "marker-end" => {
                if forbid_resource_refs || !is_marker_target_tag(tag_lower) {
                    return false;
                }
                state.marker_refs += 1;
                if state.marker_refs > MAX_MARKER_REFS {
                    return false;
                }
            }
            "mask" => {
                if forbid_resource_refs {
                    return false;
                }
                state.mask_refs += 1;
                if state.mask_refs > MAX_MASK_REFS {
                    return false;
                }
            }
            "clip-path" => {
                if forbid_resource_refs {
                    return false;
                }
                state.clip_path_refs += 1;
                if state.clip_path_refs > MAX_CLIP_PATH_REFS {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn check_opening_tag(inside: &str, state: &mut PreParseState) -> bool {
    state.tag_count += 1;
    if state.tag_count > MAX_USVG_NODES {
        return false;
    }
    let self_closing = inside.ends_with('/');
    let body = if self_closing {
        inside[..inside.len() - 1].trim_end()
    } else {
        inside
    };
    let name_end = body
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(body.len());
    let raw_tag = &body[..name_end];
    let local_tag = raw_tag.rsplit_once(':').map_or(raw_tag, |(_, t)| t);
    let tag_lower = local_tag.to_ascii_lowercase();
    if tag_lower.is_empty() || is_disallowed_raster_tag(&tag_lower) {
        return false;
    }
    let inside_resource_def = state.stack.iter().any(|t| is_resource_def_tag(t));
    let opens_resource_def = is_resource_def_tag(&tag_lower);
    if opens_resource_def {
        if !state.stack.iter().all(|t| is_resource_parent_tag(t)) {
            return false;
        }
        state.current_resource_children = 0;
    }
    if inside_resource_def {
        if opens_resource_def || matches!(tag_lower.as_str(), "svg" | "text" | "tspan") {
            return false;
        }
        state.current_resource_children += 1;
        state.total_resource_children += 1;
        if state.current_resource_children > MAX_RESOURCE_DEF_CHILDREN
            || state.total_resource_children > MAX_TOTAL_RESOURCE_DEF_CHILDREN
        {
            return false;
        }
    }
    let mut text_attrs = TextTagAttrs::default();
    if !inspect_tag_attrs(
        body[name_end..].trim(),
        &tag_lower,
        inside_resource_def || opens_resource_def,
        state,
        &mut text_attrs,
    ) {
        return false;
    }
    if !self_closing && state.stack.len() >= MAX_USVG_DEPTH as usize {
        return false;
    }
    if !state
        .text_guard
        .enter_tag(&tag_lower, &text_attrs, self_closing)
    {
        return false;
    }
    if !self_closing {
        state.stack.push(tag_lower);
    }
    true
}

/// Scans for a closing `;` immediately after `&`, aborting on `&`, `<`, `>`, or whitespace
/// so consecutive ampersands remain strictly O(N).
fn scan_entity_len(after_amp: &str) -> Option<usize> {
    for (idx, b) in after_amp.bytes().enumerate() {
        if b == b';' {
            return (idx > 0).then_some(idx);
        }
        if b.is_ascii_whitespace() || matches!(b, b'<' | b'>' | b'&') {
            return None;
        }
    }
    None
}

fn account_text_chunk(chunk: &str, state: &mut PreParseState) -> bool {
    if !state
        .stack
        .iter()
        .any(|t| matches!(t.as_str(), "text" | "tspan"))
    {
        return true;
    }
    let stroked = state.text_guard.current_has_stroke();
    let mut rest = chunk;
    while !rest.is_empty() {
        let is_ws = if let Some(after_amp) = rest.strip_prefix('&') {
            if let Some(semi) = scan_entity_len(after_amp) {
                rest = &after_amp[semi + 1..];
            } else {
                rest = after_amp;
            }
            false
        } else {
            let Some(ch) = rest.chars().next() else {
                break;
            };
            rest = &rest[ch.len_utf8()..];
            ch.is_whitespace()
        };
        state.text_total_chars += 1;
        if state.text_total_chars > MAX_RASTER_TEXT_TOTAL_CHARS {
            return false;
        }
        if !is_ws {
            state.text_non_ws_chars += 1;
            if state.text_non_ws_chars > MAX_RASTER_TEXT_CHARS {
                return false;
            }
            if stroked {
                state.stroked_text_chars += 1;
                if state.stroked_text_chars > MAX_STROKED_TEXT_CHARS {
                    return false;
                }
            }
        }
    }
    true
}

/// Fast linear pre-parse guard rejecting dangerous elements, inheritable ancestor `marker-*`
/// DAGs, multiplicative `<marker>`/`<mask>`/`<clipPath>` expansion bombs, and unbounded
/// `<text>`/`<tspan>` font-size/stroke/character payloads before `usvg::Tree::from_str`.
pub(crate) fn validate_svg_for_raster(svg_xml: &str) -> bool {
    let bytes = svg_xml.as_bytes();
    let mut state = PreParseState::default();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(rel) = svg_xml[i..].find('<') else {
            if !account_text_chunk(&svg_xml[i..], &mut state) {
                return false;
            }
            break;
        };
        if rel > 0 && !account_text_chunk(&svg_xml[i..i + rel], &mut state) {
            return false;
        }
        i += rel;
        if svg_xml[i..].starts_with("<!--") {
            let Some(end) = svg_xml[i + 4..].find("-->") else {
                return false;
            };
            i = i + 4 + end + 3;
            continue;
        }
        let Some(close_rel) = svg_xml[i + 1..].find('>') else {
            return false;
        };
        let inside = svg_xml[i + 1..i + 1 + close_rel].trim();
        i = i + 1 + close_rel + 1;
        if inside.is_empty() || inside.starts_with('!') || inside.starts_with('?') {
            return false;
        }
        if let Some(close_raw) = inside.strip_prefix('/') {
            let close_name = close_raw.trim();
            let close_local = close_name.rsplit_once(':').map_or(close_name, |(_, t)| t);
            let Some(expected) = state.stack.pop() else {
                return false;
            };
            if !expected.eq_ignore_ascii_case(close_local) {
                return false;
            }
            state.text_guard.pop_tag();
            continue;
        }
        if !check_opening_tag(inside, &mut state) {
            return false;
        }
    }
    state.stack.is_empty()
}
