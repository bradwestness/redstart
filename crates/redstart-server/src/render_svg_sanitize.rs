//! Strict allowlist-based XML/SVG sanitizer for host-rendering agent-authored ` ```svg ` blocks.
//!
//! Only safe static vector geometry and presentation elements/attributes are permitted;
//! scripts, event handlers, external references, `<use>` graphs, `<foreignObject>`,
//! animations, and DTD/entity declarations are rejected or stripped.

use crate::render_svg::{MAX_SVG_OUTPUT_BYTES, xml_escape};
use crate::render_svg_xml::{decode_xml_entities, has_disallowed_xml_char, is_safe_attr_value};

const MAX_SVG_TAGS: usize = 1_500;
const MAX_SVG_ATTRS_PER_TAG: usize = 32;

const ALLOWED_TAGS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "lineargradient",
    "radialgradient",
    "stop",
    "clippath",
    "mask",
    "marker",
    "title",
    "desc",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
];

const ALLOWED_ATTRS: &[&str] = &[
    "xmlns",
    "viewbox",
    "width",
    "height",
    "preserveaspectratio",
    "role",
    "aria-label",
    "id",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "dx",
    "dy",
    "d",
    "points",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-miterlimit",
    "opacity",
    "transform",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "text-anchor",
    "dominant-baseline",
    "letter-spacing",
    "offset",
    "stop-color",
    "stop-opacity",
    "gradientunits",
    "gradienttransform",
    "spreadmethod",
    "fx",
    "fy",
    "refx",
    "refy",
    "markerwidth",
    "markerheight",
    "markerunits",
    "orient",
    "marker-start",
    "marker-mid",
    "marker-end",
    "clip-path",
    "clip-rule",
    "mask",
    "xml:space",
];

/// Sanitizes an agent-authored raw `<svg>...</svg>` string through a strict allowlist.
/// Returns `None` if the input is not a well-formed, safe SVG document.
#[must_use]
pub fn sanitize_raw_svg(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_SVG_OUTPUT_BYTES
        || has_disallowed_xml_char(trimmed)
        || contains_banned_svg(trimmed)
    {
        return None;
    }

    let mut out = String::with_capacity(trimmed.len().min(MAX_SVG_OUTPUT_BYTES));
    let mut stack: Vec<String> = Vec::new();
    let mut tag_count = 0usize;
    let mut saw_root_svg = false;
    let mut root_closed = false;
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if out.len() > MAX_SVG_OUTPUT_BYTES {
            return None;
        }
        if bytes[i] == b'<' {
            if trimmed[i..].starts_with("<!--") {
                let end = trimmed[i + 4..].find("-->")?;
                i = i + 4 + end + 3;
                continue;
            }
            let close_rel = trimmed[i + 1..].find('>')?;
            let inside = trimmed[i + 1..i + 1 + close_rel].trim();
            i = i + 1 + close_rel + 1;
            process_svg_tag(
                inside,
                &mut out,
                &mut stack,
                &mut tag_count,
                &mut saw_root_svg,
                &mut root_closed,
            )?;
        } else {
            let next_lt = trimmed[i..].find('<').map_or(bytes.len(), |p| i + p);
            let text_chunk = &trimmed[i..next_lt];
            i = next_lt;
            if !saw_root_svg || root_closed {
                if !text_chunk.trim().is_empty() {
                    return None;
                }
                continue;
            }
            append_safe_svg_text(&mut out, text_chunk)?;
        }
    }

    (saw_root_svg && root_closed && stack.is_empty() && out.len() <= MAX_SVG_OUTPUT_BYTES)
        .then_some(out)
}

fn contains_banned_svg(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    [
        "<!doctype",
        "<!entity",
        "<![cdata[",
        "<?xml",
        "<script",
        "<foreignobject",
        "<iframe",
        "<object",
        "<embed",
        "<use",
        "<image",
        "<style",
        "javascript:",
        "vbscript:",
        "data:",
    ]
    .iter()
    .any(|banned| lower.contains(banned))
}

fn append_safe_svg_text(out: &mut String, text_chunk: &str) -> Option<()> {
    let decoded = decode_xml_entities(text_chunk, false)?;
    out.push_str(&xml_escape(&decoded));
    Some(())
}

fn process_svg_tag(
    inside: &str,
    out: &mut String,
    stack: &mut Vec<String>,
    tag_count: &mut usize,
    saw_root_svg: &mut bool,
    root_closed: &mut bool,
) -> Option<()> {
    if inside.is_empty() || inside.starts_with('!') || inside.starts_with('?') {
        return None;
    }
    if let Some(rest) = inside.strip_prefix('/') {
        let expected = stack.pop()?;
        if !expected.eq_ignore_ascii_case(rest.trim()) {
            return None;
        }
        out.push_str("</");
        out.push_str(&expected);
        out.push('>');
        if stack.is_empty() {
            *root_closed = true;
        }
        return Some(());
    }
    if *root_closed {
        return None;
    }
    *tag_count += 1;
    if *tag_count > MAX_SVG_TAGS {
        return None;
    }
    let self_closing = inside.ends_with('/');
    let body = if self_closing {
        inside[..inside.len() - 1].trim_end()
    } else {
        inside
    };
    let (raw_tag, attr_src) = split_tag_and_attrs(body)?;
    let tag_lower = raw_tag.to_ascii_lowercase();
    if !ALLOWED_TAGS.contains(&tag_lower.as_str()) {
        return None;
    }
    if !*saw_root_svg {
        if tag_lower != "svg" {
            return None;
        }
        *saw_root_svg = true;
    }
    let canonical_tag = canonical_svg_tag(&tag_lower);
    let attrs = sanitize_attrs(attr_src, canonical_tag == "svg")?;
    out.push('<');
    out.push_str(canonical_tag);
    out.push_str(&attrs);
    if self_closing {
        out.push_str("/>");
        if stack.is_empty() {
            *root_closed = true;
        }
    } else {
        out.push('>');
        stack.push(canonical_tag.to_owned());
    }
    Some(())
}

fn split_tag_and_attrs(s: &str) -> Option<(&str, &str)> {
    let end = s.find(|c: char| c.is_ascii_whitespace()).unwrap_or(s.len());
    let name = &s[..end];
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    Some((name, s[end..].trim()))
}

fn canonical_svg_tag(lower: &str) -> &'static str {
    match lower {
        "lineargradient" => "linearGradient",
        "radialgradient" => "radialGradient",
        "clippath" => "clipPath",
        "svg" => "svg",
        "g" => "g",
        "defs" => "defs",
        "stop" => "stop",
        "mask" => "mask",
        "marker" => "marker",
        "title" => "title",
        "desc" => "desc",
        "path" => "path",
        "rect" => "rect",
        "circle" => "circle",
        "ellipse" => "ellipse",
        "line" => "line",
        "polyline" => "polyline",
        "polygon" => "polygon",
        "text" => "text",
        "tspan" => "tspan",
        _ => "",
    }
}

fn canonical_svg_attr(lower: &str) -> &str {
    match lower {
        "viewbox" => "viewBox",
        "preserveaspectratio" => "preserveAspectRatio",
        "gradientunits" => "gradientUnits",
        "gradienttransform" => "gradientTransform",
        "spreadmethod" => "spreadMethod",
        "refx" => "refX",
        "refy" => "refY",
        "markerwidth" => "markerWidth",
        "markerheight" => "markerHeight",
        "markerunits" => "markerUnits",
        _ => lower,
    }
}

fn sanitize_attrs(src: &str, is_root_svg: bool) -> Option<String> {
    let mut out = String::new();
    let mut seen: Vec<String> = Vec::new();
    let mut has_xmlns = false;
    let mut count = 0usize;
    let mut rest = src.trim();
    while !rest.is_empty() {
        count += 1;
        if count > MAX_SVG_ATTRS_PER_TAG {
            return None;
        }
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':'))
        {
            return None;
        }
        let after_eq = rest[eq + 1..].trim_start();
        let quote = after_eq.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let val_rest = &after_eq[1..];
        let end_q = val_rest.find(quote)?;
        let val = &val_rest[..end_q];
        rest = val_rest[end_q + 1..].trim_start();

        let lower = name.to_ascii_lowercase();
        if seen.iter().any(|s| s == &lower) {
            return None;
        }
        seen.push(lower.clone());
        if lower.starts_with("on") || !ALLOWED_ATTRS.contains(&lower.as_str()) {
            continue;
        }
        let decoded = decode_xml_entities(val, true)?;
        if !is_safe_attr_value(&lower, &decoded) {
            return None;
        }
        if lower == "xmlns" {
            has_xmlns = true;
        }
        let canon = canonical_svg_attr(&lower);
        let safe_val = if lower == "xmlns" {
            "http://www.w3.org/2000/svg"
        } else if lower == "orient" && decoded.trim().eq_ignore_ascii_case("auto-start-reverse") {
            "auto"
        } else {
            decoded.as_str()
        };
        out.push(' ');
        out.push_str(canon);
        out.push_str("=\"");
        out.push_str(&xml_escape(safe_val));
        out.push('"');
    }
    if is_root_svg && !has_xmlns {
        out.insert_str(0, r#" xmlns="http://www.w3.org/2000/svg""#);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_clean_vector_svg_and_injects_xmlns() {
        let raw = r##"<svg viewBox="0 0 120 40" width="120" height="40"><defs><linearGradient id="g"><stop offset="0%" stop-color="#f05a28"/></linearGradient></defs><rect x="2" y="2" width="116" height="36" rx="8" fill="url(#g)"/><text x="60" y="24" text-anchor="middle" fill="#fff">Hi</text></svg>"##;
        let clean = sanitize_raw_svg(raw).expect("clean svg");
        assert!(clean.contains(r#"xmlns="http://www.w3.org/2000/svg""#));
        assert!(clean.contains("url(#g)"));
        assert!(clean.contains("linearGradient"));
    }

    #[test]
    fn rejects_scripts_handlers_external_urls_and_use_bombs() {
        assert!(sanitize_raw_svg("<svg><script>alert(1)</script></svg>").is_none());
        assert!(sanitize_raw_svg("<!DOCTYPE svg><svg></svg>").is_none());
        assert!(sanitize_raw_svg(r##"<svg><use href="#a"/></svg>"##).is_none());
        assert!(
            sanitize_raw_svg(r#"<svg><rect fill="url(https://evil.test/x#a)"/></svg>"#).is_none()
        );
        // Event handler attributes are stripped while safe geometry survives.
        let stripped = sanitize_raw_svg(
            r#"<svg viewBox="0 0 10 10"><rect onload="alert(1)" width="10" height="10"/></svg>"#,
        )
        .expect("stripped handler");
        assert!(!stripped.contains("onload"));
        assert!(stripped.contains(r#"width="10""#));
    }

    #[test]
    fn repeated_ampersands_in_text_and_attrs_do_not_trigger_quadratic_scan() {
        // 32 KiB run of '&' in text expands to ~160 KiB of `&amp;` (under 256 KiB output cap)
        // and must complete in linear time.
        let amps = "&".repeat(32_730);
        let text_svg = format!("<svg><text>{amps}</text></svg>");
        let clean = sanitize_raw_svg(&text_svg).expect("32 KiB text ampersands");
        assert!(clean.contains("&amp;&amp;&amp;"));

        // Oversized attribute value filled with '&' must be rejected cleanly in linear time.
        let attr_svg = format!(r#"<svg aria-label="{amps}"></svg>"#);
        assert!(sanitize_raw_svg(&attr_svg).is_none());
    }
}
