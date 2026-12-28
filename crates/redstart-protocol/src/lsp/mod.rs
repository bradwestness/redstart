//! Shared Language Server Protocol (LSP) framing, URI helpers, language detection, and compact
//! cross-platform diagnostic/symbol/hover models used across `redstart-server`, `redstart-core`
//! (`UniFFI`), Web UI, and Android.

mod parse;

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use parse::{
    format_diagnostics_compact, parse_hover, parse_locations, parse_publish_diagnostics,
    parse_symbols, summarize_diagnostics_by_file,
};

/// Maximum accepted LSP JSON-RPC payload size (8 MiB).
pub const MAX_LSP_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Maximum HTTP-style header block bytes before `\r\n\r\n`.
pub const MAX_LSP_HEADER_BYTES: usize = 4096;
/// Maximum diagnostics returned in a single snapshot.
pub const MAX_LSP_DIAGNOSTICS: usize = 200;
/// Maximum locations returned from definition/references queries.
pub const MAX_LSP_LOCATIONS: usize = 100;
/// Maximum symbols returned from document/workspace symbol queries.
pub const MAX_LSP_SYMBOLS: usize = 200;
/// Maximum characters retained in hover or diagnostic text fields.
pub const MAX_LSP_TEXT_CHARS: usize = 8192;

/// Canonical diagnostic severity ordered from most severe (`Error`) to least (`Hint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LspSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

impl LspSeverity {
    /// Converts LSP numeric severity (`1=Error, 2=Warning, 3=Info, 4=Hint`) to [`Self`].
    #[must_use]
    pub const fn from_lsp_number(num: u64) -> Self {
        match num {
            1 => Self::Error,
            2 => Self::Warning,
            3 => Self::Information,
            _ => Self::Hint,
        }
    }

    /// Parses a user/query severity token (`"error"`, `"warning"`, `"warn"`, `"info"`, `"hint"`).
    #[must_use]
    pub fn parse_filter(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" | "errors" => Some(Self::Error),
            "warn" | "warning" | "warnings" => Some(Self::Warning),
            "info" | "information" => Some(Self::Information),
            "hint" | "hints" => Some(Self::Hint),
            _ => None,
        }
    }

    /// Canonical lowercase wire string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Information => "info",
            Self::Hint => "hint",
        }
    }
}

/// Single normalized LSP diagnostic (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspDiagnosticItem {
    pub path: String,
    pub line: u32,
    pub col: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_col: Option<u32>,
    pub severity: LspSeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub message: String,
}

/// Per-file aggregated diagnostic counts for inline Workspace Inspector badges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspFileDiagnosticsSummary {
    pub path: String,
    pub errors: u32,
    pub warnings: u32,
    pub infos: u32,
    pub hints: u32,
}

/// Cross-platform workspace diagnostics snapshot served by `/api/workspace/diagnostics`
/// and `lsp_diagnostics` MCP tool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspDiagnosticsSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    pub available: bool,
    pub total_errors: u32,
    pub total_warnings: u32,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub files: Vec<LspFileDiagnosticsSummary>,
    #[serde(default)]
    pub items: Vec<LspDiagnosticItem>,
}

/// Normalized jump-to-definition or reference location (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspLocationItem {
    pub path: String,
    pub line: u32,
    pub col: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// Normalized document or workspace symbol item (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspSymbolItem {
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
    pub path: String,
    pub line: u32,
    pub col: u32,
}

/// Normalized hover response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspHoverResult {
    pub contents: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_col: Option<u32>,
}

/// LSP `Content-Length` wire framing errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LspFrameError {
    #[error("LSP header block exceeds {MAX_LSP_HEADER_BYTES} bytes")]
    HeaderTooLarge,
    #[error("missing or invalid LSP Content-Length header")]
    InvalidContentLength,
    #[error("LSP frame exceeds maximum {MAX_LSP_FRAME_BYTES} bytes (got {size})")]
    BodyTooLarge { size: usize },
    #[error("LSP frame body is not valid UTF-8")]
    InvalidUtf8,
}

/// Encodes a JSON-RPC payload into an LSP `Content-Length: N\r\n\r\n<body>` byte frame.
#[must_use]
pub fn encode_lsp_frame(json_body: &str) -> Vec<u8> {
    let header = format!("Content-Length: {}\r\n\r\n", json_body.len());
    let mut out = Vec::with_capacity(header.len() + json_body.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(json_body.as_bytes());
    out
}

/// Attempts to decode one complete LSP frame from the front of `buf`.
///
/// On success, consumes the frame bytes from `buf` and returns `Ok(Some(json_body))`.
/// Returns `Ok(None)` when more bytes are needed.
///
/// # Errors
/// Returns [`LspFrameError`] on malformed headers, oversized frames, or invalid UTF-8.
pub fn try_decode_lsp_frame(buf: &mut Vec<u8>) -> Result<Option<String>, LspFrameError> {
    let Some(header_end) = find_header_end(buf) else {
        if buf.len() > MAX_LSP_HEADER_BYTES {
            return Err(LspFrameError::HeaderTooLarge);
        }
        return Ok(None);
    };
    if header_end > MAX_LSP_HEADER_BYTES {
        return Err(LspFrameError::HeaderTooLarge);
    }
    let header_str =
        std::str::from_utf8(&buf[..header_end]).map_err(|_| LspFrameError::InvalidContentLength)?;
    let mut content_len: Option<usize> = None;
    for line in header_str.split("\r\n") {
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let parsed = val
                .trim()
                .parse::<usize>()
                .map_err(|_| LspFrameError::InvalidContentLength)?;
            content_len = Some(parsed);
        }
    }
    let body_len = content_len.ok_or(LspFrameError::InvalidContentLength)?;
    if body_len > MAX_LSP_FRAME_BYTES {
        return Err(LspFrameError::BodyTooLarge { size: body_len });
    }
    let body_start = header_end + 4;
    let total = body_start.saturating_add(body_len);
    if buf.len() < total {
        return Ok(None);
    }
    let body_bytes = buf[body_start..total].to_vec();
    buf.drain(..total);
    let body = String::from_utf8(body_bytes).map_err(|_| LspFrameError::InvalidUtf8)?;
    Ok(Some(body))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Converts a filesystem path into a canonical percent-encoded `file://` URI.
#[must_use]
pub fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let normalized = raw.replace('\\', "/");
    let stripped = normalized
        .strip_prefix("//?/")
        .unwrap_or(normalized.as_str());
    let mut out = String::from("file://");
    if !stripped.starts_with('/') {
        out.push('/');
    }
    for byte in stripped.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(char::from(byte));
        } else {
            let hi = hex_digit(byte >> 4);
            let lo = hex_digit(byte & 0x0f);
            out.push('%');
            out.push(hi);
            out.push(lo);
        }
    }
    out
}

const fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'A' + (nibble - 10)) as char,
    }
}

/// Converts a `file://` URI into a clean workspace-relative path (or normalized path if outside).
#[must_use]
pub fn file_uri_to_relative_path(uri: &str, workspace_root: &Path) -> String {
    let trimmed = uri.trim();
    let Some(rest) = trimmed.strip_prefix("file://") else {
        return trimmed.to_owned();
    };
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(path_part);
    let normalized = strip_windows_leading_slash(&decoded);
    let root_norm = workspace_root
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned();
    let root_stripped = root_norm
        .strip_prefix("//?/")
        .unwrap_or(root_norm.as_str())
        .trim_end_matches('/');

    if let Some(rel) = normalized.strip_prefix(root_stripped)
        && (rel.is_empty() || rel.starts_with('/'))
    {
        return rel.trim_start_matches('/').to_owned();
    }
    normalized
}

fn strip_windows_leading_slash(decoded: &str) -> String {
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        decoded[1..].to_owned()
    } else {
        decoded.to_owned()
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Detects a canonical LSP language identifier from a file path's extension.
#[must_use]
pub fn detect_language_from_path(path: &str) -> Option<&'static str> {
    let trimmed = path.trim();
    if trimmed.to_ascii_lowercase().ends_with(".trn.v.md") {
        return Some("terrane-spec");
    }
    let ext = Path::new(trimmed)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("rust"),
        "ts" | "tsx" | "mts" | "cts" => Some("typescript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "kt" | "kts" => Some("kotlin"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" => Some("cpp"),
        "trn" => Some("terrane"),
        _ => None,
    }
}
