use syntect::parsing::{Scope, ScopeStack, SyntaxReference, SyntaxSet};

use crate::highlight::{
    MAX_LINE_TOKENIZE_BYTES, push_coalesced, token_kind, utf16_units, whole_line_span,
};

const MAX_FIRST_LINE_PROBE_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialectEnrichment {
    None,
    Kotlin,
    TypeScript,
    Toml,
    Terrane,
    TerraneSpec,
}

pub(crate) struct ResolvedSyntax {
    pub syntax: &'static SyntaxReference,
    pub display_name: &'static str,
    pub dialect: DialectEnrichment,
}

pub(crate) fn resolve_syntax(
    ss: &'static SyntaxSet,
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    code: &str,
) -> ResolvedSyntax {
    if let Some(found) = language_hint.and_then(|h| lookup_by_token(ss, h)) {
        return found;
    }
    if let Some(found) = path_hint.and_then(|p| lookup_by_path(ss, p)) {
        return found;
    }
    if let Some(first) = code.lines().next()
        && first.len() <= MAX_LINE_TOKENIZE_BYTES
    {
        let probe = utf8_prefix(first, MAX_FIRST_LINE_PROBE_BYTES);
        if let Some(syntax) = ss.find_syntax_by_first_line(probe) {
            return ResolvedSyntax {
                syntax,
                display_name: canonical_display_name(&syntax.name),
                dialect: DialectEnrichment::None,
            };
        }
    }
    ResolvedSyntax {
        syntax: ss.find_syntax_plain_text(),
        display_name: "Plain Text",
        dialect: DialectEnrichment::None,
    }
}

fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn lookup_by_path(ss: &'static SyntaxSet, raw_path: &str) -> Option<ResolvedSyntax> {
    let clean = raw_path
        .trim()
        .split('\t')
        .next()
        .unwrap_or("")
        .split("  ")
        .next()
        .unwrap_or("")
        .trim_matches('"');
    let file_name = clean.rsplit(['/', '\\']).next().unwrap_or(clean);
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name.ends_with(".trn.v.md") {
        return lookup_by_token(ss, "terrane-spec");
    }
    if lower_name == "cargo.toml"
        || std::path::Path::new(&lower_name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
    {
        return lookup_by_token(ss, "toml");
    }
    if lower_name == "dockerfile"
        || lower_name == "containerfile"
        || lower_name.starts_with("dockerfile.")
    {
        return lookup_by_token(ss, "sh");
    }
    if lower_name == "makefile" || lower_name == "justfile" {
        return lookup_by_token(ss, "makefile");
    }
    let ext = file_name.rsplit_once('.').map(|(_, e)| e)?;
    lookup_by_token(ss, ext)
}

fn lookup_by_token(ss: &'static SyntaxSet, raw: &str) -> Option<ResolvedSyntax> {
    let norm = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    if norm.is_empty() {
        return None;
    }
    if let Some(special) = lookup_special_dialect(ss, &norm) {
        return Some(special);
    }
    let mapped = match norm.as_str() {
        "rs" | "rust" => "rs",
        "py" | "python" | "py3" => "py",
        "js" | "mjs" | "cjs" | "jsx" | "javascript" => "js",
        "json" | "jsonl" | "jsonc" => "json",
        "yml" | "yaml" => "yaml",
        "sh" | "bash" | "zsh" | "shell" | "fish" | "ps1" | "powershell" => "sh",
        "html" | "htm" => "html",
        "xml" | "svg" | "xhtml" => "xml",
        "css" | "scss" | "less" => "css",
        "sql" | "sqlite" | "postgres" | "pgsql" => "sql",
        "go" | "golang" => "go",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "c++" => "cpp",
        "cs" | "csharp" | "c#" => "cs",
        "java" => "java",
        "md" | "markdown" => "md",
        "rb" | "ruby" => "rb",
        "php" => "php",
        "lua" => "lua",
        "makefile" | "make" => "Makefile",
        "diff" | "patch" => "diff",
        other => other,
    };
    let syntax = ss
        .find_syntax_by_extension(mapped)
        .or_else(|| ss.find_syntax_by_token(mapped))?;
    if syntax.name == "Plain Text" && norm != "txt" && norm != "text" && norm != "plain" {
        return None;
    }
    Some(ResolvedSyntax {
        syntax,
        display_name: canonical_display_name(&syntax.name),
        dialect: DialectEnrichment::None,
    })
}

fn lookup_special_dialect(ss: &'static SyntaxSet, norm: &str) -> Option<ResolvedSyntax> {
    match norm {
        "kt" | "kts" | "kotlin" => {
            let syntax = ss
                .find_syntax_by_extension("java")
                .unwrap_or_else(|| ss.find_syntax_plain_text());
            Some(ResolvedSyntax {
                syntax,
                display_name: "Kotlin",
                dialect: DialectEnrichment::Kotlin,
            })
        }
        "ts" | "tsx" | "mts" | "cts" | "typescript" => {
            let syntax = ss
                .find_syntax_by_extension("js")
                .unwrap_or_else(|| ss.find_syntax_plain_text());
            Some(ResolvedSyntax {
                syntax,
                display_name: "TypeScript",
                dialect: DialectEnrichment::TypeScript,
            })
        }
        "toml" => {
            let syntax = ss
                .find_syntax_by_extension("yaml")
                .unwrap_or_else(|| ss.find_syntax_plain_text());
            Some(ResolvedSyntax {
                syntax,
                display_name: "TOML",
                dialect: DialectEnrichment::Toml,
            })
        }
        "trn" | "terrane" => Some(ResolvedSyntax {
            syntax: ss.find_syntax_plain_text(),
            display_name: "Terrane",
            dialect: DialectEnrichment::Terrane,
        }),
        "trn.v.md" | "terrane-spec" | "verifiedmark" => Some(ResolvedSyntax {
            syntax: ss.find_syntax_plain_text(),
            display_name: "Terrane Spec",
            dialect: DialectEnrichment::TerraneSpec,
        }),
        _ => None,
    }
}

fn canonical_display_name(name: &str) -> &'static str {
    match name {
        "Rust" => "Rust",
        "Python" => "Python",
        "JavaScript" => "JavaScript",
        "JSON" => "JSON",
        "YAML" => "YAML",
        "Bourne Again Shell (bash)" | "Shell-Unix-Generic" => "Shell",
        "HTML" => "HTML",
        "XML" => "XML",
        "CSS" => "CSS",
        "SQL" => "SQL",
        "Go" => "Go",
        "C" => "C",
        "C++" => "C++",
        "C#" => "C#",
        "Java" => "Java",
        "Markdown" => "Markdown",
        "Ruby" => "Ruby",
        "PHP" => "PHP",
        "Lua" => "Lua",
        "Makefile" => "Makefile",
        "Diff" => "Diff",
        _ => "Code",
    }
}

pub(crate) fn classify_scope_stack(stack: &ScopeStack) -> u32 {
    for scope in stack.as_slice().iter().rev() {
        let kind = classify_single_scope(*scope);
        if kind != token_kind::PLAIN {
            return kind;
        }
    }
    token_kind::PLAIN
}

fn classify_single_scope(scope: Scope) -> u32 {
    let s = scope.build_string();
    if s.starts_with("comment") {
        return token_kind::COMMENT;
    }
    if s.starts_with("string") || s.starts_with("constant.character") {
        return token_kind::STRING;
    }
    if s.starts_with("constant.numeric") {
        return token_kind::NUMBER;
    }
    if s.starts_with("meta.annotation")
        || s.starts_with("meta.attribute")
        || s.starts_with("meta.preprocessor")
        || s.starts_with("entity.name.tag")
        || s.starts_with("variable.annotation")
    {
        return token_kind::ANNOTATION;
    }
    if s.starts_with("keyword.operator") {
        return token_kind::OPERATOR;
    }
    if s.starts_with("keyword")
        || s.starts_with("storage")
        || s.starts_with("constant.language")
        || s.starts_with("variable.language")
    {
        return token_kind::KEYWORD;
    }
    if s.starts_with("entity.name.function")
        || s.starts_with("support.function")
        || s.starts_with("variable.function")
    {
        return token_kind::FUNCTION;
    }
    if s.starts_with("entity.name.type")
        || s.starts_with("entity.name.class")
        || s.starts_with("entity.name.struct")
        || s.starts_with("entity.name.enum")
        || s.starts_with("entity.name.trait")
        || s.starts_with("entity.name.interface")
        || s.starts_with("support.type")
        || s.starts_with("support.class")
    {
        return token_kind::TYPE;
    }
    if s.starts_with("entity.other.attribute-name")
        || s.starts_with("variable.other.member")
        || s.starts_with("variable.other.property")
        || s.starts_with("meta.mapping.key")
    {
        return token_kind::PROPERTY;
    }
    token_kind::PLAIN
}

/// Scans identifier sub-tokens inside an unclassified `PLAIN` slice for Kotlin/TypeScript keywords
/// and built-in type names not covered by their base `TextMate` grammars.
pub(crate) fn push_dialect_enriched_slice(
    out: &mut Vec<[u32; 3]>,
    dialect: DialectEnrichment,
    base_utf16: u32,
    slice: &str,
) {
    if matches!(
        dialect,
        DialectEnrichment::None
            | DialectEnrichment::Toml
            | DialectEnrichment::Terrane
            | DialectEnrichment::TerraneSpec
    ) {
        return;
    }
    let bytes = slice.as_bytes();
    let mut i = 0;
    let mut utf16_cursor = base_utf16;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &slice[start..i];
            let len_u16 = u32::try_from(word.len()).unwrap_or(u32::MAX);
            let kind = match_dialect_word(dialect, word);
            if kind != token_kind::PLAIN {
                push_coalesced(out, utf16_cursor, len_u16, kind);
            }
            utf16_cursor = utf16_cursor.saturating_add(len_u16);
        } else {
            let ch = slice[i..].chars().next().unwrap_or('\0');
            let ch_len = ch.len_utf8().max(1);
            let ch_u16 = u32::try_from(ch.len_utf16()).unwrap_or(1);
            i += ch_len;
            utf16_cursor = utf16_cursor.saturating_add(ch_u16);
        }
    }
}

fn match_dialect_word(dialect: DialectEnrichment, word: &str) -> u32 {
    match dialect {
        DialectEnrichment::Kotlin => match word {
            "fun" | "val" | "var" | "data" | "sealed" | "object" | "companion" | "internal"
            | "suspend" | "inline" | "reified" | "crossinline" | "noinline" | "override"
            | "when" | "in" | "is" | "as" | "by" | "init" | "constructor" | "lateinit"
            | "const" | "typealias" | "operator" | "infix" | "tailrec" | "value" | "open" => {
                token_kind::KEYWORD
            }
            "String" | "Int" | "Long" | "Boolean" | "Float" | "Double" | "Unit" | "Any"
            | "Nothing" | "List" | "Map" | "Set" | "MutableList" | "MutableMap" | "Pair" => {
                token_kind::TYPE
            }
            _ => token_kind::PLAIN,
        },
        DialectEnrichment::TypeScript => match word {
            "interface" | "type" | "readonly" | "namespace" | "declare" | "abstract"
            | "implements" | "keyof" | "infer" | "satisfies" | "as" | "enum" => token_kind::KEYWORD,
            "string" | "number" | "boolean" | "unknown" | "never" | "any" | "void" => {
                token_kind::TYPE
            }
            _ => token_kind::PLAIN,
        },
        DialectEnrichment::None
        | DialectEnrichment::Toml
        | DialectEnrichment::Terrane
        | DialectEnrichment::TerraneSpec => token_kind::PLAIN,
    }
}

pub(crate) fn tokenize_toml_line(line: &str) -> Vec<[u32; 3]> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('#') {
        return whole_line_span(line, token_kind::COMMENT);
    }
    let lead = utf16_units(&line[..line.len() - trimmed.len()]);
    if trimmed.starts_with('[') {
        let mut out = Vec::new();
        let (head, comment) = split_toml_comment(trimmed);
        push_coalesced(&mut out, lead, utf16_units(head), token_kind::TYPE);
        if let Some(cmt) = comment {
            push_coalesced(
                &mut out,
                lead.saturating_add(utf16_units(head)),
                utf16_units(cmt),
                token_kind::COMMENT,
            );
        }
        return out;
    }
    let mut out = Vec::new();
    let (code_part, comment) = split_toml_comment(line);
    if let Some(eq_idx) = code_part.find('=') {
        let key_part = &code_part[..eq_idx];
        let val_part = &code_part[eq_idx + 1..];
        let key_trimmed = key_part.trim();
        if !key_trimmed.is_empty() {
            let key_lead = key_part.len() - key_part.trim_start().len();
            push_coalesced(
                &mut out,
                utf16_units(&key_part[..key_lead]),
                utf16_units(key_trimmed),
                token_kind::PROPERTY,
            );
        }
        let val_start = utf16_units(&code_part[..=eq_idx]);
        let val_trimmed = val_part.trim();
        if !val_trimmed.is_empty() {
            let val_lead = val_part.len() - val_part.trim_start().len();
            let v_kind = if val_trimmed.starts_with('"') || val_trimmed.starts_with('\'') {
                token_kind::STRING
            } else if val_trimmed == "true" || val_trimmed == "false" {
                token_kind::KEYWORD
            } else if val_trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || c == '-')
            {
                token_kind::NUMBER
            } else {
                token_kind::PLAIN
            };
            push_coalesced(
                &mut out,
                val_start.saturating_add(utf16_units(&val_part[..val_lead])),
                utf16_units(val_trimmed),
                v_kind,
            );
        }
    }
    if let Some(cmt) = comment {
        push_coalesced(
            &mut out,
            utf16_units(code_part),
            utf16_units(cmt),
            token_kind::COMMENT,
        );
    }
    out
}

fn split_toml_comment(line: &str) -> (&str, Option<&str>) {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return (&line[..idx], Some(&line[idx..])),
            _ => {}
        }
    }
    (line, None)
}
