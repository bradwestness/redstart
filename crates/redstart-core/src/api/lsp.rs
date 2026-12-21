//! Shared typed REST API client and JSON parsers for Host-Side Pooled LSP Diagnostics
//! (`/api/workspace/diagnostics`).

use redstart_protocol::lsp::{
    LspDiagnosticItem, LspDiagnosticsSnapshot, LspFileDiagnosticsSummary,
};

use reqwest::Method;

use crate::http_client::{HttpRequestSpec, MAX_JSON_RESPONSE_BYTES, percent_encode, request_bytes};

/// Cold-spawn-safe read timeout for `/api/workspace/diagnostics` (exceeds server `INIT_TIMEOUT`
/// of 12 s plus push-diagnostics publish wait).
const LSP_DIAGNOSTICS_READ_TIMEOUT_MS: u64 = 15_000;

/// UniFFI-exported single normalized diagnostic item (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreLspDiagnosticItem {
    pub path: String,
    pub line: u32,
    pub col: u32,
    pub severity: String,
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
}

impl From<LspDiagnosticItem> for CoreLspDiagnosticItem {
    fn from(item: LspDiagnosticItem) -> Self {
        Self {
            path: item.path,
            line: item.line,
            col: item.col,
            severity: item.severity.as_str().to_owned(),
            code: item.code,
            source: item.source,
            message: item.message,
        }
    }
}

/// UniFFI-exported per-file diagnostic badge summary.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreLspFileDiagnostics {
    pub path: String,
    pub errors: u32,
    pub warnings: u32,
    pub infos: u32,
    pub hints: u32,
}

impl From<LspFileDiagnosticsSummary> for CoreLspFileDiagnostics {
    fn from(summary: LspFileDiagnosticsSummary) -> Self {
        Self {
            path: summary.path,
            errors: summary.errors,
            warnings: summary.warnings,
            infos: summary.infos,
            hints: summary.hints,
        }
    }
}

/// UniFFI-exported workspace diagnostics snapshot shared across Android and future native clients.
#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct CoreLspDiagnosticsSnapshot {
    pub language: Option<String>,
    pub server_name: Option<String>,
    pub available: bool,
    pub total_errors: u32,
    pub total_warnings: u32,
    pub truncated: bool,
    pub files: Vec<CoreLspFileDiagnostics>,
    pub items: Vec<CoreLspDiagnosticItem>,
}

impl From<LspDiagnosticsSnapshot> for CoreLspDiagnosticsSnapshot {
    fn from(snap: LspDiagnosticsSnapshot) -> Self {
        Self {
            language: snap.language,
            server_name: snap.server_name,
            available: snap.available,
            total_errors: snap.total_errors,
            total_warnings: snap.total_warnings,
            truncated: snap.truncated,
            files: snap.files.into_iter().map(Into::into).collect(),
            items: snap.items.into_iter().map(Into::into).collect(),
        }
    }
}

/// Parses a `GET /api/workspace/diagnostics` JSON payload via `redstart-protocol`.
#[uniffi::export]
#[must_use]
pub fn core_parse_workspace_diagnostics_json(raw_json: &str) -> CoreLspDiagnosticsSnapshot {
    serde_json::from_str::<LspDiagnosticsSnapshot>(raw_json)
        .map_or_default(CoreLspDiagnosticsSnapshot::from)
}

/// Fetches workspace diagnostics from `GET /api/workspace/diagnostics`.
/// Returns `None` on invalid inputs or transport/HTTP error.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_fetch_workspace_diagnostics(
    ws_url: String,
    token: Option<String>,
    cwd: Option<String>,
    path: Option<String>,
    severity: Option<String>,
) -> Option<CoreLspDiagnosticsSnapshot> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(c) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("cwd={}", percent_encode(c)));
    }
    if let Some(p) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("path={}", percent_encode(p)));
    }
    if let Some(s) = severity.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("severity={}", percent_encode(s)));
    }
    let query = parts.join("&");
    let bytes = request_bytes(&HttpRequestSpec {
        ws_url: &ws_url,
        token: token.as_deref(),
        method: Method::GET,
        endpoint: "/api/workspace/diagnostics",
        query_string: &query,
        body: None,
        read_timeout_ms: LSP_DIAGNOSTICS_READ_TIMEOUT_MS,
        max_bytes: Some(MAX_JSON_RESPONSE_BYTES),
        stop_on_non_404: true,
    })
    .ok()?;
    let raw = String::from_utf8(bytes).ok()?;
    Some(core_parse_workspace_diagnostics_json(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_workspace_diagnostics_snapshot_and_handles_invalid_json() {
        let json = serde_json::json!({
            "language": "rust",
            "server_name": "rust-analyzer",
            "available": true,
            "total_errors": 2,
            "total_warnings": 1,
            "truncated": false,
            "files": [
                { "path": "src/lib.rs", "errors": 2, "warnings": 1, "infos": 0, "hints": 0 }
            ],
            "items": [
                {
                    "path": "src/lib.rs",
                    "line": 12,
                    "col": 5,
                    "severity": "error",
                    "code": "E0308",
                    "source": "rustc",
                    "message": "mismatched types"
                }
            ]
        })
        .to_string();

        let snap = core_parse_workspace_diagnostics_json(&json);
        assert!(snap.available);
        assert_eq!(snap.language.as_deref(), Some("rust"));
        assert_eq!(snap.server_name.as_deref(), Some("rust-analyzer"));
        assert_eq!(snap.total_errors, 2);
        assert_eq!(snap.total_warnings, 1);
        assert_eq!(snap.files.len(), 1);
        assert_eq!(snap.files[0].path, "src/lib.rs");
        assert_eq!(snap.items.len(), 1);
        assert_eq!(snap.items[0].severity, "error");
        assert_eq!(snap.items[0].line, 12);

        let fallback = core_parse_workspace_diagnostics_json("not-json");
        assert!(!fallback.available);
        assert_eq!(fallback.total_errors, 0);
        assert_eq!(fallback.files, Vec::<CoreLspFileDiagnostics>::new());
    }

    #[test]
    fn lsp_diagnostics_timeout_exceeds_cold_server_init_budget() {
        const {
            assert!(
                LSP_DIAGNOSTICS_READ_TIMEOUT_MS >= 15_000,
                "diagnostics HTTP read timeout must cover cold LSP server initialization"
            );
        }
    }
}
