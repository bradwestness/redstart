use crate::highlight::{fold_kind, highlight_source, highlight_unified_diff};

fn assert_well_nested(folds: &[[u32; 3]], line_count: usize) {
    let mut stack: Vec<u32> = Vec::new();
    let mut prev_start: Option<u32> = None;
    for &[s, e, _] in folds {
        assert!(s < e, "fold [{s}, {e}] must have start < end");
        assert!(
            (e as usize) < line_count,
            "fold end {e} out of bounds ({line_count})"
        );
        if let Some(ps) = prev_start {
            assert!(
                s > ps,
                "folds must have strictly increasing start lines: {ps} vs {s}"
            );
        }
        while stack.last().is_some_and(|&top| s > top) {
            stack.pop();
        }
        if let Some(&parent_end) = stack.last() {
            assert!(
                e <= parent_end,
                "fold [{s}, {e}] crosses parent ending at {parent_end}"
            );
        }
        stack.push(e);
        prev_start = Some(s);
    }
}

#[test]
fn folds_rust_functions_nested_blocks_imports_comments_and_ignores_string_braces() {
    let code = concat!(
        "// Header line 1\n",          // 0
        "// Header line 2\n",          // 1
        "// Header line 3\n",          // 2
        "use std::fs;\n",              // 3
        "use std::io;\n",              // 4
        "use std::path::Path;\n",      // 5
        "\n",                          // 6
        "pub fn demo(flag: bool) {\n", // 7
        "    let s = \"{\";\n",        // 8 (brace inside string must be ignored)
        "    if flag {\n",             // 9
        "        println!(\"a\");\n",  // 10
        "        println!(\"b\");\n",  // 11
        "    } else {\n",              // 12 (chained closer keeps else line visible)
        "        println!(\"c\");\n",  // 13
        "        println!(\"d\");\n",  // 14
        "    }\n",                     // 15
        "}\n",                         // 16
    );
    let hl = highlight_source(Some("rust"), None, code);
    assert_well_nested(&hl.folds, hl.lines.len());
    assert!(hl.folds.contains(&[0, 2, fold_kind::COMMENT]));
    assert!(hl.folds.contains(&[3, 5, fold_kind::IMPORTS]));
    assert!(hl.folds.contains(&[7, 16, fold_kind::REGION]));
    assert!(hl.folds.contains(&[9, 11, fold_kind::REGION]));
    assert!(hl.folds.contains(&[12, 15, fold_kind::REGION]));
}

#[test]
fn folds_python_indentation_and_markdown_headings_and_toml_sections() {
    let py = concat!(
        "def compute(items):\n", // 0
        "    total = 0\n",       // 1
        "    for x in items:\n", // 2
        "        total += x\n",  // 3
        "        total += 1\n",  // 4
        "    return total\n",    // 5
    );
    let py_hl = highlight_source(Some("python"), None, py);
    assert_well_nested(&py_hl.folds, py_hl.lines.len());
    assert!(py_hl.folds.contains(&[0, 5, fold_kind::REGION]));
    assert!(py_hl.folds.contains(&[2, 4, fold_kind::REGION]));

    let md = concat!(
        "# Title\n",      // 0
        "intro\n",        // 1
        "## Section A\n", // 2
        "body a1\n",      // 3
        "body a2\n",      // 4
        "## Section B\n", // 5
        "```rust\n",      // 6
        "fn x() {}\n",    // 7
        "```\n",          // 8
    );
    let md_hl = highlight_source(Some("markdown"), None, md);
    assert_well_nested(&md_hl.folds, md_hl.lines.len());
    assert!(md_hl.folds.contains(&[0, 8, fold_kind::REGION]));
    assert!(md_hl.folds.contains(&[2, 4, fold_kind::REGION]));
    assert!(md_hl.folds.contains(&[5, 8, fold_kind::REGION]));
    assert!(md_hl.folds.contains(&[6, 8, fold_kind::REGION]));

    let toml = concat!(
        "[package]\n",         // 0
        "name = \"demo\"\n",   // 1
        "version = \"0.1\"\n", // 2
        "\n",                  // 3
        "[dependencies]\n",    // 4
        "serde = \"1\"\n",     // 5
        "tokio = \"1\"\n",     // 6
    );
    let toml_hl = highlight_source(None, Some("Cargo.toml"), toml);
    assert_well_nested(&toml_hl.folds, toml_hl.lines.len());
    assert!(toml_hl.folds.contains(&[0, 2, fold_kind::REGION]));
    assert!(toml_hl.folds.contains(&[4, 6, fold_kind::REGION]));
}

#[test]
fn folds_html_tags_and_skips_void_elements() {
    let html = concat!(
        "<div>\n",          // 0
        "  <br>\n",         // 1
        "  <section>\n",    // 2
        "    <p>hi</p>\n",  // 3
        "    <p>bye</p>\n", // 4
        "  </section>\n",   // 5
        "</div>\n",         // 6
    );
    let hl = highlight_source(Some("html"), None, html);
    assert_well_nested(&hl.folds, hl.lines.len());
    assert!(hl.folds.contains(&[0, 6, fold_kind::REGION]));
    assert!(hl.folds.contains(&[2, 5, fold_kind::REGION]));
}

#[test]
fn folds_unified_diff_hunks_and_projected_added_deleted_and_edited_blocks() {
    let diff = concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n", // 0
        "--- a/src/lib.rs\n",                     // 1
        "+++ b/src/lib.rs\n",                     // 2
        "@@ -1,6 +1,11 @@\n",                     // 3 (HUNK 3..=16)
        " fn existing() {\n",                     // 4
        "-    let old = 1;\n",                    // 5
        "+    let next = 2;\n",                   // 6
        "     return;\n",                         // 7
        " }\n",                                   // 8
        "-fn removed() {\n",                      // 9
        "-    do_a();\n",                         // 10
        "-    do_b();\n",                         // 11
        "-}\n",                                   // 12
        "+fn added() {\n",                        // 13
        "+    step_1();\n",                       // 14
        "+    step_2();\n",                       // 15
        "+}\n",                                   // 16
    );
    let hl = highlight_unified_diff(Some("src/lib.rs"), diff);
    assert_well_nested(&hl.folds, hl.lines.len());
    assert!(hl.folds.contains(&[3, 16, fold_kind::HUNK]));
    assert!(hl.folds.contains(&[4, 8, fold_kind::REGION]));
    assert!(hl.folds.contains(&[9, 12, fold_kind::REGION]));
    assert!(hl.folds.contains(&[13, 16, fold_kind::REGION]));
}

#[test]
fn handles_unclosed_truncated_blocks_gracefully() {
    let truncated = concat!(
        "fn outer() {\n",                                // 0
        "    if ok {\n",                                 // 1
        "        a();\n",                                // 2
        "        b();\n",                                // 3
        "    }\n",                                       // 4
        "    // truncated before closing outer brace\n", // 5
    );
    let hl = highlight_source(Some("rust"), None, truncated);
    assert_well_nested(&hl.folds, hl.lines.len());
    assert!(hl.folds.contains(&[1, 4, fold_kind::REGION]));
    assert!(
        !hl.folds.iter().any(|f| f[0] == 0),
        "unclosed outer block must not emit a broken fold"
    );
}

#[test]
fn folds_multiline_grouped_imports_without_splitting_or_false_positives() {
    let ts = concat!(
        "import { a } from '@rs/a';\n", // 0
        "import { b } from '@rs/b';\n", // 1
        "import {\n",                   // 2
        "  clearActiveDiffNav,\n",      // 3
        "  wireCopyPathButton,\n",      // 4
        "} from '@rs/diff_review';\n",  // 5
        "import { c } from '@rs/c';\n", // 6
        "\n",                           // 7
        "export const x = 1;\n",        // 8
    );
    let ts_hl = highlight_source(Some("typescript"), None, ts);
    assert_well_nested(&ts_hl.folds, ts_hl.lines.len());
    assert!(
        ts_hl.folds.contains(&[0, 6, fold_kind::IMPORTS]),
        "full TS import block should fold through line 6, got {:?}",
        ts_hl.folds
    );
    assert!(
        ts_hl.folds.contains(&[2, 5, fold_kind::REGION]),
        "nested multi-line grouped import fold should be preserved, got {:?}",
        ts_hl.folds
    );

    let go = concat!(
        "import (\n",    // 0
        "    \"fmt\"\n", // 1
        "    \"os\"\n",  // 2
        ")\n",           // 3
        "func main() {}\n",
    );
    let go_hl = highlight_source(Some("go"), None, go);
    assert_well_nested(&go_hl.folds, go_hl.lines.len());
    assert!(
        go_hl.folds.contains(&[0, 3, fold_kind::IMPORTS]),
        "Go grouped import should fold as IMPORTS, got {:?}",
        go_hl.folds
    );

    let truncated_imports = concat!(
        "use std::fs;\n",       // 0
        "use std::io;\n",       // 1
        "use std::fmt;\n",      // 2
        "use crate::oops::{\n", // 3 (unclosed)
        "    a,\n",             // 4
        "    b,\n",             // 5
    );
    let trunc_hl = highlight_source(Some("rust"), None, truncated_imports);
    assert_well_nested(&trunc_hl.folds, trunc_hl.lines.len());
    assert!(
        trunc_hl.folds.contains(&[0, 2, fold_kind::IMPORTS]),
        "valid imports before unclosed grouped import should still fold, got {:?}",
        trunc_hl.folds
    );
    assert!(
        !trunc_hl
            .folds
            .iter()
            .any(|f| f[2] == fold_kind::IMPORTS && (f[0] >= 3 || f[1] >= 3)),
        "unclosed grouped import must not extend or emit an IMPORTS fold: {:?}",
        trunc_hl.folds
    );

    let false_pos = concat!(
        "let q = \"\n",   // 0
        "from users\n",   // 1
        "from orders\n",  // 2
        "from items\n",   // 3
        "\";\n",          // 4
        "/*\n",           // 5
        "use fake::a;\n", // 6
        "use fake::b;\n", // 7
        "use fake::c;\n", // 8
        "*/\n",           // 9
    );
    let fp_hl = highlight_source(Some("rust"), None, false_pos);
    assert_well_nested(&fp_hl.folds, fp_hl.lines.len());
    assert!(
        !fp_hl.folds.iter().any(|f| f[2] == fold_kind::IMPORTS),
        "strings and comments must never emit IMPORTS folds: {:?}",
        fp_hl.folds
    );

    let sql = concat!(
        "select *\n",    // 0
        "from users\n",  // 1
        "from orders\n", // 2
        "from items;\n", // 3
    );
    let sql_hl = highlight_source(Some("sql"), None, sql);
    assert!(
        !sql_hl.folds.iter().any(|f| f[2] == fold_kind::IMPORTS),
        "SQL queries must never emit IMPORTS folds: {:?}",
        sql_hl.folds
    );
}

#[test]
fn folds_python_and_yaml_do_not_extend_across_sibling_or_dedented_comments() {
    let py = concat!(
        "def foo():\n",   // 0
        "    x = 1\n",    // 1
        "    return x\n", // 2
        "# Bar docs 1\n", // 3
        "# Bar docs 2\n", // 4
        "# Bar docs 3\n", // 5
        "def bar():\n",   // 6
        "    y = 1\n",    // 7
        "    return y\n", // 8
    );
    let py_hl = highlight_source(Some("python"), None, py);
    assert_well_nested(&py_hl.folds, py_hl.lines.len());
    assert!(
        py_hl.folds.contains(&[0, 2, fold_kind::REGION]),
        "def foo should end at return x (line 2), got {:?}",
        py_hl.folds
    );
    assert!(
        py_hl.folds.contains(&[3, 5, fold_kind::COMMENT]),
        "top-level doc comments should form their own COMMENT fold, got {:?}",
        py_hl.folds
    );
    assert!(
        py_hl.folds.contains(&[6, 8, fold_kind::REGION]),
        "def bar should fold lines 6..=8, got {:?}",
        py_hl.folds
    );
    assert!(
        !py_hl.folds.iter().any(|f| f[0] == 2),
        "return x must not get a bogus fold chevron: {:?}",
        py_hl.folds
    );

    let yaml = concat!(
        "server:\n",           // 0
        "  host: localhost\n", // 1
        "  port: 8080\n",      // 2
        "  # TLS comment 1\n", // 3
        "  # TLS comment 2\n", // 4
        "  # TLS comment 3\n", // 5
        "  tls: true\n",       // 6
    );
    let yaml_hl = highlight_source(Some("yaml"), None, yaml);
    assert_well_nested(&yaml_hl.folds, yaml_hl.lines.len());
    assert!(
        yaml_hl.folds.contains(&[0, 6, fold_kind::REGION]),
        "server mapping should fold 0..=6, got {:?}",
        yaml_hl.folds
    );
    assert!(
        yaml_hl.folds.contains(&[3, 5, fold_kind::COMMENT]),
        "sibling YAML comments should fold as COMMENT, got {:?}",
        yaml_hl.folds
    );
    assert!(
        !yaml_hl.folds.iter().any(|f| f[0] == 2),
        "scalar YAML key port: 8080 must not get a bogus fold: {:?}",
        yaml_hl.folds
    );
}

#[test]
fn folds_html_multiline_tags_quoted_gt_and_chained_close_open_lines() {
    let html = concat!(
        "<div>\n",               // 0
        "  <div\n",              // 1
        "    class=\"inner\"\n", // 2
        "    title=\"a > b\"\n", // 3
        "  >\n",                 // 4
        "    <p>hi</p>\n",       // 5
        "  </div>\n",            // 6
        "  <p>after</p>\n",      // 7
        "</div>\n",              // 8
    );
    let hl = highlight_source(Some("html"), None, html);
    assert_well_nested(&hl.folds, hl.lines.len());
    assert!(
        hl.folds.contains(&[0, 8, fold_kind::REGION]),
        "outer div must not be closed prematurely by inner </div>: {:?}",
        hl.folds
    );
    assert!(
        hl.folds.contains(&[1, 6, fold_kind::REGION]),
        "inner multi-line div should fold lines 1..=6: {:?}",
        hl.folds
    );

    let chained = concat!(
        "<div>\n",                  // 0
        "  <p>a</p>\n",             // 1
        "  <p>b</p>\n",             // 2
        "</div><div>\n",            // 3
        "  <p>c</p>\n",             // 4
        "  <span>d</span></div>\n", // 5
    );
    let chained_hl = highlight_source(Some("html"), None, chained);
    assert_well_nested(&chained_hl.folds, chained_hl.lines.len());
    assert!(
        chained_hl.folds.contains(&[0, 2, fold_kind::REGION]),
        "first div before </div><div> should end at line 2: {:?}",
        chained_hl.folds
    );
    assert!(
        chained_hl.folds.contains(&[3, 5, fold_kind::REGION]),
        "second div starting on </div><div> should fold 3..=5: {:?}",
        chained_hl.folds
    );

    let svg = concat!(
        "<svg viewBox=\"0 0 24 24\">\n", // 0
        "  <path\n",                     // 1
        "    d=\"M0 0 L10 10\"\n",       // 2
        "    fill=\"none\"\n",           // 3
        "  />\n",                        // 4
        "</svg>\n",                      // 5
    );
    let svg_hl = highlight_source(Some("xml"), None, svg);
    assert_well_nested(&svg_hl.folds, svg_hl.lines.len());
    assert!(
        svg_hl.folds.contains(&[0, 5, fold_kind::REGION]),
        "svg root should fold 0..=5: {:?}",
        svg_hl.folds
    );
    assert!(
        svg_hl.folds.contains(&[1, 4, fold_kind::REGION]),
        "multi-line self-closing <path /> should fold 1..=4: {:?}",
        svg_hl.folds
    );
}
