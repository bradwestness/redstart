//! Inline & standalone Markdown image scanning (including linked badges `[![alt](img)](link)`).

use crate::markdown_blocks::CoreMarkdownBlock;
use crate::markdown_links::{InlineLinkScanCache, parse_markdown_link_destination_bytes};

pub(crate) struct ParsedInlineImage {
    pub(crate) alt: String,
    pub(crate) url: String,
    pub(crate) start: usize,
    pub(crate) end_exclusive: usize,
}

fn is_bare_list_prefix(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    if matches!(t, "-" | "*" | "+") {
        return true;
    }
    let Some(last) = t.as_bytes().last().copied() else {
        return false;
    };
    if last != b'.' && last != b')' {
        return false;
    }
    let digits = &t[..t.len() - 1];
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn find_inline_code_span_end(line: &str, start: usize) -> Option<usize> {
    if line[start..].starts_with("``")
        && let Some(rel) = line[start + 2..].find("``")
        && rel > 0
    {
        return Some(start + 2 + rel + 2);
    }
    let rel = line[start + 1..].find('`')?;
    if rel > 0 {
        Some(start + 1 + rel + 1)
    } else {
        None
    }
}

fn find_image_alt_close(line: &str, start: usize) -> Option<usize> {
    for (rel, ch) in line[start..].char_indices() {
        match ch {
            '[' => return None,
            ']' => return Some(start + rel),
            _ => {}
        }
    }
    None
}

fn normalize_image_destination(dest: String, bracketed: bool) -> String {
    if bracketed && dest.chars().any(char::is_whitespace) {
        format!("<{dest}>")
    } else {
        dest
    }
}

fn parse_plain_image_at(
    line: &str,
    start: usize,
    cache: &mut InlineLinkScanCache,
) -> Option<ParsedInlineImage> {
    if !line[start..].starts_with("![") {
        return None;
    }
    let close_bracket = find_image_alt_close(line, start + 2)?;
    let open_paren = close_bracket + 1;
    if line.as_bytes().get(open_paren) != Some(&b'(') {
        return None;
    }
    let dest = parse_markdown_link_destination_bytes(line, open_paren, Some(cache), true)?;
    let bracketed = line.as_bytes().get(open_paren + 1) == Some(&b'<');
    Some(ParsedInlineImage {
        alt: line[start + 2..close_bracket].to_owned(),
        url: normalize_image_destination(dest.url, bracketed),
        start,
        end_exclusive: dest.end_exclusive,
    })
}

fn parse_linked_image_at(
    line: &str,
    start: usize,
    cache: &mut InlineLinkScanCache,
) -> Option<ParsedInlineImage> {
    if !line[start..].starts_with("[![") {
        return None;
    }
    let inner = parse_plain_image_at(line, start + 1, cache)?;
    let close_outer = inner.end_exclusive;
    if line.as_bytes().get(close_outer) != Some(&b']')
        || line.as_bytes().get(close_outer + 1) != Some(&b'(')
    {
        return None;
    }
    let link_dest =
        parse_markdown_link_destination_bytes(line, close_outer + 1, Some(cache), false)?;
    Some(ParsedInlineImage {
        alt: inner.alt,
        url: inner.url,
        start,
        end_exclusive: link_dest.end_exclusive,
    })
}

pub(crate) fn parse_standalone_image(trimmed: &str) -> Option<CoreMarkdownBlock> {
    if !trimmed.starts_with("![") && !trimmed.starts_with("[![") {
        return None;
    }
    let mut cache = InlineLinkScanCache::default();
    let parsed = parse_linked_image_at(trimmed, 0, &mut cache)
        .or_else(|| parse_plain_image_at(trimmed, 0, &mut cache))?;
    if parsed.end_exclusive == trimmed.len() {
        Some(CoreMarkdownBlock::Image {
            alt: parsed.alt,
            url: parsed.url,
        })
    } else {
        None
    }
}

fn scan_inline_images(line: &str) -> Vec<ParsedInlineImage> {
    let mut cache = InlineLinkScanCache::default();
    let mut matches = Vec::new();
    let mut i = 0usize;
    while i < line.len() {
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        if ch == '`' {
            if let Some(code_end) = find_inline_code_span_end(line, i) {
                i = code_end;
            } else if line[i..].starts_with("``") {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        let parsed = match ch {
            '[' => parse_linked_image_at(line, i, &mut cache),
            '!' => parse_plain_image_at(line, i, &mut cache),
            _ => None,
        };
        if let Some(img) = parsed {
            i = img.end_exclusive;
            matches.push(img);
        } else {
            i += ch.len_utf8();
        }
    }
    matches
}

pub(crate) fn split_line_with_inline_images<F>(
    line: &str,
    wrap_text: F,
) -> Option<Vec<CoreMarkdownBlock>>
where
    F: Fn(String) -> CoreMarkdownBlock,
{
    if !line.contains("![") {
        return None;
    }
    let matches = scan_inline_images(line);
    if matches.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for m in matches {
        let raw_before = &line[cursor..m.start];
        let before = if cursor == 0 {
            raw_before.trim_end()
        } else {
            raw_before.trim()
        };
        if !before.trim().is_empty() && !is_bare_list_prefix(before) {
            out.push(wrap_text(before.to_owned()));
        }
        out.push(CoreMarkdownBlock::Image {
            alt: m.alt,
            url: m.url,
        });
        cursor = m.end_exclusive;
    }
    let after = line[cursor..].trim();
    if !after.is_empty() {
        out.push(wrap_text(after.to_owned()));
    }
    Some(out)
}

/// Splits a multi-line body (such as a callout body) into interleaved text and inline image blocks.
#[uniffi::export]
#[must_use]
pub fn split_multiline_with_inline_images(text: &str) -> Vec<CoreMarkdownBlock> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    if !text.contains("![") {
        return vec![CoreMarkdownBlock::Text {
            text: text.to_owned(),
        }];
    }
    let mut out = Vec::new();
    let mut buf = String::new();
    let flush = |out: &mut Vec<CoreMarkdownBlock>, buf: &mut String| {
        let s = buf.trim_end();
        if !s.is_empty() {
            out.push(CoreMarkdownBlock::Text { text: s.to_owned() });
        }
        buf.clear();
    };
    for line in text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        if let Some(split) =
            split_line_with_inline_images(line, |t| CoreMarkdownBlock::Text { text: t })
        {
            flush(&mut out, &mut buf);
            out.extend(split);
        } else {
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(line);
        }
    }
    flush(&mut out, &mut buf);
    out
}
