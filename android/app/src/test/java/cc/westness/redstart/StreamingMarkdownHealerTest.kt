package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Test

class StreamingMarkdownHealerTest {
    @Test
    fun autoClosesIncompleteInlineFormattingAndTrimsBareDelimiters() {
        assertEquals("This is **very important**", healStreamingMarkdown("This is **very important"))
        assertEquals("Run `cargo test`", healStreamingMarkdown("Run `cargo test"))
        assertEquals("Old ~~deprecated~~", healStreamingMarkdown("Old ~~deprecated"))
        assertEquals("Mix **bold and *italic***", healStreamingMarkdown("Mix **bold and *italic"))
        assertEquals("This is ", healStreamingMarkdown("This is **"))
        assertEquals("Use ", healStreamingMarkdown("Use `"))
        assertEquals("Intro line", healStreamingMarkdown("Intro line\n##"))
        assertEquals("Intro line", healStreamingMarkdown("Intro line\n``"))
    }

    @Test
    fun hidesIncompleteLinksAndImagesWithoutTouchingCompletedMarkdownOrCodeFences() {
        assertEquals(
            "See Redstart Docs",
            healStreamingMarkdown("See [Redstart Docs](https://example.com/lo"),
        )
        assertEquals(
            "Preview: ",
            healStreamingMarkdown("Preview: ![arch diagram](https://example.com/img"),
        )
        assertEquals("Preview: ", healStreamingMarkdown("Preview: ![arch"))
        assertEquals("Compute 2 * 3 + 4", healStreamingMarkdown("Compute 2 * 3 + 4"))
        assertEquals("Check foo__bar__baz", healStreamingMarkdown("Check foo__bar__baz"))
        assertEquals("* First bullet", healStreamingMarkdown("* First bullet"))
        assertEquals(
            "```rust\nlet x = **ptr;\n",
            healStreamingMarkdown("```rust\nlet x = **ptr;\n"),
        )
        assertEquals(
            "See [Docs](https://example.com) now",
            healStreamingMarkdown("See [Docs](https://example.com) now"),
        )
    }

    @Test
    fun splitFrozenStructuredPrefixFreezesClosedFencesWithoutSplittingOpenFencesOrPlainParagraphs() {
        val withClosedFence = "Intro\n```rust\nfn main() {}\n```\n\nStreaming follow-up line"
        val split = splitFrozenStructuredPrefix(withClosedFence)
        assertEquals("Intro\n```rust\nfn main() {}\n```\n", split.prefix)
        assertEquals("Streaming follow-up line", split.tail)

        val openFence = "Intro\n```rust\nfn main() {\n\n    println!(\"hi\");"
        val openSplit = splitFrozenStructuredPrefix(openFence)
        assertEquals("", openSplit.prefix)
        assertEquals(openFence, openSplit.tail)

        val plainParas = "Paragraph one.\n\nParagraph two."
        val plainSplit = splitFrozenStructuredPrefix(plainParas)
        assertEquals("", plainSplit.prefix)
        assertEquals(plainParas, plainSplit.tail)
    }
}
