//! Integration tests covering every standard Mermaid diagram type supported by `redstart-server`.

use redstart_server::render_svg::render_svg_cached;

#[test]
fn renders_all_standard_mermaid_diagram_types_in_dark_and_light_themes() {
    let cases: &[(&str, &str)] = &[
        ("flowchart LR\n  A[Client] -->|WS| B{Server}", "Client"),
        (
            "sequenceDiagram\n  participant W as Web\n  participant S as Server\n  W->>S: Render",
            "Render",
        ),
        (
            "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running: start",
            "Running",
        ),
        (
            "classDiagram\n  class Animal {\n    +String name\n    +speak()\n  }\n  Animal <|-- Dog : inherits",
            "speak()",
        ),
        (
            "erDiagram\n  USER ||--o{ ORDER : places\n  USER {\n    int id PK\n    string email\n  }",
            "places",
        ),
        (
            "pie showData\n  title Languages\n  \"Rust\" : 70\n  \"Kotlin\" : 30",
            "Rust",
        ),
        (
            "xychart-beta\n  title Throughput\n  x-axis [Mon, Tue, Wed]\n  y-axis \"req/s\" 0 --> 100\n  bar [40, 75, 92]\n  line [35, 68, 88]",
            "Throughput",
        ),
        (
            "quadrantChart\n  title Priority Matrix\n  x-axis Low Effort --> High Effort\n  y-axis Low Impact --> High Impact\n  quadrant-1 Plan\n  quadrant-2 Quick Wins\n  SVG Export: [0.25, 0.85]",
            "SVG Export",
        ),
        (
            "gantt\n  title Release\n  dateFormat YYYY-MM-DD\n  section Build\n  Parser :a1, 2026-01-01, 5d\n  Ship :milestone, after a1, 0d",
            "Parser",
        ),
        (
            "timeline\n  title Milestones\n  2025 : Core ACP : Web UI\n  2026 : Android : SVG Engine",
            "SVG Engine",
        ),
        (
            "journey\n  title Deploy Flow\n  section Build\n  Run tests: 5: Dev\n  Push APK: 4: Dev",
            "Run tests",
        ),
        (
            "gitGraph\n  commit id: \"init\"\n  branch feat\n  commit id: \"svg\" tag: \"v1\"\n  checkout main\n  merge feat",
            "v1",
        ),
        (
            "---\ntitle: Architecture\n---\nmindmap\n  root((Redstart))\n    Server\n      Rust\n      SQLite\n    Clients\n      Web\n      Android",
            "Redstart",
        ),
    ];

    for (src, needle) in cases {
        let dark_svg = render_svg_cached("mermaid", src, true)
            .unwrap_or_else(|| panic!("expected SVG for:\n{src}"));
        assert!(dark_svg.starts_with("<svg "), "invalid svg for:\n{src}");
        assert!(dark_svg.ends_with("</svg>"), "unclosed svg for:\n{src}");
        assert!(
            dark_svg.contains(needle),
            "expected '{needle}' in svg for:\n{src}"
        );
        assert!(
            !dark_svg.contains("auto-start-reverse"),
            "SVG 2 marker breaks AndroidSVG 1.4"
        );
        let light_svg = render_svg_cached("mermaid", src, false).expect("light theme svg");
        assert!(light_svg.ends_with("</svg>"));
    }
}
