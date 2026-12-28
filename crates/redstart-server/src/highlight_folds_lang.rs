//! Language-specific fold collectors (Markdown, TOML, HTML/XML, comments, imports, `#region`).

use crate::highlight::{MAX_LINE_TOKENIZE_BYTES, fold_kind, token_kind};
use crate::highlight_folds::{MAX_FOLD_STACK_DEPTH, MIN_FOLD_SPAN};

pub(crate) fn is_in_ignored_span(spans: &[[u32; 3]], cursor: &mut usize, utf16_pos: u32) -> bool {
    while *cursor < spans.len() && spans[*cursor][0].saturating_add(spans[*cursor][1]) <= utf16_pos
    {
        *cursor += 1;
    }
    spans.get(*cursor).is_some_and(|sp| {
        sp[0] <= utf16_pos && matches!(sp[2], token_kind::COMMENT | token_kind::STRING)
    })
}

fn leading_whitespace_utf16(line: &str) -> u32 {
    let trimmed = line.trim_start();
    let ws_bytes = line.len().saturating_sub(trimmed.len());
    u32::try_from(line[..ws_bytes].encode_utf16().count()).unwrap_or(u32::MAX)
}

pub(crate) fn is_comment_only_line(line: &str, spans: &[[u32; 3]]) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if !spans.is_empty() {
        let lead_u16 = leading_whitespace_utf16(line);
        return spans.iter().all(|sp| sp[2] == token_kind::COMMENT) && spans[0][0] <= lead_u16;
    }
    trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with(';')
}

pub(crate) fn collect_markdown_folds(raw_lines: &[&str], out: &mut Vec<[usize; 3]>) {
    let mut heading_stack: Vec<(usize, usize)> = Vec::new();
    let mut fence_state: Option<(char, usize, usize)> = None;

    for (idx, &line) in raw_lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if let Some((f_char, f_len, f_start)) = fence_state {
            let run = trimmed.chars().take_while(|&c| c == f_char).count();
            if run >= f_len && trimmed[run..].trim().is_empty() {
                if idx >= f_start + MIN_FOLD_SPAN {
                    out.push([f_start, idx, fold_kind::REGION as usize]);
                }
                fence_state = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let f_char = if trimmed.starts_with('`') { '`' } else { '~' };
            let f_len = trimmed.chars().take_while(|&c| c == f_char).count();
            fence_state = Some((f_char, f_len, idx));
            continue;
        }
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            while let Some(&(top_level, start_line)) = heading_stack.last() {
                if top_level >= hashes {
                    heading_stack.pop();
                    let end =
                        trim_trailing_blank_lines(raw_lines, start_line, idx.saturating_sub(1));
                    if end >= start_line + MIN_FOLD_SPAN {
                        out.push([start_line, end, fold_kind::REGION as usize]);
                    }
                } else {
                    break;
                }
            }
            if heading_stack.len() < MAX_FOLD_STACK_DEPTH {
                heading_stack.push((hashes, idx));
            }
        }
    }

    let last = raw_lines.len().saturating_sub(1);
    while let Some((_, start_line)) = heading_stack.pop() {
        let end = trim_trailing_blank_lines(raw_lines, start_line, last);
        if end >= start_line + MIN_FOLD_SPAN {
            out.push([start_line, end, fold_kind::REGION as usize]);
        }
    }
}

pub(crate) fn collect_toml_folds(raw_lines: &[&str], out: &mut Vec<[usize; 3]>) {
    let mut current_start: Option<usize> = None;
    for (idx, &line) in raw_lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && !trimmed.starts_with('#') && trimmed.contains(']') {
            if let Some(prev) = current_start {
                let end = trim_trailing_blank_lines(raw_lines, prev, idx.saturating_sub(1));
                if end >= prev + MIN_FOLD_SPAN {
                    out.push([prev, end, fold_kind::REGION as usize]);
                }
            }
            current_start = Some(idx);
        }
    }
    if let Some(prev) = current_start {
        let end = trim_trailing_blank_lines(raw_lines, prev, raw_lines.len().saturating_sub(1));
        if end >= prev + MIN_FOLD_SPAN {
            out.push([prev, end, fold_kind::REGION as usize]);
        }
    }
}

struct PendingXmlTag {
    is_close: bool,
    name: String,
    start_line: usize,
    quote: Option<char>,
    last_non_ws_is_slash: bool,
}

enum XmlTagEvent {
    Open { name: String, start_line: usize },
    Close { name: String },
    SelfClosing { start_line: usize },
}

pub(crate) fn collect_xml_tag_folds(
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
    out: &mut Vec<[usize; 3]>,
) {
    let mut stack: Vec<(String, usize)> = Vec::new();
    let mut pending: Option<PendingXmlTag> = None;
    let mut events: Vec<XmlTagEvent> = Vec::new();

    for (line_idx, &line) in raw_lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        if line.len() > MAX_LINE_TOKENIZE_BYTES {
            pending = None;
            continue;
        }
        let line_spans = spans.get(line_idx).map_or(&[][..], Vec::as_slice);
        events.clear();
        scan_xml_line_tags(line, line_idx, line_spans, &mut pending, &mut events);

        let pending_opens_here = pending
            .as_ref()
            .is_some_and(|p| !p.is_close && p.start_line == line_idx);

        for (ev_idx, ev) in events.iter().enumerate() {
            let reopens_after = pending_opens_here
                || events[ev_idx + 1..].iter().any(|later| {
                    matches!(
                        later,
                        XmlTagEvent::Open { start_line, .. }
                            | XmlTagEvent::SelfClosing { start_line }
                            if *start_line == line_idx
                    )
                });
            match ev {
                XmlTagEvent::Open { name, start_line } => {
                    if stack.len() < MAX_FOLD_STACK_DEPTH {
                        stack.push((name.clone(), *start_line));
                    }
                }
                XmlTagEvent::Close { name } => {
                    if let Some(pos) = stack.iter().rposition(|(n, _)| n == name) {
                        let (_, open_line) = stack[pos];
                        stack.truncate(pos);
                        push_xml_fold(open_line, line_idx, reopens_after, out);
                    }
                }
                XmlTagEvent::SelfClosing { start_line } => {
                    push_xml_fold(*start_line, line_idx, reopens_after, out);
                }
            }
        }
    }
}

fn scan_xml_line_tags(
    line: &str,
    line_idx: usize,
    line_spans: &[[u32; 3]],
    pending: &mut Option<PendingXmlTag>,
    events: &mut Vec<XmlTagEvent>,
) {
    let mut i = 0usize;
    let mut span_cursor = 0usize;
    let mut utf16_pos = 0u32;

    while i < line.len() {
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        let ch_utf8 = ch.len_utf8();
        let ch_u16 = u32::try_from(ch.len_utf16()).unwrap_or(1);

        if let Some(tag) = pending.as_mut() {
            if let Some(q) = tag.quote {
                if ch == q {
                    tag.quote = None;
                    tag.last_non_ws_is_slash = false;
                }
            } else if ch == '"' || ch == '\'' {
                tag.quote = Some(ch);
                tag.last_non_ws_is_slash = false;
            } else if ch == '>' {
                if let Some(done) = pending.take() {
                    push_completed_xml_tag(done, events);
                }
            } else if ch == '<' {
                *pending = None;
                continue;
            } else if !ch.is_whitespace() {
                tag.last_non_ws_is_slash = ch == '/';
            }
            utf16_pos = utf16_pos.saturating_add(ch_u16);
            i += ch_utf8;
            continue;
        }

        let ignored = is_in_ignored_span(line_spans, &mut span_cursor, utf16_pos);
        if ch == '<'
            && !ignored
            && let Some((is_close, name, after_name)) = parse_tag_start(line, i)
        {
            *pending = Some(PendingXmlTag {
                is_close,
                name,
                start_line: line_idx,
                quote: None,
                last_non_ws_is_slash: false,
            });
            let consumed = u32::try_from(after_name.saturating_sub(i)).unwrap_or(0);
            utf16_pos = utf16_pos.saturating_add(consumed);
            i = after_name;
            continue;
        }

        utf16_pos = utf16_pos.saturating_add(ch_u16);
        i += ch_utf8;
    }
}

fn push_completed_xml_tag(tag: PendingXmlTag, events: &mut Vec<XmlTagEvent>) {
    if tag.is_close {
        events.push(XmlTagEvent::Close { name: tag.name });
    } else if tag.last_non_ws_is_slash || is_html_void_tag(&tag.name) {
        events.push(XmlTagEvent::SelfClosing {
            start_line: tag.start_line,
        });
    } else {
        events.push(XmlTagEvent::Open {
            name: tag.name,
            start_line: tag.start_line,
        });
    }
}

fn parse_tag_start(line: &str, start: usize) -> Option<(bool, String, usize)> {
    let rest = line.get(start + 1..)?;
    if rest.starts_with('!') || rest.starts_with('?') {
        return None;
    }
    let (is_close, after_slash, slash_len) = match rest.strip_prefix('/') {
        Some(s) => (true, s, 1usize),
        None => (false, rest, 0usize),
    };
    let first = *after_slash.as_bytes().first()?;
    if !(first.is_ascii_alphabetic() || matches!(first, b'_' | b':')) {
        return None;
    }
    let name_len = after_slash
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
        .count();
    if let Some(&next_b) = after_slash.as_bytes().get(name_len)
        && !(next_b.is_ascii_whitespace() || next_b == b'>' || next_b == b'/')
    {
        return None;
    }
    let name = after_slash[..name_len].to_ascii_lowercase();
    Some((is_close, name, start + 1 + slash_len + name_len))
}

fn push_xml_fold(
    start_line: usize,
    line_idx: usize,
    reopens_after: bool,
    out: &mut Vec<[usize; 3]>,
) {
    let end_line = if reopens_after && line_idx > start_line + 1 {
        line_idx - 1
    } else {
        line_idx
    };
    if end_line >= start_line + MIN_FOLD_SPAN {
        out.push([start_line, end_line, fold_kind::REGION as usize]);
    }
}

const HTML_VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn is_html_void_tag(name: &str) -> bool {
    HTML_VOID_TAGS.contains(&name)
}

pub(crate) fn collect_comment_runs(
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
    out: &mut Vec<[usize; 3]>,
) {
    let mut run_start: Option<usize> = None;
    for (idx, &line) in raw_lines.iter().enumerate() {
        let line_spans = spans.get(idx).map_or(&[][..], Vec::as_slice);
        if is_comment_only_line(line, line_spans) {
            if run_start.is_none() {
                run_start = Some(idx);
            }
        } else if let Some(start) = run_start.take() {
            let end = idx.saturating_sub(1);
            if end >= start + MIN_FOLD_SPAN {
                out.push([start, end, fold_kind::COMMENT as usize]);
            }
        }
    }
    if let Some(start) = run_start {
        let end = raw_lines.len().saturating_sub(1);
        if end >= start + MIN_FOLD_SPAN {
            out.push([start, end, fold_kind::COMMENT as usize]);
        }
    }
}

pub(crate) fn collect_import_runs(
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
    out: &mut Vec<[usize; 3]>,
) {
    let mut run_start: Option<usize> = None;
    let mut last_import: usize = 0;
    let mut pending_start: Option<usize> = None;
    let mut delim_stack: Vec<u8> = Vec::new();

    for (idx, &line) in raw_lines.iter().enumerate() {
        let line_spans = spans.get(idx).map_or(&[][..], Vec::as_slice);
        if let Some(p_start) = pending_start {
            if line.len() > MAX_LINE_TOKENIZE_BYTES {
                pending_start = None;
                delim_stack.clear();
                flush_import_run(&mut run_start, last_import, out);
                continue;
            }
            update_import_delim_stack(line, line_spans, &mut delim_stack);
            if delim_stack.is_empty() {
                if run_start.is_none() {
                    run_start = Some(p_start);
                }
                last_import = idx;
                pending_start = None;
            }
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !starts_in_ignored_span(line, line_spans) && is_import_line(trimmed) {
            if line.len() <= MAX_LINE_TOKENIZE_BYTES {
                update_import_delim_stack(line, line_spans, &mut delim_stack);
            }
            if delim_stack.is_empty() {
                if run_start.is_none() {
                    run_start = Some(idx);
                }
                last_import = idx;
            } else {
                pending_start = Some(idx);
            }
        } else {
            flush_import_run(&mut run_start, last_import, out);
        }
    }
    flush_import_run(&mut run_start, last_import, out);
}

fn flush_import_run(run_start: &mut Option<usize>, last_import: usize, out: &mut Vec<[usize; 3]>) {
    if let Some(start) = run_start.take()
        && last_import >= start + MIN_FOLD_SPAN
    {
        out.push([start, last_import, fold_kind::IMPORTS as usize]);
    }
}

fn starts_in_ignored_span(line: &str, spans: &[[u32; 3]]) -> bool {
    if is_comment_only_line(line, spans) {
        return true;
    }
    if spans.is_empty() {
        return false;
    }
    let first_non_ws_u16 = leading_whitespace_utf16(line);
    let mut cursor = 0usize;
    is_in_ignored_span(spans, &mut cursor, first_non_ws_u16)
}

fn update_import_delim_stack(line: &str, line_spans: &[[u32; 3]], stack: &mut Vec<u8>) {
    let mut span_cursor = 0usize;
    let mut utf16_pos = 0u32;
    for ch in line.chars() {
        let ch_u16 = u32::try_from(ch.len_utf16()).unwrap_or(1);
        let ignored = is_in_ignored_span(line_spans, &mut span_cursor, utf16_pos);
        utf16_pos = utf16_pos.saturating_add(ch_u16);
        if ignored {
            continue;
        }
        match ch {
            '{' | '(' => {
                if stack.len() < MAX_FOLD_STACK_DEPTH {
                    stack.push(ch as u8);
                }
            }
            '}' => {
                if let Some(pos) = stack.iter().rposition(|&d| d == b'{') {
                    stack.truncate(pos);
                }
            }
            ')' => {
                if let Some(pos) = stack.iter().rposition(|&d| d == b'(') {
                    stack.truncate(pos);
                }
            }
            _ => {}
        }
    }
}

fn is_import_line(trimmed: &str) -> bool {
    trimmed.starts_with("use ")
        || trimmed.starts_with("(use ")
        || trimmed.starts_with("pub use ")
        || trimmed.starts_with("pub(crate) use ")
        || trimmed.starts_with("import ")
        || (trimmed.starts_with("from ") && trimmed.contains(" import"))
        || trimmed.starts_with("#include ")
        || (trimmed.starts_with("using ")
            && !trimmed[6..].trim_start().starts_with('(')
            && !trimmed.starts_with("using var ")
            && !trimmed.starts_with("using await "))
}

pub(crate) fn collect_region_markers(
    raw_lines: &[&str],
    spans: &[Vec<[u32; 3]>],
    out: &mut Vec<[usize; 3]>,
) {
    let mut stack: Vec<usize> = Vec::new();
    for (idx, &line) in raw_lines.iter().enumerate() {
        let line_spans = spans.get(idx).map_or(&[][..], Vec::as_slice);
        if !is_comment_only_line(line, line_spans) {
            continue;
        }
        let lower = line.trim().to_ascii_lowercase();
        let stripped = lower
            .trim_start_matches(['/', '#', '*', ';', '-', ' '])
            .trim_start();
        if stripped.starts_with("#region")
            || stripped.starts_with("region ")
            || stripped == "region"
        {
            if stack.len() < MAX_FOLD_STACK_DEPTH {
                stack.push(idx);
            }
        } else if (stripped.starts_with("#endregion")
            || stripped.starts_with("endregion")
            || stripped.starts_with("end region"))
            && let Some(start) = stack.pop()
            && idx >= start + MIN_FOLD_SPAN
        {
            out.push([start, idx, fold_kind::REGION as usize]);
        }
    }
}

fn trim_trailing_blank_lines(raw_lines: &[&str], start: usize, mut end: usize) -> usize {
    while end > start && raw_lines.get(end).is_some_and(|l| l.trim().is_empty()) {
        end -= 1;
    }
    end
}
