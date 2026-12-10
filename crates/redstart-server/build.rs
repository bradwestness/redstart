use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{TransformOptions, Transformer};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let css_dir = manifest_dir.join("assets/css");
    let out_css_path = out_dir.join("web.css");
    let ts_dir = manifest_dir.join("assets/ts");
    let out_js_dir = out_dir.join("web_js");
    fs::create_dir_all(&out_js_dir).expect("create OUT_DIR/web_js");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", css_dir.display());
    println!("cargo:rerun-if-changed={}", ts_dir.display());

    bundle_css_directory(&css_dir, &out_css_path);
    compile_ts_directory(&ts_dir, &out_js_dir);
}

fn compile_ts_directory(ts_dir: &Path, out_js_dir: &Path) {
    let mut ts_files = collect_top_level_files(ts_dir, "ts");
    ts_files.retain(|path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        !name.ends_with(".d.ts") && !name.ends_with(".test.ts")
    });

    for path in ts_files {
        println!("cargo:rerun-if-changed={}", path.display());
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("valid UTF-8 .ts stem");
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let js = transpile_ts_module(&path, &source);
        let dest = out_js_dir.join(format!("{stem}.js"));
        fs::write(&dest, js)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", dest.display()));
    }
}

fn bundle_css_directory(css_dir: &Path, out_css_path: &Path) {
    let css_files = collect_top_level_files(css_dir, "css");
    assert!(
        !css_files.is_empty(),
        "expected at least one .css file in {}",
        css_dir.display()
    );
    let mut combined = String::new();
    for path in css_files {
        println!("cargo:rerun-if-changed={}", path.display());
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&source);
    }
    fs::write(out_css_path, combined)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", out_css_path.display()));
}

fn transpile_ts_module(path: &Path, source: &str) -> String {
    let allocator = Allocator::default();
    let source_type = SourceType::ts();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "TypeScript parse errors in {}:\n{:#?}",
        path.display(),
        parsed.diagnostics
    );

    let mut program = parsed.program;
    let semantic = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&program);
    assert!(
        semantic.diagnostics.is_empty(),
        "TypeScript semantic errors in {}:\n{:#?}",
        path.display(),
        semantic.diagnostics
    );

    let transform_options = TransformOptions::default();
    let transformed = Transformer::new(&allocator, path, &transform_options)
        .build_with_scoping(semantic.semantic.into_scoping(), &mut program);
    assert!(
        transformed.diagnostics.is_empty(),
        "TypeScript transform errors in {}:\n{:#?}",
        path.display(),
        transformed.diagnostics
    );

    Codegen::new().build(&program).code
}

fn collect_top_level_files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read directory {}: {err}", dir.display()));
    for entry in entries {
        let entry = entry.expect("read_dir entry");
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some(extension) {
            out.push(path);
        }
    }
    out.sort();
    out
}
