//! Streaming Markdown table header/separator healing helpers.

const MAX_HEALED_TABLE_HEADER_LEN: usize = 240;

fn is_valid_table_sep_cell(cell: &str) -> bool {
    let trimmed = cell.trim();
    let inner = trimmed.strip_prefix(':').unwrap_or(trimmed);
    let inner = inner.strip_suffix(':').unwrap_or(inner);
    inner.len() >= 3 && inner.bytes().all(|b| b == b'-')
}

fn is_partial_table_sep_line(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    let mut has_marker = false;
    for b in trimmed.bytes() {
        match b {
            b'|' | b'-' => has_marker = true,
            b':' | b' ' | b'\t' => {}
            _ => return false,
        }
    }
    has_marker
}

fn is_pipe_only_line(trimmed: &str) -> bool {
    trimmed.starts_with('|') && trimmed.bytes().all(|b| matches!(b, b'|' | b' ' | b'\t'))
}

fn count_pipe_header_cols(trimmed_header: &str) -> usize {
    if !trimmed_header.starts_with('|') || trimmed_header.len() > MAX_HEALED_TABLE_HEADER_LEN {
        return 0;
    }
    let mut inner = &trimmed_header[1..];
    if inner.ends_with('|') && !inner.ends_with("\\|") {
        inner = &inner[..inner.len() - 1];
    }
    let cells: Vec<&str> = inner.split('|').map(str::trim).collect();
    if cells.is_empty() || cells.iter().all(|c| c.is_empty()) {
        return 0;
    }
    cells.len()
}

fn split_sep_cells(partial_sep: &str) -> Vec<&str> {
    let mut s = partial_sep.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if let Some(rest) = s.strip_suffix('|') {
        s = rest;
    }
    if s.is_empty() {
        Vec::new()
    } else {
        s.split('|').map(str::trim).collect()
    }
}

fn build_completed_table_sep(existing_cells: &[&str], col_count: usize) -> String {
    let mut out = String::with_capacity(col_count * 6 + 2);
    out.push('|');
    for c in 0..col_count {
        let cell = existing_cells
            .get(c)
            .copied()
            .filter(|cell| is_valid_table_sep_cell(cell))
            .unwrap_or("---");
        out.push(' ');
        out.push_str(cell);
        out.push_str(" |");
    }
    out
}

fn strip_trailing_lines(lines: &[&str], drop_count: usize) -> String {
    let mut end = lines.len().saturating_sub(drop_count);
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    lines[..end].join("\n")
}

/// Heals an incomplete streaming GFM pipe table at the tail of `lines` so raw pipe headers,
/// partial separator rows, and bare trailing `|` rows never flash as `<p>` or ghost `<tr>`.
pub(super) fn try_heal_trailing_table(lines: &[&str]) -> Option<String> {
    let last_idx = lines.len().checked_sub(1)?;
    let last_trimmed = lines[last_idx].trim();

    let prev_is_blank_or_start = last_idx == 0 || lines[last_idx - 1].trim().is_empty();
    if prev_is_blank_or_start
        && last_trimmed.starts_with('|')
        && last_trimmed.len() <= MAX_HEALED_TABLE_HEADER_LEN
    {
        return Some(strip_trailing_lines(lines, 1));
    }

    if last_idx >= 1 {
        let prev_trimmed = lines[last_idx - 1].trim();
        let before_prev_is_blank_or_start = last_idx == 1 || lines[last_idx - 2].trim().is_empty();
        if before_prev_is_blank_or_start
            && prev_trimmed.starts_with('|')
            && prev_trimmed.len() <= MAX_HEALED_TABLE_HEADER_LEN
        {
            if last_trimmed.is_empty() {
                return Some(strip_trailing_lines(lines, 2));
            }
            let col_count = count_pipe_header_cols(prev_trimmed);
            if col_count > 0 && is_partial_table_sep_line(last_trimmed) {
                let existing = split_sep_cells(last_trimmed);
                let already_complete = existing.len() >= col_count
                    && existing.iter().all(|c| is_valid_table_sep_cell(c));
                if already_complete {
                    return None;
                }
                let completed = build_completed_table_sep(&existing, col_count);
                let mut out = lines[..last_idx].join("\n");
                out.push('\n');
                out.push_str(&completed);
                return Some(out);
            }
        }
    }

    if last_idx >= 2 && is_pipe_only_line(last_trimmed) && lines[last_idx - 1].contains('|') {
        return Some(lines[..last_idx].join("\n"));
    }

    None
}
