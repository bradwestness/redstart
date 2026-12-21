//! Pure JSON-RPC payload parsers and summary formatters for LSP responses/notifications.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;

use super::{
    LspDiagnosticItem, LspDiagnosticsSnapshot, LspFileDiagnosticsSummary, LspHoverResult,
    LspLocationItem, LspSeverity, LspSymbolItem, MAX_LSP_DIAGNOSTICS, MAX_LSP_LOCATIONS,
    MAX_LSP_SYMBOLS, MAX_LSP_TEXT_CHARS, file_uri_to_relative_path,
};

fn truncate_clean(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn to_one_based(raw: Option<u64>) -> u32 {
    raw.and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0)
        .saturating_add(1)
}

/// Parses an LSP `textDocument/publishDiagnostics` `params` object (or a raw diagnostics array
/// with `uri`) into normalized [`LspDiagnosticItem`] records.
#[must_use]
pub fn parse_publish_diagnostics(
    params: &Value,
    workspace_root: &Path,
) -> Option<(String, Vec<LspDiagnosticItem>)> {
    let uri = params.get("uri").and_then(Value::as_str)?.trim();
    if uri.is_empty() {
        return None;
    }
    let rel_path = file_uri_to_relative_path(uri, workspace_root);
    let raw_items = params
        .get("diagnostics")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut items = Vec::with_capacity(raw_items.len().min(MAX_LSP_DIAGNOSTICS));
    for d in raw_items.iter().take(MAX_LSP_DIAGNOSTICS) {
        let Some(message) = d
            .get("message")
            .and_then(Value::as_str)
            .map(|s| truncate_clean(s, 1024))
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let range = d.get("range");
        let start = range.and_then(|r| r.get("start"));
        let end = range.and_then(|r| r.get("end"));
        let line = to_one_based(start.and_then(|p| p.get("line")).and_then(Value::as_u64));
        let col = to_one_based(
            start
                .and_then(|p| p.get("character"))
                .and_then(Value::as_u64),
        );
        let end_line = end
            .and_then(|p| p.get("line"))
            .and_then(Value::as_u64)
            .map(|n| to_one_based(Some(n)));
        let end_col = end
            .and_then(|p| p.get("character"))
            .and_then(Value::as_u64)
            .map(|n| to_one_based(Some(n)));
        let severity = d
            .get("severity")
            .and_then(Value::as_u64)
            .map_or(LspSeverity::Error, LspSeverity::from_lsp_number);
        let code = match d.get("code") {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(truncate_clean(s, 64)),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        };
        let source = d
            .get("source")
            .and_then(Value::as_str)
            .map(|s| truncate_clean(s, 64))
            .filter(|s| !s.is_empty());
        items.push(LspDiagnosticItem {
            path: rel_path.clone(),
            line,
            col,
            end_line,
            end_col,
            severity,
            code,
            source,
            message,
        });
    }
    Some((rel_path, items))
}

/// Aggregates diagnostics into sorted per-file summaries and totals (`Error` before `Warning`,
/// then alphabetical by path).
#[must_use]
pub fn summarize_diagnostics_by_file(
    items: &[LspDiagnosticItem],
) -> (Vec<LspFileDiagnosticsSummary>, u32, u32) {
    let mut by_file: BTreeMap<&str, (u32, u32, u32, u32)> = BTreeMap::new();
    let mut total_errors: u32 = 0;
    let mut total_warnings: u32 = 0;
    for d in items {
        let entry = by_file.entry(d.path.as_str()).or_default();
        match d.severity {
            LspSeverity::Error => {
                entry.0 = entry.0.saturating_add(1);
                total_errors = total_errors.saturating_add(1);
            }
            LspSeverity::Warning => {
                entry.1 = entry.1.saturating_add(1);
                total_warnings = total_warnings.saturating_add(1);
            }
            LspSeverity::Information => entry.2 = entry.2.saturating_add(1),
            LspSeverity::Hint => entry.3 = entry.3.saturating_add(1),
        }
    }
    let mut summaries: Vec<LspFileDiagnosticsSummary> = by_file
        .into_iter()
        .map(
            |(path, (errors, warnings, infos, hints))| LspFileDiagnosticsSummary {
                path: path.to_owned(),
                errors,
                warnings,
                infos,
                hints,
            },
        )
        .collect();
    summaries.sort_by(|a, b| {
        b.errors
            .cmp(&a.errors)
            .then_with(|| b.warnings.cmp(&a.warnings))
            .then_with(|| a.path.cmp(&b.path))
    });
    (summaries, total_errors, total_warnings)
}

/// Parses an LSP `textDocument/definition` or `textDocument/references` result (`Location`,
/// `Location[]`, or `LocationLink[]`).
#[must_use]
pub fn parse_locations(result: &Value, workspace_root: &Path) -> Vec<LspLocationItem> {
    let mut out = Vec::new();
    match result {
        Value::Object(_) => {
            if let Some(loc) = parse_single_location(result, workspace_root) {
                out.push(loc);
            }
        }
        Value::Array(arr) => {
            for entry in arr.iter().take(MAX_LSP_LOCATIONS) {
                if let Some(loc) = parse_single_location(entry, workspace_root) {
                    out.push(loc);
                }
            }
        }
        _ => {}
    }
    out
}

fn parse_single_location(val: &Value, workspace_root: &Path) -> Option<LspLocationItem> {
    let uri = val
        .get("uri")
        .or_else(|| val.get("targetUri"))
        .and_then(Value::as_str)?;
    let range = val
        .get("range")
        .or_else(|| val.get("targetSelectionRange"))
        .or_else(|| val.get("targetRange"))?;
    let start = range.get("start")?;
    Some(LspLocationItem {
        path: file_uri_to_relative_path(uri, workspace_root),
        line: to_one_based(start.get("line").and_then(Value::as_u64)),
        col: to_one_based(start.get("character").and_then(Value::as_u64)),
        preview: None,
    })
}

/// Parses an LSP `textDocument/documentSymbol` (`DocumentSymbol[]` or `SymbolInformation[]`) or
/// `workspace/symbol` result into flat, bounded [`LspSymbolItem`] records.
#[must_use]
pub fn parse_symbols(
    result: &Value,
    default_rel_path: &str,
    workspace_root: &Path,
) -> Vec<LspSymbolItem> {
    let Some(arr) = result.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in arr {
        if out.len() >= MAX_LSP_SYMBOLS {
            break;
        }
        collect_symbol_recursive(entry, None, default_rel_path, workspace_root, &mut out);
    }
    out
}

fn collect_symbol_recursive(
    val: &Value,
    parent_name: Option<&str>,
    default_rel_path: &str,
    workspace_root: &Path,
    out: &mut Vec<LspSymbolItem>,
) {
    if out.len() >= MAX_LSP_SYMBOLS {
        return;
    }
    let Some(name) = val
        .get("name")
        .and_then(Value::as_str)
        .map(|s| truncate_clean(s, 160))
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let kind_num = val.get("kind").and_then(Value::as_u64).unwrap_or(0);
    let kind = symbol_kind_label(kind_num).to_owned();

    if let Some(loc) = val.get("location") {
        // SymbolInformation / WorkspaceSymbol
        let path = loc.get("uri").and_then(Value::as_str).map_or_else(
            || default_rel_path.to_owned(),
            |u| file_uri_to_relative_path(u, workspace_root),
        );
        let start = loc.get("range").and_then(|r| r.get("start"));
        let container_name = val
            .get("containerName")
            .and_then(Value::as_str)
            .map(|s| truncate_clean(s, 160))
            .filter(|s| !s.is_empty())
            .or_else(|| parent_name.map(ToOwned::to_owned));
        out.push(LspSymbolItem {
            name,
            kind,
            container_name,
            path,
            line: to_one_based(start.and_then(|p| p.get("line")).and_then(Value::as_u64)),
            col: to_one_based(
                start
                    .and_then(|p| p.get("character"))
                    .and_then(Value::as_u64),
            ),
        });
        return;
    }

    // DocumentSymbol (hierarchical)
    let start = val
        .get("selectionRange")
        .or_else(|| val.get("range"))
        .and_then(|r| r.get("start"));
    out.push(LspSymbolItem {
        name: name.clone(),
        kind,
        container_name: parent_name.map(ToOwned::to_owned),
        path: default_rel_path.to_owned(),
        line: to_one_based(start.and_then(|p| p.get("line")).and_then(Value::as_u64)),
        col: to_one_based(
            start
                .and_then(|p| p.get("character"))
                .and_then(Value::as_u64),
        ),
    });
    if let Some(children) = val.get("children").and_then(Value::as_array) {
        for child in children {
            if out.len() >= MAX_LSP_SYMBOLS {
                break;
            }
            collect_symbol_recursive(child, Some(&name), default_rel_path, workspace_root, out);
        }
    }
}

const fn symbol_kind_label(kind: u64) -> &'static str {
    match kind {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        22 => "enum_member",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type_param",
        _ => "symbol",
    }
}

/// Parses an LSP `textDocument/hover` result (`MarkupContent`, `MarkedString`, or array).
#[must_use]
pub fn parse_hover(result: &Value) -> Option<LspHoverResult> {
    let contents_val = result.get("contents")?;
    let mut parts = Vec::new();
    extract_hover_text(contents_val, &mut parts);
    let combined = truncate_clean(&parts.join("\n\n"), MAX_LSP_TEXT_CHARS);
    if combined.is_empty() {
        return None;
    }
    let start = result.get("range").and_then(|r| r.get("start"));
    Some(LspHoverResult {
        contents: combined,
        range_line: start
            .and_then(|p| p.get("line"))
            .and_then(Value::as_u64)
            .map(|n| to_one_based(Some(n))),
        range_col: start
            .and_then(|p| p.get("character"))
            .and_then(Value::as_u64)
            .map(|n| to_one_based(Some(n))),
    })
}

fn extract_hover_text(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_owned()),
        Value::Object(obj) => {
            if let Some(v) = obj
                .get("value")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                if let Some(lang) = obj
                    .get("language")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    out.push(format!("```{lang}\n{}\n```", v.trim()));
                } else {
                    out.push(v.trim().to_owned());
                }
            }
        }
        Value::Array(arr) => {
            for item in arr.iter().take(16) {
                extract_hover_text(item, out);
            }
        }
        _ => {}
    }
}

/// Formats an [`LspDiagnosticsSnapshot`] as compact token-efficient lines (`path:line:col [sev] msg`).
#[must_use]
pub fn format_diagnostics_compact(snap: &LspDiagnosticsSnapshot) -> String {
    if !snap.available {
        return "No language server available for this workspace/file.".to_owned();
    }
    if snap.items.is_empty() {
        return format!(
            "0 errors, 0 warnings ({})",
            snap.server_name.as_deref().unwrap_or("lsp")
        );
    }
    let mut out = format!(
        "{} error(s), {} warning(s) ({}):",
        snap.total_errors,
        snap.total_warnings,
        snap.server_name.as_deref().unwrap_or("lsp")
    );
    for item in &snap.items {
        let code_part = item.code.as_deref().map_or_default(|c| format!(" ({c})"));
        let _ = write!(
            out,
            "\n{}:{}:{} [{}]{} {}",
            item.path,
            item.line,
            item.col,
            item.severity.as_str(),
            code_part,
            item.message
        );
    }
    if snap.truncated {
        out.push_str("\n… (truncated)");
    }
    out
}
