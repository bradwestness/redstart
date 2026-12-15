//! Frozen-prefix / active-tail Markdown boundary splitting for O(1) streaming renders.

/// Immutable committed prefix + active streaming tail produced by a frozen-prefix split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenMarkdownSplit {
    pub prefix: String,
    pub tail: String,
}

fn is_list_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if matches!(bytes[0], b'-' | b'*' | b'+') {
        return bytes.get(1).is_some_and(u8::is_ascii_whitespace);
    }
    if bytes[0].is_ascii_digit() {
        let mut j = 1usize;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        return bytes.get(j) == Some(&b'.')
            && bytes.get(j + 1).is_some_and(u8::is_ascii_whitespace);
    }
    false
}

fn is_horizontal_rule_line(trimmed: &str) -> bool {
    let mut marker: Option<u8> = None;
    let mut count = 0usize;
    for b in trimmed.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if !matches!(b, b'-' | b'*' | b'_') {
            return false;
        }
        match marker {
            None => marker = Some(b),
            Some(m) if m != b => return false,
            Some(_) => {}
        }
        count += 1;
    }
    count >= 3
}

/// Splits streaming Markdown at the last guaranteed-immutable top-level blank-line boundary
/// (outside open code fences / math blocks and never splitting a loose list).
#[must_use]
pub fn split_frozen_markdown_prefix(raw: &str) -> FrozenMarkdownSplit {
    if raw.is_empty() || !raw.contains('\n') {
        return FrozenMarkdownSplit {
            prefix: String::new(),
            tail: raw.to_owned(),
        };
    }
    let lines: Vec<&str> = raw.split('\n').collect();
    let mut open_fence: Option<&'static str> = None;
    let mut in_open_math = false;
    let mut last_safe_boundary: Option<usize> = None;

    for (i, &line) in lines.iter().enumerate() {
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
            continue;
        }
        if trimmed.starts_with("~~~") {
            open_fence = Some("~~~");
            continue;
        }
        if trimmed.starts_with("$$") {
            if !(trimmed.len() > 4 && trimmed.ends_with("$$")) {
                in_open_math = true;
            }
            continue;
        }
        if trimmed.is_empty() && i > 0 && i + 1 < lines.len() {
            let mut next_non_blank = i + 1;
            while next_non_blank < lines.len() && lines[next_non_blank].trim().is_empty() {
                next_non_blank += 1;
            }
            if next_non_blank < lines.len() && !is_list_line(lines[next_non_blank]) {
                last_safe_boundary = Some(next_non_blank);
            }
        }
    }

    match last_safe_boundary {
        Some(idx) if idx > 0 => FrozenMarkdownSplit {
            prefix: lines[..idx].join("\n"),
            tail: lines[idx..].join("\n"),
        },
        _ => FrozenMarkdownSplit {
            prefix: String::new(),
            tail: raw.to_owned(),
        },
    }
}

#[derive(Default)]
struct StructuredScanState {
    open_fence: Option<&'static str>,
    in_open_math: bool,
    last_closed_line: Option<usize>,
    last_safe_boundary: Option<usize>,
}

fn advance_structured_scan_line(
    line: &str,
    idx: usize,
    line_count: usize,
    scan: &mut StructuredScanState,
) {
    let trimmed = line.trim();
    if let Some(fence) = scan.open_fence {
        if line.trim_start().starts_with(fence) {
            scan.open_fence = None;
            scan.last_closed_line = Some(idx);
        }
        return;
    }
    if scan.in_open_math {
        if trimmed == "$$" || (trimmed.ends_with("$$") && trimmed.len() > 2) {
            scan.in_open_math = false;
            scan.last_closed_line = Some(idx);
        }
        return;
    }
    if trimmed.starts_with("```") {
        scan.open_fence = Some("```");
    } else if trimmed.starts_with("~~~") {
        scan.open_fence = Some("~~~");
    } else if trimmed.starts_with("$$") {
        if trimmed.len() > 4 && trimmed.ends_with("$$") {
            scan.last_closed_line = Some(idx);
        } else {
            scan.in_open_math = true;
        }
    } else if is_horizontal_rule_line(trimmed) {
        scan.last_closed_line = Some(idx);
    } else if trimmed.is_empty()
        && scan.last_closed_line == Some(idx.saturating_sub(1))
        && idx + 1 < line_count
    {
        scan.last_safe_boundary = Some(idx + 1);
    }
}

/// Splits streaming Markdown immediately after the last closed structured block (fenced code block,
/// block math, or horizontal rule) followed by a blank line and additional content.
#[must_use]
pub fn split_frozen_structured_prefix(raw: &str) -> FrozenMarkdownSplit {
    if raw.is_empty() || !raw.contains('\n') {
        return FrozenMarkdownSplit {
            prefix: String::new(),
            tail: raw.to_owned(),
        };
    }
    let lines: Vec<&str> = raw.split('\n').collect();
    let mut scan = StructuredScanState::default();
    for (i, &line) in lines.iter().enumerate() {
        advance_structured_scan_line(line, i, lines.len(), &mut scan);
    }
    match scan.last_safe_boundary {
        Some(idx) if idx > 0 => FrozenMarkdownSplit {
            prefix: lines[..idx].join("\n"),
            tail: lines[idx..].join("\n"),
        },
        _ => FrozenMarkdownSplit {
            prefix: String::new(),
            tail: raw.to_owned(),
        },
    }
}
