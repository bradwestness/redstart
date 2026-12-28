//! Pure-Rust semantic syntax tokenizer for Terrane S-expression IR (`.trn`).

use crate::highlight::{push_coalesced, token_kind, utf16_units};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectNext {
    None,
    Namespace,
    UseAliasOrNone,
    FunctionName,
    TypeName,
    ConstName,
    HostFn,
}

/// Tokenizes one line of Terrane S-expression IR (`.trn`) into UTF-16 semantic spans.
#[must_use]
pub(crate) fn tokenize_terrane_line(line: &str) -> Vec<[u32; 3]> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut utf16_pos = 0u32;
    let mut after_open_paren = false;
    let mut expect = ExpectNext::None;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b';' {
            push_coalesced(
                &mut out,
                utf16_pos,
                utf16_units(&line[i..]),
                token_kind::COMMENT,
            );
            break;
        }
        if b.is_ascii_whitespace() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            utf16_pos = utf16_pos.saturating_add(u32::try_from(i - start).unwrap_or(0));
            continue;
        }
        if b == b'"' || (b == b'b' && bytes.get(i + 1) == Some(&b'"')) {
            let start = i;
            i = scan_string_end(bytes, i);
            let len_u16 = utf16_units(&line[start..i]);
            push_coalesced(&mut out, utf16_pos, len_u16, token_kind::STRING);
            utf16_pos = utf16_pos.saturating_add(len_u16);
            after_open_paren = false;
            expect = ExpectNext::None;
            continue;
        }
        if b == b'(' || b == b')' {
            after_open_paren = b == b'(';
            expect = ExpectNext::None;
            i += 1;
            utf16_pos = utf16_pos.saturating_add(1);
            continue;
        }
        if b == b'?'
            && bytes
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            let start = i;
            i += 2;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let len_u16 = u32::try_from(i - start).unwrap_or(0);
            push_coalesced(&mut out, utf16_pos, len_u16, token_kind::ANNOTATION);
            utf16_pos = utf16_pos.saturating_add(len_u16);
            after_open_paren = false;
            expect = ExpectNext::None;
            continue;
        }
        if is_number_start(bytes, i) {
            let start = i;
            i = scan_number_end(bytes, i);
            let len_u16 = u32::try_from(i - start).unwrap_or(0);
            push_coalesced(&mut out, utf16_pos, len_u16, token_kind::NUMBER);
            utf16_pos = utf16_pos.saturating_add(len_u16);
            after_open_paren = false;
            expect = ExpectNext::None;
            continue;
        }
        if is_atom_start(b) {
            let start = i;
            i = scan_atom_end(bytes, i);
            let atom = &line[start..i];
            let len_u16 = u32::try_from(atom.len()).unwrap_or(0);
            classify_terrane_atom(
                &mut out,
                atom,
                utf16_pos,
                len_u16,
                &mut after_open_paren,
                &mut expect,
            );
            utf16_pos = utf16_pos.saturating_add(len_u16);
            continue;
        }
        let ch = line[i..].chars().next().unwrap_or('\0');
        let ch_utf8 = ch.len_utf8().max(1);
        let ch_u16 = u32::try_from(ch.len_utf16()).unwrap_or(1);
        i += ch_utf8;
        utf16_pos = utf16_pos.saturating_add(ch_u16);
        after_open_paren = false;
        expect = ExpectNext::None;
    }

    out
}

fn scan_string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = if bytes.get(start) == Some(&b'b') {
        start + 2
    } else {
        start + 1
    };
    let mut escaped = false;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if escaped {
            escaped = false;
        } else if c == b'\\' {
            escaped = true;
        } else if c == b'"' {
            break;
        }
    }
    i
}

fn is_number_start(bytes: &[u8], idx: usize) -> bool {
    let b = bytes[idx];
    b.is_ascii_digit() || (b == b'-' && bytes.get(idx + 1).is_some_and(u8::is_ascii_digit))
}

fn scan_number_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    if bytes[i] == b'-' {
        i += 1;
    }
    if bytes.get(i) == Some(&b'0') && bytes.get(i + 1).is_some_and(|&c| c == b'x' || c == b'X') {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    i
}

const fn is_atom_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn scan_atom_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'/' | b'-' | b'.' | b':') {
            i += 1;
        } else {
            break;
        }
    }
    i
}

fn classify_terrane_atom(
    out: &mut Vec<[u32; 3]>,
    atom: &str,
    utf16_pos: u32,
    len_u16: u32,
    after_open_paren: &mut bool,
    expect: &mut ExpectNext,
) {
    let was_head = *after_open_paren;
    *after_open_paren = false;

    if *expect != ExpectNext::None {
        let next_expect = match *expect {
            ExpectNext::Namespace => {
                push_coalesced(out, utf16_pos, len_u16, token_kind::TYPE);
                ExpectNext::UseAliasOrNone
            }
            ExpectNext::UseAliasOrNone if atom == "as" => {
                push_coalesced(out, utf16_pos, len_u16, token_kind::KEYWORD);
                ExpectNext::Namespace
            }
            ExpectNext::FunctionName | ExpectNext::HostFn => {
                if let Some((ns, member)) = atom.split_once("::")
                    && !ns.is_empty()
                    && !member.is_empty()
                {
                    let ns_len = u32::try_from(ns.len()).unwrap_or(0);
                    let mem_len = u32::try_from(member.len()).unwrap_or(0);
                    push_coalesced(out, utf16_pos, ns_len, token_kind::TYPE);
                    push_coalesced(
                        out,
                        utf16_pos.saturating_add(ns_len),
                        2,
                        token_kind::OPERATOR,
                    );
                    push_coalesced(
                        out,
                        utf16_pos.saturating_add(ns_len).saturating_add(2),
                        mem_len,
                        token_kind::FUNCTION,
                    );
                } else {
                    push_coalesced(out, utf16_pos, len_u16, token_kind::FUNCTION);
                }
                ExpectNext::None
            }
            ExpectNext::TypeName => {
                push_coalesced(out, utf16_pos, len_u16, token_kind::TYPE);
                ExpectNext::None
            }
            ExpectNext::ConstName => {
                push_coalesced(out, utf16_pos, len_u16, token_kind::PROPERTY);
                ExpectNext::None
            }
            ExpectNext::UseAliasOrNone | ExpectNext::None => ExpectNext::None,
        };
        let handled = !matches!(*expect, ExpectNext::UseAliasOrNone) || atom == "as";
        *expect = next_expect;
        if handled {
            return;
        }
    }

    if let Some((ns, member)) = atom.split_once("::")
        && !ns.is_empty()
        && !member.is_empty()
    {
        let ns_len = u32::try_from(ns.len()).unwrap_or(0);
        let mem_len = u32::try_from(member.len()).unwrap_or(0);
        push_coalesced(out, utf16_pos, ns_len, token_kind::TYPE);
        push_coalesced(
            out,
            utf16_pos.saturating_add(ns_len),
            2,
            token_kind::OPERATOR,
        );
        let mem_kind = if is_upper_snake(member) {
            token_kind::PROPERTY
        } else {
            token_kind::FUNCTION
        };
        push_coalesced(
            out,
            utf16_pos.saturating_add(ns_len).saturating_add(2),
            mem_len,
            mem_kind,
        );
        return;
    }

    if was_head && classify_head_keyword(out, atom, utf16_pos, len_u16, expect) {
        return;
    }

    if is_primitive_type(atom) {
        push_coalesced(out, utf16_pos, len_u16, token_kind::TYPE);
    } else if matches!(atom, "true" | "false") {
        push_coalesced(out, utf16_pos, len_u16, token_kind::KEYWORD);
    } else if is_upper_snake(atom) {
        push_coalesced(out, utf16_pos, len_u16, token_kind::PROPERTY);
    } else if atom.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
        push_coalesced(out, utf16_pos, len_u16, token_kind::TYPE);
    }
}

fn classify_head_keyword(
    out: &mut Vec<[u32; 3]>,
    atom: &str,
    utf16_pos: u32,
    len_u16: u32,
    expect: &mut ExpectNext,
) -> bool {
    let next_opt = match atom {
        "module" | "use" => Some(ExpectNext::Namespace),
        "fn" | "ghost_fn" | "call" => Some(ExpectNext::FunctionName),
        "struct" | "enum" | "fn_type" | "variant" => Some(ExpectNext::TypeName),
        "const" => Some(ExpectNext::ConstName),
        "host" => Some(ExpectNext::HostFn),
        _ => None,
    };
    if let Some(next) = next_opt {
        push_coalesced(out, utf16_pos, len_u16, token_kind::KEYWORD);
        *expect = next;
        return true;
    }
    let kind = if is_contract_keyword(atom) {
        token_kind::ANNOTATION
    } else if is_control_or_ownership_keyword(atom) {
        token_kind::KEYWORD
    } else if is_operator_intrinsic(atom) {
        token_kind::OPERATOR
    } else if is_builtin_intrinsic(atom) {
        token_kind::FUNCTION
    } else {
        return false;
    };
    push_coalesced(out, utf16_pos, len_u16, kind);
    true
}

fn is_upper_snake(s: &str) -> bool {
    s.len() >= 2
        && s.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn is_contract_keyword(atom: &str) -> bool {
    matches!(
        atom,
        "req" | "ens" | "inv" | "decreases" | "assert" | "lemma" | "old"
    )
}

fn is_control_or_ownership_keyword(atom: &str) -> bool {
    matches!(
        atom,
        "params"
            | "eff"
            | "ret"
            | "body"
            | "field"
            | "let"
            | "let_mut"
            | "set"
            | "set_field"
            | "if"
            | "then"
            | "elif"
            | "else"
            | "while"
            | "for"
            | "switch"
            | "match"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "do"
            | "arena_scope"
            | "scope"
            | "spawn"
            | "join"
            | "race"
            | "select"
            | "lambda"
            | "closure"
            | "fn_ref"
            | "cap"
            | "call_fn"
            | "hole"
            | "val"
            | "mv"
            | "ref"
            | "mut"
    )
}

fn is_operator_intrinsic(atom: &str) -> bool {
    matches!(
        atom,
        "add"
            | "sub"
            | "mul"
            | "div"
            | "rem"
            | "neg"
            | "band"
            | "bor"
            | "bxor"
            | "shl"
            | "shr"
            | "shr_u"
            | "eq"
            | "ne"
            | "lt"
            | "le"
            | "gt"
            | "ge"
            | "and"
            | "or"
            | "not"
            | "implies"
            | "forall"
            | "exists"
            | "fadd"
            | "fsub"
            | "fmul"
            | "fdiv"
            | "fmin"
            | "fmax"
            | "fabs"
            | "fneg"
            | "fsqrt"
            | "ffloor"
            | "fceil"
            | "ftrunc"
            | "fnearest"
            | "feq"
            | "fne"
            | "flt"
            | "fle"
            | "fgt"
            | "fge"
    )
}

fn is_builtin_intrinsic(atom: &str) -> bool {
    matches!(
        atom,
        "i64_to_f64"
            | "f64_to_i64"
            | "f64_to_bits"
            | "f64_from_bits"
            | "alloc"
            | "alloc_bytes"
            | "len"
            | "load"
            | "store"
            | "load_u8"
            | "store_u8"
            | "copy_bytes"
            | "subslice_bytes"
            | "subslice_buf"
            | "new"
            | "get"
            | "make"
            | "tag"
            | "simd_xor_bytes"
            | "simd_find_u8"
            | "simd_add_i64"
            | "simd_sub_i64"
            | "simd_sum_i64"
            | "simd_add_f64"
            | "simd_mul_f64"
            | "simd_dot_f64"
    )
}

pub(crate) fn is_primitive_type(atom: &str) -> bool {
    matches!(atom, "i64" | "f64" | "bool" | "bytes" | "buf" | "unit")
}

#[cfg(test)]
#[path = "highlight_terrane_tests.rs"]
mod tests;
