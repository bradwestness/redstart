import Foundation
import XCTest
@testable import Redstart

final class ComposerMarkdownTests: XCTestCase {
    func testApplyWrapsAndTogglesSelectedRanges() {
        let text = "hello world"
        let worldRange = text.range(of: "world")!

        let bold = ComposerMarkdownFormatter.apply(.bold, to: text, range: worldRange)
        XCTAssertEqual(bold.text, "hello **world**")
        XCTAssertEqual(String(bold.text[bold.selection]), "world")

        let unbold = ComposerMarkdownFormatter.apply(.bold, to: bold.text, range: bold.selection)
        XCTAssertEqual(unbold.text, "hello world")
        XCTAssertEqual(String(unbold.text[unbold.selection]), "world")

        let code = ComposerMarkdownFormatter.apply(.inlineCode, to: text, range: worldRange)
        XCTAssertEqual(code.text, "hello `world`")

        let italic = ComposerMarkdownFormatter.apply(.italic, to: text, range: worldRange)
        XCTAssertEqual(italic.text, "hello *world*")

        let strike = ComposerMarkdownFormatter.apply(.strikethrough, to: text, range: worldRange)
        XCTAssertEqual(strike.text, "hello ~~world~~")

        let block = ComposerMarkdownFormatter.apply(.codeBlock, to: "fn main() {}", range: "fn main() {}".startIndex..<"fn main() {}".endIndex)
        XCTAssertEqual(block.text, "```\nfn main() {}\n```")

        let multiline = "line 1\nline 2"
        let quoted = ComposerMarkdownFormatter.apply(.quote, to: multiline, range: multiline.startIndex..<multiline.endIndex)
        XCTAssertEqual(quoted.text, "> line 1\n> line 2")

        let unquoted = ComposerMarkdownFormatter.apply(.quote, to: quoted.text, range: quoted.selection)
        XCTAssertEqual(unquoted.text, "line 1\nline 2")
    }

    func testDefaultRangeWrapsAndTogglesTrailingToken() {
        let wrapped = ComposerMarkdownFormatter.apply(.inlineCode, to: "check main.rs")
        XCTAssertEqual(wrapped.text, "check `main.rs`")

        let unwrapped = ComposerMarkdownFormatter.apply(.inlineCode, to: wrapped.text)
        XCTAssertEqual(unwrapped.text, "check main.rs")

        let inserted = ComposerMarkdownFormatter.apply(.bold, to: "hello ")
        XCTAssertEqual(inserted.text, "hello **bold**")
    }

    func testSyntaxDetectionDistinguishesInlineAndBlockMarkdown() {
        XCTAssertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("Check `main.rs`"))
        XCTAssertFalse(ComposerMarkdownFormatter.hasBlockMarkdownSyntax("Check `main.rs`"))

        XCTAssertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("This is **bold**"))
        XCTAssertFalse(ComposerMarkdownFormatter.hasBlockMarkdownSyntax("This is **bold**"))

        XCTAssertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("```rust\nlet x = 1;\n```"))
        XCTAssertTrue(ComposerMarkdownFormatter.hasBlockMarkdownSyntax("```rust\nlet x = 1;\n```"))

        XCTAssertTrue(ComposerMarkdownFormatter.hasBlockMarkdownSyntax("> quoted line"))
        XCTAssertFalse(ComposerMarkdownFormatter.hasMarkdownSyntax("Just a regular message."))
    }

    func testRenderInlineUserMarkdownProducesStyledAttributedString() {
        let attr = ComposerMarkdownFormatter.renderInlineUserMarkdown(
            "Check `main.rs` and **fix it**",
            palette: .dark,
            textSize: .medium
        )
        XCTAssertNotNil(attr)
        XCTAssertEqual(String(attr!.characters), "Check main.rs and fix it")
        let hasInlineCode = attr!.runs.contains { run in
            run.inlinePresentationIntent?.contains(.code) == true
        }
        XCTAssertTrue(hasInlineCode)
    }
}
