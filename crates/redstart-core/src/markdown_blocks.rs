//! Shared block-level Markdown AST parser exported via `UniFFI` for Android and iOS.

use crate::markdown_inline_images::{parse_standalone_image, split_line_with_inline_images};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreTableAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoreCalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreTaskListItem {
    pub checked: bool,
    pub text: String,
    pub indent_level: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CoreMarkdownBlock {
    Text {
        text: String,
    },
    Code {
        language: String,
        code: String,
        closed: bool,
    },
    Math {
        latex: String,
        closed: bool,
    },
    Table {
        headers: Vec<String>,
        alignments: Vec<CoreTableAlign>,
        rows: Vec<Vec<String>>,
    },
    Image {
        alt: String,
        url: String,
    },
    Blockquote {
        text: String,
    },
    Callout {
        kind: CoreCalloutKind,
        text: String,
    },
    TaskList {
        items: Vec<CoreTaskListItem>,
    },
    HorizontalRule,
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if matches!(ch, '-' | '*' | '_') {
            count += 1;
        } else if !ch.is_whitespace() {
            return false;
        }
    }
    count >= 3
}

fn parse_task_list_line(line: &str) -> Option<CoreTaskListItem> {
    let leading_spaces = line
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let rest = &line[leading_spaces..];
    let after_marker = rest
        .strip_prefix('-')
        .or_else(|| rest.strip_prefix('*'))
        .or_else(|| rest.strip_prefix('+'))?;
    let ws1 = after_marker
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    if ws1 == 0 {
        return None;
    }
    let after_ws1 = &after_marker[ws1..];
    let bytes = after_ws1.as_bytes();
    if bytes.len() < 4 || bytes[0] != b'[' || bytes[2] != b']' {
        return None;
    }
    let checked = match bytes[1] {
        b'x' | b'X' => true,
        b' ' => false,
        _ => return None,
    };
    let after_box = &after_ws1[3..];
    let ws2 = after_box
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    if ws2 == 0 {
        return None;
    }
    let indent_level = u32::try_from((leading_spaces / 2).min(4)).unwrap_or(4);
    Some(CoreTaskListItem {
        checked,
        text: after_box[ws2..].to_owned(),
        indent_level,
    })
}

fn is_table_sep_cell(cell: &str) -> bool {
    let inner = cell.strip_prefix(':').unwrap_or(cell);
    let inner = inner.strip_suffix(':').unwrap_or(inner);
    inner.len() >= 3 && inner.bytes().all(|b| b == b'-')
}

fn split_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(stripped) = s.strip_prefix('|') {
        s = stripped;
    }
    if s.ends_with('|') && !s.ends_with("\\|") {
        s = &s[..s.len() - 1];
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            let _ = chars.next();
            cur.push('|');
        } else if ch == '|' {
            cells.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur.trim().to_owned());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<CoreTableAlign>> {
    if !line.contains('|') && !line.contains('-') {
        return None;
    }
    let cells = split_table_row(line);
    if cells.is_empty() || cells.iter().any(|c| c.is_empty() || !is_table_sep_cell(c)) {
        return None;
    }
    Some(
        cells
            .into_iter()
            .map(|c| match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => CoreTableAlign::Center,
                (_, true) => CoreTableAlign::Right,
                _ => CoreTableAlign::Left,
            })
            .collect(),
    )
}

fn parse_callout_header(first: &str) -> Option<CoreCalloutKind> {
    let inner = first.strip_prefix("[!")?.strip_suffix(']')?;
    if inner.eq_ignore_ascii_case("NOTE") {
        Some(CoreCalloutKind::Note)
    } else if inner.eq_ignore_ascii_case("TIP") {
        Some(CoreCalloutKind::Tip)
    } else if inner.eq_ignore_ascii_case("IMPORTANT") {
        Some(CoreCalloutKind::Important)
    } else if inner.eq_ignore_ascii_case("WARNING") {
        Some(CoreCalloutKind::Warning)
    } else if inner.eq_ignore_ascii_case("CAUTION") {
        Some(CoreCalloutKind::Caution)
    } else {
        None
    }
}

fn parse_fenced_code_block(lines: &[&str], start_idx: usize) -> Option<(CoreMarkdownBlock, usize)> {
    let trimmed = lines[start_idx].trim();
    let fence = if trimmed.starts_with("```") {
        "```"
    } else if trimmed.starts_with("~~~") {
        "~~~"
    } else {
        return None;
    };
    let lang = trimmed.strip_prefix(fence).unwrap_or("").trim().to_owned();
    let mut code = String::new();
    let mut closed = false;
    let mut idx = start_idx + 1;
    while idx < lines.len() {
        let inner = lines[idx];
        if inner.trim_start().starts_with(fence) {
            closed = true;
            idx += 1;
            break;
        }
        if !code.is_empty() {
            code.push('\n');
        }
        code.push_str(inner);
        idx += 1;
    }
    Some((
        CoreMarkdownBlock::Code {
            language: lang,
            code: code.trim_end().to_owned(),
            closed,
        },
        idx,
    ))
}

fn parse_math_block(lines: &[&str], start_idx: usize) -> Option<(CoreMarkdownBlock, usize)> {
    let trimmed = lines[start_idx].trim();
    let first_rest = trimmed.strip_prefix("$$")?;
    if trimmed.len() > 4 && trimmed.ends_with("$$") {
        let inner = first_rest
            .strip_suffix("$$")
            .unwrap_or("")
            .trim()
            .to_owned();
        return Some((
            CoreMarkdownBlock::Math {
                latex: inner,
                closed: true,
            },
            start_idx + 1,
        ));
    }
    let mut buf = String::new();
    let rest_trimmed = first_rest.trim();
    if !rest_trimmed.is_empty() {
        buf.push_str(rest_trimmed);
    }
    let mut closed = false;
    let mut idx = start_idx + 1;
    while idx < lines.len() {
        let cur = lines[idx].trim();
        if cur == "$$" {
            closed = true;
            idx += 1;
            break;
        }
        if cur.len() > 2 && cur.ends_with("$$") {
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(cur.strip_suffix("$$").unwrap_or("").trim());
            closed = true;
            idx += 1;
            break;
        }
        if !buf.is_empty() {
            buf.push('\n');
        }
        buf.push_str(lines[idx]);
        idx += 1;
    }
    Some((
        CoreMarkdownBlock::Math {
            latex: buf.trim().to_owned(),
            closed,
        },
        idx,
    ))
}

fn parse_pipe_table_block(lines: &[&str], start_idx: usize) -> Option<(CoreMarkdownBlock, usize)> {
    let line = lines[start_idx];
    if !line.contains('|') || start_idx + 1 >= lines.len() {
        return None;
    }
    let alignments = parse_table_separator(lines[start_idx + 1])?;
    let headers = split_table_row(line);
    if headers.len() != alignments.len() {
        return None;
    }
    let col_count = headers.len();
    let mut rows = Vec::new();
    let mut idx = start_idx + 2;
    while idx < lines.len() {
        let row_line = lines[idx];
        if row_line.trim().is_empty() || !row_line.contains('|') {
            break;
        }
        let mut cells = split_table_row(row_line);
        cells.resize(col_count, String::new());
        rows.push(cells);
        idx += 1;
    }
    Some((
        CoreMarkdownBlock::Table {
            headers,
            alignments,
            rows,
        },
        idx,
    ))
}

fn parse_blockquote_blocks(
    lines: &[&str],
    start_idx: usize,
) -> Option<(Vec<CoreMarkdownBlock>, usize)> {
    if !lines[start_idx].trim().starts_with('>') {
        return None;
    }
    let mut raw_lines = Vec::new();
    let mut idx = start_idx;
    while idx < lines.len() {
        let qt = lines[idx].trim_start();
        let Some(after_gt) = qt.strip_prefix('>') else {
            break;
        };
        raw_lines.push(after_gt.strip_prefix(' ').unwrap_or(after_gt));
        idx += 1;
    }
    if let Some(first) = raw_lines.first()
        && let Some(kind) = parse_callout_header(first.trim())
    {
        let body = raw_lines[1..].join("\n").trim_end().to_owned();
        return Some((vec![CoreMarkdownBlock::Callout { kind, text: body }], idx));
    }
    let mut out = Vec::new();
    let mut quote_buf = String::new();
    let flush_quote = |out: &mut Vec<CoreMarkdownBlock>, buf: &mut String| {
        let s = buf.trim_end();
        if !s.is_empty() {
            out.push(CoreMarkdownBlock::Blockquote { text: s.to_owned() });
        }
        buf.clear();
    };
    for q_line in raw_lines {
        if let Some(split) =
            split_line_with_inline_images(q_line, |t| CoreMarkdownBlock::Blockquote { text: t })
        {
            flush_quote(&mut out, &mut quote_buf);
            out.extend(split);
        } else {
            if !quote_buf.is_empty() {
                quote_buf.push('\n');
            }
            quote_buf.push_str(q_line);
        }
    }
    flush_quote(&mut out, &mut quote_buf);
    if out.is_empty() {
        out.push(CoreMarkdownBlock::Blockquote {
            text: String::new(),
        });
    }
    Some((out, idx))
}

fn parse_task_list_block(lines: &[&str], start_idx: usize) -> Option<(CoreMarkdownBlock, usize)> {
    let first = parse_task_list_line(lines[start_idx])?;
    let mut items = vec![first];
    let mut idx = start_idx + 1;
    while idx < lines.len() {
        let Some(item) = parse_task_list_line(lines[idx]) else {
            break;
        };
        items.push(item);
        idx += 1;
    }
    Some((CoreMarkdownBlock::TaskList { items }, idx))
}

fn try_parse_structured(lines: &[&str], idx: usize) -> Option<(Vec<CoreMarkdownBlock>, usize)> {
    let trimmed = lines[idx].trim();
    let single = parse_fenced_code_block(lines, idx)
        .or_else(|| parse_math_block(lines, idx))
        .or_else(|| parse_pipe_table_block(lines, idx))
        .or_else(|| parse_standalone_image(trimmed).map(|b| (b, idx + 1)))
        .or_else(|| {
            if is_horizontal_rule(trimmed) {
                Some((CoreMarkdownBlock::HorizontalRule, idx + 1))
            } else {
                None
            }
        })
        .or_else(|| parse_task_list_block(lines, idx));
    if let Some((block, next_idx)) = single {
        return Some((vec![block], next_idx));
    }
    parse_blockquote_blocks(lines, idx)
}

/// Parses Markdown text into structured blocks matching Redstart's Web & Android renderers.
#[uniffi::export]
#[must_use]
pub fn parse_markdown_blocks(raw: &str) -> Vec<CoreMarkdownBlock> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = raw
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut text_buf = String::new();
    let flush_text = |blocks: &mut Vec<CoreMarkdownBlock>, buf: &mut String| {
        let s = buf.trim_end();
        if !s.is_empty() {
            blocks.push(CoreMarkdownBlock::Text { text: s.to_owned() });
        }
        buf.clear();
    };
    let mut idx = 0usize;
    while idx < lines.len() {
        if let Some((parsed, next_idx)) = try_parse_structured(&lines, idx) {
            flush_text(&mut blocks, &mut text_buf);
            blocks.extend(parsed);
            idx = next_idx;
            continue;
        }
        if let Some(inline_split) =
            split_line_with_inline_images(lines[idx], |t| CoreMarkdownBlock::Text { text: t })
        {
            flush_text(&mut blocks, &mut text_buf);
            blocks.extend(inline_split);
        } else {
            if !text_buf.is_empty() {
                text_buf.push('\n');
            }
            text_buf.push_str(lines[idx]);
        }
        idx += 1;
    }
    flush_text(&mut blocks, &mut text_buf);
    blocks
}
