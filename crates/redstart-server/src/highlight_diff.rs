use syntect::parsing::{ParseState, ScopeStack};

use crate::highlight::{
    MAX_HIGHLIGHT_LINES, SYNTAX_SET, SemanticHighlight, push_coalesced, token_kind,
    tokenize_line_with_state, whole_line_span,
};
use crate::highlight_dialects::{DialectEnrichment, resolve_syntax};
use crate::highlight_folds::compute_unified_diff_folds;
use crate::highlight_intraline::compute_unified_diff_intraline;
use crate::highlight_terrane_spec::TerraneSpecFence;

/// Highlights a unified diff (single- or multi-file), preserving diff prefixes (`+`, `-`, `@@`)
/// while lexing added/removed/context code lines in each file's own grammar.
#[must_use]
pub fn highlight_unified_diff(path_hint: Option<&str>, diff_text: &str) -> SemanticHighlight {
    highlight_unified_diff_with_language(None, path_hint, diff_text)
}

/// Highlights a unified diff with an optional explicit language override (e.g. from
/// `.vscode/settings.json` `files.associations` or `.gitattributes` `linguist-language`).
#[must_use]
pub fn highlight_unified_diff_with_language(
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    diff_text: &str,
) -> SemanticHighlight {
    let mut active = resolve_syntax(&SYNTAX_SET, language_hint, path_hint, "");
    let mut state = ParseState::new(active.syntax);
    let mut scope_stack = ScopeStack::new();
    let mut spec_fence = TerraneSpecFence::None;
    let mut lines = Vec::new();
    let mut seen_file_lang: Option<&'static str> = path_hint
        .or(language_hint)
        .and_then(|_| (active.display_name != "Plain Text").then_some(active.display_name));

    let raw_lines: Vec<&str> = diff_text
        .split('\n')
        .take(MAX_HIGHLIGHT_LINES)
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut old_rem: usize = 0;
    let mut new_rem: usize = 0;

    for (idx, &line) in raw_lines.iter().enumerate() {
        if is_diff_file_boundary(line)
            || ((old_rem > 0 || new_rem > 0) && is_file_header_transition(&raw_lines, idx))
        {
            old_rem = 0;
            new_rem = 0;
        }
        if is_hunk_header(line) {
            state = ParseState::new(active.syntax);
            scope_stack = ScopeStack::new();
            spec_fence = TerraneSpecFence::None;
            let (old_c, new_c) = parse_hunk_counts(line).unwrap_or((usize::MAX, usize::MAX));
            old_rem = old_c;
            new_rem = new_c;
            lines.push(whole_line_span(line, token_kind::DIFF_HUNK));
            continue;
        }
        if old_rem == 0 && new_rem == 0 {
            if let Some(next_path) = extract_diff_header_path(line) {
                let header_lang = language_hint.filter(|_| {
                    path_hint.is_some_and(|p| p == next_path || next_path.ends_with(p))
                });
                active = resolve_syntax(&SYNTAX_SET, header_lang, Some(next_path), "");
                state = ParseState::new(active.syntax);
                scope_stack = ScopeStack::new();
                spec_fence = TerraneSpecFence::None;
                if seen_file_lang.is_none() && active.display_name != "Plain Text" {
                    seen_file_lang = Some(active.display_name);
                }
                lines.push(whole_line_span(line, token_kind::DIFF_META));
                continue;
            }
            if is_diff_meta_line(line) {
                lines.push(whole_line_span(line, token_kind::DIFF_META));
                continue;
            }
        }
        lines.push(tokenize_diff_body_line(
            line,
            &mut old_rem,
            &mut new_rem,
            &mut state,
            &mut scope_stack,
            active.dialect,
            &mut spec_fence,
        ));
    }

    let intraline = compute_unified_diff_intraline(&raw_lines);
    let folds = compute_unified_diff_folds(path_hint, &raw_lines, &lines);
    SemanticHighlight {
        language: seen_file_lang.unwrap_or("Diff").to_owned(),
        lines,
        intraline,
        folds,
    }
}

fn tokenize_diff_body_line(
    line: &str,
    old_rem: &mut usize,
    new_rem: &mut usize,
    state: &mut ParseState,
    scope_stack: &mut ScopeStack,
    dialect: DialectEnrichment,
    spec_fence: &mut TerraneSpecFence,
) -> Vec<[u32; 3]> {
    if let Some(rest) = line.strip_prefix('+') {
        *new_rem = new_rem.saturating_sub(1);
        let mut spans = vec![[0, 1, token_kind::DIFF_ADD]];
        append_shifted_tokens(
            &mut spans,
            tokenize_line_with_state(rest, state, scope_stack, dialect, spec_fence),
            1,
        );
        spans
    } else if let Some(rest) = line.strip_prefix('-') {
        *old_rem = old_rem.saturating_sub(1);
        let mut spans = vec![[0, 1, token_kind::DIFF_DEL]];
        append_shifted_tokens(
            &mut spans,
            tokenize_line_with_state(rest, state, scope_stack, dialect, spec_fence),
            1,
        );
        spans
    } else if let Some(rest) = line.strip_prefix(' ') {
        *old_rem = old_rem.saturating_sub(1);
        *new_rem = new_rem.saturating_sub(1);
        let mut spans = Vec::new();
        append_shifted_tokens(
            &mut spans,
            tokenize_line_with_state(rest, state, scope_stack, dialect, spec_fence),
            1,
        );
        spans
    } else {
        tokenize_line_with_state(line, state, scope_stack, dialect, spec_fence)
    }
}

pub(crate) fn looks_like_unified_diff(
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    code: &str,
) -> bool {
    if let Some(h) = language_hint.map(str::trim).filter(|s| !s.is_empty()) {
        return h.eq_ignore_ascii_case("diff") || h.eq_ignore_ascii_case("patch");
    }
    if let Some(p) = path_hint.map(str::trim).filter(|s| !s.is_empty()) {
        return std::path::Path::new(p).extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("diff") || ext.eq_ignore_ascii_case("patch")
        });
    }
    let mut has_minus = false;
    let mut has_plus = false;
    for line in code.lines().take(20) {
        if redstart_protocol::diff_domain::is_diff_hunk_header_with_space(line) {
            return true;
        }
        if line.starts_with("--- ") {
            has_minus = true;
        }
        if line.starts_with("+++ ") {
            has_plus = true;
        }
    }
    has_minus && has_plus
}

pub(crate) fn parse_hunk_counts(line: &str) -> Option<(usize, usize)> {
    redstart_protocol::diff_domain::parse_diff_hunk_counts(line)
        .map(|c| (c.old_count as usize, c.new_count as usize))
}

pub(crate) fn is_diff_file_boundary(line: &str) -> bool {
    redstart_protocol::diff_domain::is_diff_file_boundary(line)
}

pub(crate) fn is_hunk_header(line: &str) -> bool {
    redstart_protocol::diff_domain::is_diff_hunk_header(line)
}

pub(crate) fn is_file_header_transition(lines: &[&str], idx: usize) -> bool {
    redstart_protocol::diff_domain::is_diff_file_header_transition(lines, idx)
}

fn is_diff_meta_line(line: &str) -> bool {
    is_diff_file_boundary(line)
        || line.starts_with("index ")
        || line.starts_with("mode ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
        || line.starts_with("rename from ")
        || line.starts_with("rename to ")
        || line.starts_with("Binary files ")
}

pub(crate) fn extract_diff_header_path(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("+++ ") {
        let path = rest.split('\t').next()?.trim();
        return path
            .strip_prefix("b/")
            .or(Some(path))
            .filter(|p| *p != "/dev/null");
    }
    if let Some(rest) = line.strip_prefix("--- ") {
        let path = rest.split('\t').next()?.trim();
        return path
            .strip_prefix("a/")
            .or(Some(path))
            .filter(|p| *p != "/dev/null");
    }
    if let Some(rest) = line.strip_prefix("diff --git ") {
        let b_part = rest.split(" b/").nth(1)?;
        return Some(b_part.trim());
    }
    if let Some(rest) = line
        .strip_prefix("diff --cc ")
        .or_else(|| line.strip_prefix("diff --combined "))
    {
        let trimmed = rest.trim();
        return (!trimmed.is_empty()).then_some(trimmed);
    }
    None
}

fn append_shifted_tokens(dest: &mut Vec<[u32; 3]>, tokens: Vec<[u32; 3]>, shift: u32) {
    for [start, len, kind] in tokens {
        push_coalesced(dest, start.saturating_add(shift), len, kind);
    }
}
