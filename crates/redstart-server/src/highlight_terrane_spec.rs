//! Pure-Rust semantic syntax tokenizer for Terrane `VerifiedMark` specifications (`.trn.v.md`),
//! including embedded ```` ```trn ```` / ```` ```terrane ```` fenced blocks.

use crate::highlight::{push_coalesced, token_kind, utf16_units};
use crate::highlight_terrane::{is_primitive_type, tokenize_terrane_line};

/// Cross-line fenced code block state while lexing `.trn.v.md` `VerifiedMark` specs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TerraneSpecFence {
    #[default]
    None,
    Terrane,
    Other,
}

/// Tokenizes one line of a Terrane `VerifiedMark` specification (`.trn.v.md`), tracking
/// fenced ```` ```trn ```` / ```` ```terrane ```` blocks across lines.
#[must_use]
pub(crate) fn tokenize_terrane_spec_line(
    line: &str,
    fence: &mut TerraneSpecFence,
) -> Vec<[u32; 3]> {
    let trimmed = line.trim_start();
    let lead_u16 = utf16_units(&line[..line.len() - trimmed.len()]);

    if *fence != TerraneSpecFence::None {
        if trimmed.starts_with("```") && trimmed[3..].trim().is_empty() {
            *fence = TerraneSpecFence::None;
            return vec![[lead_u16, utf16_units(trimmed), token_kind::COMMENT]];
        }
        return match *fence {
            TerraneSpecFence::Terrane => tokenize_terrane_line(line),
            TerraneSpecFence::Other | TerraneSpecFence::None => {
                vec![[0, utf16_units(line), token_kind::STRING]]
            }
        };
    }

    if let Some(lang_raw) = trimmed.strip_prefix("```") {
        let lang = lang_raw.trim().to_ascii_lowercase();
        *fence = if matches!(lang.as_str(), "trn" | "terrane") {
            TerraneSpecFence::Terrane
        } else {
            TerraneSpecFence::Other
        };
        return vec![[lead_u16, utf16_units(trimmed), token_kind::COMMENT]];
    }

    let mut out = Vec::new();
    if let Some(rest) = trimmed.strip_prefix("### ") {
        push_coalesced(&mut out, lead_u16, 3, token_kind::KEYWORD);
        tokenize_export_signature_heading(&mut out, lead_u16.saturating_add(4), rest);
        return out;
    }
    if let Some(rest) = trimmed.strip_prefix("## ") {
        push_coalesced(&mut out, lead_u16, 2, token_kind::KEYWORD);
        let head_word = rest.split_whitespace().next().unwrap_or("");
        let kind = if is_spec_section_name(head_word) {
            token_kind::KEYWORD
        } else {
            token_kind::TYPE
        };
        push_coalesced(
            &mut out,
            lead_u16.saturating_add(3),
            utf16_units(rest),
            kind,
        );
        return out;
    }
    if let Some(rest) = trimmed.strip_prefix("# ") {
        push_coalesced(&mut out, lead_u16, 1, token_kind::KEYWORD);
        push_coalesced(
            &mut out,
            lead_u16.saturating_add(2),
            utf16_units(rest),
            token_kind::TYPE,
        );
        return out;
    }

    if let Some(rest) = trimmed.strip_prefix("- ") {
        let rest_start = lead_u16.saturating_add(2);
        if let Some((clause_len, kind, tail)) = match_spec_clause(rest) {
            push_coalesced(&mut out, rest_start, clause_len, kind);
            tokenize_inline_code(&mut out, rest_start.saturating_add(clause_len), tail);
            return out;
        }
    }

    tokenize_inline_code(&mut out, 0, line);
    out
}

fn is_spec_section_name(word: &str) -> bool {
    matches!(
        word,
        "Permissions"
            | "Dependencies"
            | "Constants"
            | "Invariants"
            | "Limits"
            | "Behavior"
            | "App"
            | "Routes"
            | "Config"
            | "Services"
            | "Grpc"
            | "Interface"
            | "Bindings"
            | "Tests"
            | "Guidance"
    )
}

fn match_spec_clause(rest: &str) -> Option<(u32, u32, &str)> {
    const CONTRACT_CLAUSES: &[&str] = &[
        "Given",
        "Returns",
        "Invariant",
        "Property",
        "Fuzz",
        "Unchecked",
    ];
    const POLICY_CLAUSES: &[&str] = &[
        "Only",
        "Overflow",
        "Wasm size",
        "Memory",
        "Fuel",
        "Max fn params",
        "Max fn branches",
        "Max loop depth",
        "Max fn lines",
        "Max file lines",
        "Id",
        "Name",
        "Icon",
        "TrayIcon",
        "Mode",
        "Theme",
        "Window",
        "Categories",
        "Device",
        "AndroidShell",
        "IosShell",
    ];
    for clause in CONTRACT_CLAUSES {
        if let Some(after) = rest.strip_prefix(clause)
            && (after.starts_with(':') || after.starts_with(' ') || after.is_empty())
        {
            let colon = usize::from(after.starts_with(':'));
            let consumed = clause.len() + colon;
            return Some((
                u32::try_from(consumed).unwrap_or(0),
                token_kind::ANNOTATION,
                &rest[consumed..],
            ));
        }
    }
    for clause in POLICY_CLAUSES {
        if let Some(after) = rest.strip_prefix(clause)
            && after.starts_with(':')
        {
            let consumed = clause.len() + 1;
            return Some((
                u32::try_from(consumed).unwrap_or(0),
                token_kind::PROPERTY,
                &rest[consumed..],
            ));
        }
    }
    None
}

fn tokenize_export_signature_heading(out: &mut Vec<[u32; 3]>, base_u16: u32, rest: &str) {
    if let Some(inner) = rest.strip_prefix('`')
        && let Some(end_tick) = inner.find('`')
    {
        let sig = &inner[..end_tick];
        let sig_base = base_u16.saturating_add(1);
        if let Some(paren) = sig.find('(') {
            push_coalesced(
                out,
                sig_base,
                utf16_units(&sig[..paren]),
                token_kind::FUNCTION,
            );
            if let Some(arrow) = sig[paren..].find("->") {
                let arrow_abs = paren + arrow;
                let arrow_u16 = sig_base.saturating_add(utf16_units(&sig[..arrow_abs]));
                push_coalesced(out, arrow_u16, 2, token_kind::OPERATOR);
                let ret_str = &sig[arrow_abs + 2..];
                let ret_trim = ret_str.trim_start();
                let ret_lead = utf16_units(&ret_str[..ret_str.len() - ret_trim.len()]);
                push_coalesced(
                    out,
                    arrow_u16.saturating_add(2).saturating_add(ret_lead),
                    utf16_units(ret_trim),
                    token_kind::TYPE,
                );
            }
        } else {
            push_coalesced(out, sig_base, utf16_units(sig), token_kind::FUNCTION);
        }
        let tail_start = base_u16.saturating_add(utf16_units(&rest[..=end_tick + 1]));
        tokenize_inline_code(out, tail_start, &rest[end_tick + 2..]);
    } else {
        tokenize_inline_code(out, base_u16, rest);
    }
}

fn tokenize_inline_code(out: &mut Vec<[u32; 3]>, base_u16: u32, text: &str) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut utf16_pos = base_u16;

    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(rel_end) = text[i + 1..].find('`')
        {
            let inner = &text[i + 1..i + 1 + rel_end];
            push_coalesced(out, utf16_pos, 1, token_kind::STRING);
            tokenize_spec_inline_code(out, utf16_pos.saturating_add(1), inner);
            let end_u16 = utf16_pos
                .saturating_add(1)
                .saturating_add(utf16_units(inner));
            push_coalesced(out, end_u16, 1, token_kind::STRING);
            utf16_pos = end_u16.saturating_add(1);
            i += rel_end + 2;
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or('\0');
        i += ch.len_utf8().max(1);
        utf16_pos = utf16_pos.saturating_add(u32::try_from(ch.len_utf16()).unwrap_or(1));
    }
}

fn tokenize_spec_inline_code(out: &mut Vec<[u32; 3]>, base_u16: u32, inner: &str) {
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    let mut utf16_pos = base_u16;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &inner[start..i];
            let len_u16 = u32::try_from(word.len()).unwrap_or(0);
            let kind = if is_spec_inline_keyword(word) {
                token_kind::KEYWORD
            } else if is_primitive_type(word) {
                token_kind::TYPE
            } else {
                token_kind::STRING
            };
            push_coalesced(out, utf16_pos, len_u16, kind);
            utf16_pos = utf16_pos.saturating_add(len_u16);
        } else {
            let ch = inner[i..].chars().next().unwrap_or('\0');
            let ch_u16 = u32::try_from(ch.len_utf16()).unwrap_or(1);
            push_coalesced(out, utf16_pos, ch_u16, token_kind::STRING);
            i += ch.len_utf8().max(1);
            utf16_pos = utf16_pos.saturating_add(ch_u16);
        }
    }
}

fn is_spec_inline_keyword(word: &str) -> bool {
    matches!(
        word,
        "and"
            | "or"
            | "not"
            | "implies"
            | "forall"
            | "exists"
            | "count"
            | "permutation"
            | "result"
            | "old"
            | "len"
            | "tag"
            | "pure"
            | "alloc"
            | "io"
            | "fs"
            | "net"
            | "http"
            | "db"
            | "clock"
            | "rand"
            | "rng"
            | "proc"
            | "async"
            | "smt"
            | "dom"
            | "ffi"
    )
}
