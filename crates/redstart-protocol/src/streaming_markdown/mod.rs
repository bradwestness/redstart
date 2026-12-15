//! Streaming-safe optimistic Markdown healing shared across Rust, Android (via `UniFFI`),
//! and Web UI (via golden contract fixtures).

mod split;
mod table;

pub use split::{
    FrozenMarkdownSplit, split_frozen_markdown_prefix, split_frozen_structured_prefix,
};

#[derive(Debug, Clone, Copy)]
struct OpenBlockContext {
    in_open_fence: bool,
    in_open_math: bool,
}

#[derive(Debug, Clone)]
struct OpenDelimEntry {
    delim: &'static str,
    start_byte: usize,
    content_start_byte: usize,
}

#[derive(Debug, Clone, Copy)]
struct TrailingLinkMatch {
    prefix_start: usize,
    label_start: usize,
    label_end: usize,
    is_image: bool,
}

#[derive(Default)]
struct LinkScanState {
    in_code: usize,
    open_bracket: Option<usize>,
    bracket_is_image: bool,
}

fn scan_open_block_context(lines: &[&str]) -> OpenBlockContext {
    let mut open_fence: Option<&'static str> = None;
    let mut in_open_math = false;
    for line in lines {
        let trimmed = line.trim();
        if let Some(fence) = open_fence {
            if line.trim_start().starts_with(fence) {
                open_fence = None;
            }
            continue;
        }
        if in_open_math {
            if trimmed == "$$" || (trimmed.ends_with("$$") && trimmed.len() > 2) {
                in_open_math = false;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            open_fence = Some("```");
        } else if trimmed.starts_with("~~~") {
            open_fence = Some("~~~");
        } else if trimmed.starts_with("$$") && !(trimmed.len() > 4 && trimmed.ends_with("$$")) {
            in_open_math = true;
        }
    }
    OpenBlockContext {
        in_open_fence: open_fence.is_some(),
        in_open_math,
    }
}

const fn is_inline_space(b: Option<u8>) -> bool {
    matches!(b, Some(b' ' | b'\t' | b'\r' | b'\n'))
}

const fn is_ascii_alnum(b: Option<u8>) -> bool {
    matches!(b, Some(c) if c.is_ascii_alphanumeric())
}

fn count_backtick_run(bytes: &[u8], start: usize) -> usize {
    let mut ticks = 1usize;
    while start + ticks < bytes.len() && bytes[start + ticks] == b'`' {
        ticks += 1;
    }
    ticks
}

fn scan_balanced_paren_end(bytes: &[u8], open_paren_idx: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut j = open_paren_idx + 1;
    while j < bytes.len() && depth > 0 {
        match bytes[j] {
            b'\\' => {
                j += 2;
                continue;
            }
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        j += 1;
    }
    (depth == 0).then_some(j)
}

fn handle_closing_bracket(
    bytes: &[u8],
    bracket_close_idx: usize,
    scan: &mut LinkScanState,
) -> (Option<TrailingLinkMatch>, usize) {
    let Some(open_bracket) = scan.open_bracket.take() else {
        return (None, bracket_close_idx + 1);
    };
    let is_image = scan.bracket_is_image;
    let has_paren = bytes.get(bracket_close_idx + 1) == Some(&b'(');
    if !has_paren {
        return (None, bracket_close_idx + 1);
    }
    if let Some(end_idx) = scan_balanced_paren_end(bytes, bracket_close_idx + 1) {
        (None, end_idx)
    } else {
        let label_start = if is_image {
            open_bracket + 2
        } else {
            open_bracket + 1
        };
        (
            Some(TrailingLinkMatch {
                prefix_start: open_bracket,
                label_start,
                label_end: bracket_close_idx,
                is_image,
            }),
            bytes.len(),
        )
    }
}

fn step_link_scan_outside_code(
    bytes: &[u8],
    idx: usize,
    scan: &mut LinkScanState,
) -> (Option<TrailingLinkMatch>, usize) {
    match bytes[idx] {
        b'!' if bytes.get(idx + 1) == Some(&b'[') => {
            scan.open_bracket = Some(idx);
            scan.bracket_is_image = true;
            (None, idx + 2)
        }
        b'[' => {
            scan.open_bracket = Some(idx);
            scan.bracket_is_image = false;
            (None, idx + 1)
        }
        b']' if scan.open_bracket.is_some() => handle_closing_bracket(bytes, idx, scan),
        _ => (None, idx + 1),
    }
}

fn strip_incomplete_trailing_link_or_image(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut scan = LinkScanState::default();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && scan.in_code == 0 {
            i += 2;
        } else if b == b'`' {
            let ticks = count_backtick_run(bytes, i);
            scan.in_code = if scan.in_code == 0 {
                ticks
            } else if scan.in_code == ticks {
                0
            } else {
                scan.in_code
            };
            i += ticks;
        } else if scan.in_code > 0 {
            i += 1;
        } else {
            let (matched, next_idx) = step_link_scan_outside_code(bytes, i, &mut scan);
            if let Some(link) = matched {
                return if link.is_image {
                    line[..link.prefix_start].to_owned()
                } else {
                    format!(
                        "{}{}",
                        &line[..link.prefix_start],
                        &line[link.label_start..link.label_end]
                    )
                };
            }
            i = next_idx;
        }
    }
    if scan.in_code == 0
        && scan.bracket_is_image
        && let Some(open_img) = scan.open_bracket
    {
        return line[..open_img].to_owned();
    }
    line.to_owned()
}

/// Computes the byte offset past a leading blockquote, heading, or list item marker on `line`.
fn leading_marker_end(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return 0;
    }
    match bytes[i] {
        b'>' => {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            i
        }
        b'#' => {
            let start = i;
            while i < bytes.len() && bytes[i] == b'#' && i - start < 6 {
                i += 1;
            }
            let ws_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i > ws_start { i } else { 0 }
        }
        b'-' | b'*' | b'+' => {
            let ws_start = i + 1;
            let mut j = ws_start;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j > ws_start { j } else { 0 }
        }
        b'0'..=b'9' => {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'.') {
                let ws_start = j + 1;
                let mut k = ws_start;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k > ws_start {
                    return k;
                }
            }
            0
        }
        _ => 0,
    }
}

fn is_bare_streaming_prefix(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if bytes.len() <= 2 && bytes.iter().all(|&b| b == b'`') {
        return true;
    }
    if bytes.len() <= 2 && bytes.iter().all(|&b| b == b'~') {
        return true;
    }
    bytes.len() <= 6 && bytes.iter().all(|&b| b == b'#')
}

fn match_inline_delim_at(bytes: &[u8], i: usize) -> Option<&'static str> {
    if bytes.get(i..i + 3) == Some(b"***") {
        return Some("***");
    }
    if bytes.get(i..i + 2) == Some(b"**") {
        return Some("**");
    }
    if bytes.get(i..i + 2) == Some(b"~~") {
        return Some("~~");
    }
    if bytes.get(i..i + 2) == Some(b"__") {
        let prev = i.checked_sub(1).and_then(|idx| bytes.get(idx).copied());
        let next = bytes.get(i + 2).copied();
        if !(is_ascii_alnum(prev) && is_ascii_alnum(next)) {
            return Some("__");
        }
        return None;
    }
    (bytes.get(i) == Some(&b'*')).then_some("*")
}

fn apply_inline_delim_token(
    bytes: &[u8],
    idx: usize,
    token: &'static str,
    stack: &mut Vec<OpenDelimEntry>,
) {
    let prev = idx.checked_sub(1).and_then(|p| bytes.get(p).copied());
    if let Some(existing_idx) = stack.iter().rposition(|entry| entry.delim == token)
        && !is_inline_space(prev)
    {
        stack.truncate(existing_idx);
        return;
    }
    let next = bytes.get(idx + token.len()).copied();
    if !is_inline_space(next) {
        stack.push(OpenDelimEntry {
            delim: token,
            start_byte: idx,
            content_start_byte: idx + token.len(),
        });
    }
}

fn close_open_inline_tokens(
    line: String,
    open_code: Option<OpenDelimEntry>,
    stack: &[OpenDelimEntry],
) -> String {
    let mut healed = line;
    if let Some(code) = open_code {
        if code.content_start_byte >= healed.len() {
            healed.truncate(code.start_byte);
        } else {
            healed.push_str(code.delim);
        }
    }
    for entry in stack.iter().rev() {
        let inner = healed.get(entry.content_start_byte..).unwrap_or_default();
        if inner.trim().is_empty() {
            healed.truncate(entry.start_byte);
        } else {
            healed.push_str(entry.delim);
        }
    }
    healed
}

fn heal_inline_delimiters_on_line(raw_line: &str) -> String {
    let line = strip_incomplete_trailing_link_or_image(raw_line);
    if line.is_empty() {
        return line;
    }
    let bytes = line.as_bytes();
    let start_offset = leading_marker_end(&line);
    let mut stack: Vec<OpenDelimEntry> = Vec::new();
    let mut open_code: Option<OpenDelimEntry> = None;
    let mut i = start_offset;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && open_code.is_none() {
            i += 2;
        } else if b == b'`' {
            let ticks = count_backtick_run(bytes, i);
            match &open_code {
                None if ticks == 1 => {
                    open_code = Some(OpenDelimEntry {
                        delim: "`",
                        start_byte: i,
                        content_start_byte: i + 1,
                    });
                }
                None if ticks == 2 => {
                    open_code = Some(OpenDelimEntry {
                        delim: "``",
                        start_byte: i,
                        content_start_byte: i + 2,
                    });
                }
                Some(entry) if entry.delim.len() == ticks => open_code = None,
                _ => {}
            }
            i += ticks;
        } else if open_code.is_some() {
            i += 1;
        } else if let Some(token) = match_inline_delim_at(bytes, i) {
            apply_inline_delim_token(bytes, i, token, &mut stack);
            i += token.len();
        } else {
            i += 1;
        }
    }
    close_open_inline_tokens(line, open_code, &stack)
}

/// Optimistically heals incomplete trailing Markdown syntax during active streaming so unclosed
/// bold/italic/code/strikethrough delimiters, partial link URLs, and bare heading/fence prefixes
/// never flash as raw punctuation before snapping into formatted output.
#[must_use]
pub fn heal_streaming_markdown(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = raw.split('\n').collect();
    let ctx = scan_open_block_context(&lines);
    if ctx.in_open_fence || ctx.in_open_math {
        return raw.to_owned();
    }
    let last_idx = lines.len() - 1;
    let last_line = lines[last_idx];
    if is_bare_streaming_prefix(last_line.trim()) {
        let mut owned: Vec<&str> = lines[..last_idx].to_vec();
        while owned.last().is_some_and(|l| l.is_empty()) {
            owned.pop();
        }
        return owned.join("\n");
    }
    if let Some(healed_table) = table::try_heal_trailing_table(&lines) {
        return healed_table;
    }
    let healed_last = heal_inline_delimiters_on_line(last_line);
    if healed_last == last_line {
        return raw.to_owned();
    }
    if last_idx == 0 {
        return healed_last;
    }
    let mut out = lines[..last_idx].join("\n");
    out.push('\n');
    out.push_str(&healed_last);
    out
}
