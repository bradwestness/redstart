//! Golden contract and framing tests for `redstart_protocol::lsp`.

use std::path::Path;

use redstart_protocol::lsp::{
    LspDiagnosticsSnapshot, LspFrameError, LspSeverity, detect_language_from_path,
    encode_lsp_frame, file_uri_to_relative_path, format_diagnostics_compact, parse_hover,
    parse_locations, parse_publish_diagnostics, parse_symbols, path_to_file_uri,
    summarize_diagnostics_by_file, try_decode_lsp_frame,
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct LanguageCase {
    path: String,
    expected: Option<String>,
}

#[derive(Deserialize)]
struct SeverityCase {
    raw: String,
    expected: Option<String>,
}

#[derive(Deserialize)]
struct UriCase {
    uri: String,
    root: String,
    expected: String,
}

#[derive(Deserialize)]
#[allow(clippy::struct_field_names)]
struct LspFixture {
    language_cases: Vec<LanguageCase>,
    severity_filter_cases: Vec<SeverityCase>,
    uri_relative_cases: Vec<UriCase>,
}

#[test]
fn lsp_golden_contracts_match() {
    let fixture: LspFixture =
        serde_json::from_str(include_str!("fixtures/lsp_golden.json")).expect("valid fixture");
    for c in &fixture.language_cases {
        assert_eq!(detect_language_from_path(&c.path), c.expected.as_deref());
    }
    for c in &fixture.severity_filter_cases {
        assert_eq!(
            LspSeverity::parse_filter(&c.raw).map(LspSeverity::as_str),
            c.expected.as_deref()
        );
    }
    for c in &fixture.uri_relative_cases {
        assert_eq!(
            file_uri_to_relative_path(&c.uri, Path::new(&c.root)),
            c.expected
        );
    }
}

#[test]
fn lsp_content_length_framing_roundtrips_and_enforces_bounds() {
    let f1 = encode_lsp_frame(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
    let f2 = encode_lsp_frame(r#"{"jsonrpc":"2.0","method":"initialized"}"#);
    let mut buf = Vec::new();
    buf.extend_from_slice(&f1[..10]);
    assert_eq!(try_decode_lsp_frame(&mut buf).expect("partial"), None);
    buf.extend_from_slice(&f1[10..]);
    buf.extend_from_slice(&f2);

    assert_eq!(
        try_decode_lsp_frame(&mut buf).expect("frame 1").as_deref(),
        Some(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#)
    );
    assert_eq!(
        try_decode_lsp_frame(&mut buf).expect("frame 2").as_deref(),
        Some(r#"{"jsonrpc":"2.0","method":"initialized"}"#)
    );
    assert_eq!(buf, b"");

    let mut huge = b"Content-Length: 99999999\r\n\r\n{}".to_vec();
    assert!(matches!(
        try_decode_lsp_frame(&mut huge),
        Err(LspFrameError::BodyTooLarge { .. })
    ));
}

#[test]
fn lsp_parsers_normalize_diagnostics_locations_symbols_and_hover() {
    let root = Path::new("/tmp/repo");
    assert_eq!(
        path_to_file_uri(Path::new("/tmp/repo/src/a b.rs")),
        "file:///tmp/repo/src/a%20b.rs"
    );

    let diag_params = json!({
        "uri": "file:///tmp/repo/src/lib.rs",
        "diagnostics": [
            {
                "range": { "start": { "line": 4, "character": 2 }, "end": { "line": 4, "character": 9 } },
                "severity": 1,
                "code": "E0308",
                "source": "rustc",
                "message": "mismatched types"
            },
            {
                "range": { "start": { "line": 9, "character": 0 } },
                "severity": 2,
                "message": "unused variable"
            }
        ]
    });
    let (path, items) = parse_publish_diagnostics(&diag_params, root).expect("parsed");
    assert_eq!(path, "src/lib.rs");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].line, 5);
    assert_eq!(items[0].col, 3);
    assert_eq!(items[0].severity, LspSeverity::Error);

    let (files, errs, warns) = summarize_diagnostics_by_file(&items);
    assert_eq!(errs, 1);
    assert_eq!(warns, 1);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].errors, 1);

    let snap = LspDiagnosticsSnapshot {
        language: Some("rust".to_owned()),
        server_name: Some("rust-analyzer".to_owned()),
        available: true,
        total_errors: errs,
        total_warnings: warns,
        truncated: false,
        files,
        items,
    };
    let compact = format_diagnostics_compact(&snap);
    assert!(compact.contains("src/lib.rs:5:3 [error] (E0308) mismatched types"));

    let locs = parse_locations(
        &json!([{
            "targetUri": "file:///tmp/repo/src/main.rs",
            "targetSelectionRange": { "start": { "line": 0, "character": 3 } }
        }]),
        root,
    );
    assert_eq!(locs.len(), 1);
    assert_eq!(locs[0].path, "src/main.rs");
    assert_eq!(locs[0].line, 1);
    assert_eq!(locs[0].col, 4);

    let syms = parse_symbols(
        &json!([{
            "name": "Server",
            "kind": 23,
            "selectionRange": { "start": { "line": 1, "character": 0 } },
            "children": [{
                "name": "run",
                "kind": 6,
                "selectionRange": { "start": { "line": 5, "character": 4 } }
            }]
        }]),
        "src/lib.rs",
        root,
    );
    assert_eq!(syms.len(), 2);
    assert_eq!(syms[1].container_name.as_deref(), Some("Server"));
    assert_eq!(syms[1].kind, "method");

    let hover = parse_hover(&json!({
        "contents": { "kind": "markdown", "value": "```rust\nfn run() -> ()\n```" },
        "range": { "start": { "line": 5, "character": 4 } }
    }))
    .expect("hover");
    assert!(hover.contents.contains("fn run()"));
    assert_eq!(hover.range_line, Some(6));
}
