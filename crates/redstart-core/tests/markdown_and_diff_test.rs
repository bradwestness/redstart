//! Integration tests for `redstart-core` shared Markdown block/link parser and diff classifier.

use redstart_core::{
    CoreCalloutKind, CoreDiffLineRole, CoreDiffSummary, CoreMarkdownBlock, CoreTableAlign,
    CoreTaskListItem, classify_diff_lines, is_safe_file_link_url, is_safe_web_link_url,
    is_unified_diff, parse_angle_auto_link_url, parse_bare_http_url, parse_diff_file_boundary_path,
    parse_git_diff_boundary_path, parse_markdown_blocks, parse_markdown_link_destination,
    safe_auto_link_http_url, split_multiline_with_inline_images, summarize_diff,
};

#[test]
fn parses_markdown_fences_tables_callouts_tasks_and_inline_images() {
    let md = "![Logo](<https://example.com/logo.png>)\n\
        Here is ![Shot](<screenshots/my demo (1).png>) for review.\n\
        - ![Before](./before.png)\n\
        - Label: [![Clip](./clips/demo.mp4)](file:///repo/clips/demo.mp4)\n\
        > See ![Chart](./chart.svg)\n\
        > And keep `![NotMedia](./code.png)` verbatim";
    assert_eq!(
        parse_markdown_blocks(md),
        vec![
            CoreMarkdownBlock::Image {
                alt: "Logo".into(),
                url: "https://example.com/logo.png".into()
            },
            CoreMarkdownBlock::Text {
                text: "Here is".into()
            },
            CoreMarkdownBlock::Image {
                alt: "Shot".into(),
                url: "<screenshots/my demo (1).png>".into()
            },
            CoreMarkdownBlock::Text {
                text: "for review.".into()
            },
            CoreMarkdownBlock::Image {
                alt: "Before".into(),
                url: "./before.png".into()
            },
            CoreMarkdownBlock::Text {
                text: "- Label:".into()
            },
            CoreMarkdownBlock::Image {
                alt: "Clip".into(),
                url: "./clips/demo.mp4".into()
            },
            CoreMarkdownBlock::Blockquote { text: "See".into() },
            CoreMarkdownBlock::Image {
                alt: "Chart".into(),
                url: "./chart.svg".into()
            },
            CoreMarkdownBlock::Blockquote {
                text: "And keep `![NotMedia](./code.png)` verbatim".into()
            },
        ]
    );

    let gfm = "| A | B |\n| :--- | ---: |\n| 1 \\| 2 | 3 |\n> [!TIP]\n> Fast\n- [x] Done\n  - [ ] Next\n---\n```mermaid\ngraph LR";
    let blocks = parse_markdown_blocks(gfm);
    assert_eq!(blocks.len(), 5);
    assert_eq!(
        blocks[0],
        CoreMarkdownBlock::Table {
            headers: vec!["A".into(), "B".into()],
            alignments: vec![CoreTableAlign::Left, CoreTableAlign::Right],
            rows: vec![vec!["1 | 2".into(), "3".into()]],
        }
    );
    assert_eq!(
        blocks[1],
        CoreMarkdownBlock::Callout {
            kind: CoreCalloutKind::Tip,
            text: "Fast".into(),
        }
    );
    assert_eq!(
        blocks[2],
        CoreMarkdownBlock::TaskList {
            items: vec![
                CoreTaskListItem {
                    checked: true,
                    text: "Done".into(),
                    indent_level: 0
                },
                CoreTaskListItem {
                    checked: false,
                    text: "Next".into(),
                    indent_level: 1
                },
            ]
        }
    );
    assert_eq!(blocks[3], CoreMarkdownBlock::HorizontalRule);
    assert_eq!(
        blocks[4],
        CoreMarkdownBlock::Code {
            language: "mermaid".into(),
            code: "graph LR".into(),
            closed: false,
        }
    );

    let split = split_multiline_with_inline_images("Intro\nLatest: ![Chart](plots/c.svg)\nEnd");
    assert_eq!(split.len(), 4);
}

#[test]
fn link_destination_and_autolink_handle_unicode_utf16_and_balanced_parens() {
    let file_line = "[Report](<file:///home/user/repo/my report (v2).pdf>) tail";
    let open = u32::try_from(file_line.find('(').unwrap()).unwrap();
    let parsed = parse_markdown_link_destination(file_line, open, false).unwrap();
    assert_eq!(parsed.url, "file:///home/user/repo/my report (v2).pdf");
    assert_eq!(
        parsed.end_exclusive_utf16 as usize,
        file_line.find(" tail").unwrap()
    );

    let emoji_line = "🚀 [Docs](https://example.com) end";
    // 🚀 is 2 UTF-16 code units + " [Docs]" (7 units) = 9
    let parsed = parse_markdown_link_destination(emoji_line, 9, false).unwrap();
    assert_eq!(parsed.url, "https://example.com");
    assert_eq!(parsed.end_exclusive_utf16, 30);

    let bare = "(See https://en.wikipedia.org/wiki/Rust_(lang).)";
    let start = u32::try_from(bare.find("https://").unwrap()).unwrap();
    let parsed = parse_bare_http_url(bare, start).unwrap();
    assert_eq!(parsed.url, "https://en.wikipedia.org/wiki/Rust_(lang)");

    let angle = "Visit <https://redstart.westness.cc/docs>!";
    let a_start = u32::try_from(angle.find('<').unwrap()).unwrap();
    let a_parsed = parse_angle_auto_link_url(angle, a_start).unwrap();
    assert_eq!(a_parsed.url, "https://redstart.westness.cc/docs");

    assert!(is_safe_web_link_url("https://example.com"));
    assert!(!is_safe_web_link_url("javascript:alert(1)"));
    assert!(is_safe_file_link_url("file:///repo/a b.rs"));
    assert_eq!(
        safe_auto_link_http_url("https://localhost:8444/acp"),
        Some("https://localhost:8444/acp".to_owned())
    );
}

#[test]
fn diff_classifier_handles_boundaries_in_hunk_headers_and_summaries() {
    assert_eq!(
        parse_git_diff_boundary_path("a/docs/part b/spec.md b/docs/part b/spec.md"),
        "docs/part b/spec.md"
    );
    assert_eq!(
        parse_diff_file_boundary_path("diff --cc Cargo.toml"),
        "Cargo.toml"
    );
    let late_hunk = format!(
        "{}\n@@ -1 +1 @@\n-a\n+b",
        (1..=25)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(!is_unified_diff("", &late_hunk));
    let diff = "--- a/agent.rs\n+++ b/agent.rs\n@@ -1,2 +1,3 @@\n--- \n+++ \n+extra\n";
    assert!(is_unified_diff("", diff));
    assert_eq!(
        summarize_diff(diff),
        CoreDiffSummary {
            added: 2,
            removed: 1
        }
    );
    let roles = classify_diff_lines(diff.lines().map(ToOwned::to_owned).collect());
    assert_eq!(
        roles,
        vec![
            CoreDiffLineRole::FileHeader,
            CoreDiffLineRole::FileHeader,
            CoreDiffLineRole::Hunk,
            CoreDiffLineRole::Del,
            CoreDiffLineRole::Add,
            CoreDiffLineRole::Add,
        ]
    );
}
