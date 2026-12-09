package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkdownParserTest {
    @Test
    fun splitsTextAndFencedCodeBlocks() {
        val md = """
            Here is the change:
            ```rust
            fn hello() -> &'static str {
                "redstart"
            }
            ```
            All checks pass.
        """.trimIndent()

        val blocks = parseMarkdownBlocks(md)
        assertEquals(3, blocks.size)
        assertEquals(MdBlock.TextBlock("Here is the change:"), blocks[0])
        assertEquals(
            MdBlock.CodeBlock("rust", "fn hello() -> &'static str {\n    \"redstart\"\n}"),
            blocks[1],
        )
        assertEquals(MdBlock.TextBlock("All checks pass."), blocks[2])
    }

    @Test
    fun handlesUnclosedStreamingCodeFenceGracefully() {
        val md = "Streaming:\n```diff\n+val x = 1\n-val x = 0"
        val blocks = parseMarkdownBlocks(md)
        assertEquals(2, blocks.size)
        assertTrue(blocks[1] is MdBlock.CodeBlock)
        val code = blocks[1] as MdBlock.CodeBlock
        assertEquals("diff", code.language)
        assertEquals("+val x = 1\n-val x = 0", code.code)
    }

    @Test
    fun detectsAndSummarizesUnifiedDiffs() {
        val diff = """
            --- crates/redstart-server/src/agent.rs
            +++ crates/redstart-server/src/agent.rs
            @@ -10,2 +10,3 @@
            -let old = 1;
            +let next = 2;
            +let extra = 3;
        """.trimIndent()
        assertTrue(isUnifiedDiff("", diff))
        assertFalse(isUnifiedDiff("rust", "fn main() { println!(\"hi\"); }"))
        assertEquals(DiffSummary(added = 2, removed = 1), summarizeDiff(diff))
    }

    @Test
    fun extractsLatestNonEmptyLiveThoughtTickerLine() {
        assertNull(extractLiveThoughtTicker("   \n\n  "))
        assertEquals(
            "Checking MainActivity.kt for composer layout",
            extractLiveThoughtTicker("First thought\n- Checking MainActivity.kt for composer layout\n   "),
        )
    }

    @Test
    fun parsesGfmTablesWithAlignmentAndEscapedPipes() {
        val md = """
            | GPU | VRAM | Temp |
            | :--- | :---: | ---: |
            | RTX 3090 | 24 GB | 33°C |
            | RTX 4060 \| Ti | 16 GB | 45°C |
        """.trimIndent()

        val blocks = parseMarkdownBlocks(md)
        assertEquals(1, blocks.size)
        val table = blocks[0] as MdBlock.TableBlock
        assertEquals(listOf("GPU", "VRAM", "Temp"), table.headers)
        assertEquals(listOf(TableAlign.LEFT, TableAlign.CENTER, TableAlign.RIGHT), table.alignments)
        assertEquals(2, table.rows.size)
        assertEquals(listOf("RTX 3090", "24 GB", "33°C"), table.rows[0])
        assertEquals(listOf("RTX 4060 | Ti", "16 GB", "45°C"), table.rows[1])
    }

    @Test
    fun parsesImagesBlockquotesTaskListsAndHorizontalRules() {
        val md = """
            ![Redstart logo](https://redstart.westness.cc/logo.png)
            ---
            > Tailnet-first architecture
            > Zero cloud relays
            - [x] Shipped GFM tables
            - [ ] Shipped Bluetooth PTT
        """.trimIndent()

        val blocks = parseMarkdownBlocks(md)
        assertEquals(4, blocks.size)
        assertEquals(
            MdBlock.ImageBlock("Redstart logo", "https://redstart.westness.cc/logo.png"),
            blocks[0],
        )
        assertEquals(MdBlock.HorizontalRule, blocks[1])
        assertEquals(
            MdBlock.BlockquoteBlock("Tailnet-first architecture\nZero cloud relays"),
            blocks[2],
        )
        assertEquals(
            MdBlock.TaskListBlock(
                listOf(
                    TaskListItem(checked = true, text = "Shipped GFM tables", indentLevel = 0),
                    TaskListItem(checked = false, text = "Shipped Bluetooth PTT", indentLevel = 0),
                ),
            ),
            blocks[3],
        )
    }

    @Test
    fun parsesAngleBracketDestinationsAndInlineMediaInParagraphsListsAndBlockquotes() {
        val md = """
            ![Logo](<https://example.com/logo.png>)
            Here is ![Shot](<screenshots/my demo (1).png>) for review.
            - ![Before](./before.png)
            - Label: [![Clip](./clips/demo.mp4)](file:///repo/clips/demo.mp4)
            > See ![Chart](./chart.svg)
            > And keep `![NotMedia](./code.png)` verbatim
        """.trimIndent()

        val blocks = parseMarkdownBlocks(md)
        assertEquals(
            listOf(
                MdBlock.ImageBlock("Logo", "https://example.com/logo.png"),
                MdBlock.TextBlock("Here is"),
                MdBlock.ImageBlock("Shot", "<screenshots/my demo (1).png>"),
                MdBlock.TextBlock("for review."),
                MdBlock.ImageBlock("Before", "./before.png"),
                MdBlock.TextBlock("- Label:"),
                MdBlock.ImageBlock("Clip", "./clips/demo.mp4"),
                MdBlock.BlockquoteBlock("See"),
                MdBlock.ImageBlock("Chart", "./chart.svg"),
                MdBlock.BlockquoteBlock("And keep `![NotMedia](./code.png)` verbatim"),
            ),
            blocks,
        )
    }

    @Test
    fun parsesAngleBracketLinkDestinationsWithSpacesAndParentheses() {
        val fileLine = "[Report](<file:///home/user/repo/my report (v2).pdf>) tail"
        val fileOpen = fileLine.indexOf('(')
        val fileDest = parseMarkdownLinkDestination(fileLine, fileOpen)
        assertEquals(
            ParsedLinkDestination(
                url = "file:///home/user/repo/my report (v2).pdf",
                endExclusive = fileLine.indexOf(" tail"),
            ),
            fileDest,
        )

        val wikiLine = "[Rust](<https://en.wikipedia.org/wiki/Rust_(programming_language)>)"
        val wikiDest = parseMarkdownLinkDestination(wikiLine, wikiLine.indexOf('('))
        assertEquals(
            ParsedLinkDestination(
                url = "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                endExclusive = wikiLine.length,
            ),
            wikiDest,
        )

        assertNull(parseMarkdownLinkDestination("[Bad](<a<b>)", 5))
        assertNull(parseMarkdownLinkDestination("[Bad](<a\nb>)", 5))
        assertNull(parseMarkdownLinkDestination("[Bad](has space)", 5))

        val bareBalanced = "[Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)) tail"
        assertEquals(
            ParsedLinkDestination(
                url = "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                endExclusive = bareBalanced.indexOf(" tail"),
            ),
            parseMarkdownLinkDestination(bareBalanced, bareBalanced.indexOf('(')),
        )
        assertNull(parseMarkdownLinkDestination("[Bad](https://example.com/a_(b)", 5))
    }

    @Test
    fun splitsMultilineCalloutBodyWithInlineImages() {
        val segments = splitMultilineWithInlineImages("Intro\nLatest chart: ![Chart](plots/chart.svg)\nFooter")
        assertEquals(
            listOf(
                MdBlock.TextBlock("Intro"),
                MdBlock.TextBlock("Latest chart:"),
                MdBlock.ImageBlock("Chart", "plots/chart.svg"),
                MdBlock.TextBlock("Footer"),
            ),
            segments,
        )
    }

    @Test
    fun parsesImagesAndLinkedImagesWithBalancedParenthesesWithoutTruncation() {
        val md = """
            ![Diagram](https://upload.wikimedia.org/wikipedia/commons/a/ab/Rust_(programming_language).png)
            See ![Shot](screenshots/demo_(1).png "Demo") for review.
            [![Thumb](https://example.com/thumb_(1).png)](https://en.wikipedia.org/wiki/Rust_(programming_language))
            Broken ![Oops](https://example.com/a_(b) stays text.
        """.trimIndent()

        val blocks = parseMarkdownBlocks(md)
        assertEquals(
            listOf(
                MdBlock.ImageBlock(
                    "Diagram",
                    "https://upload.wikimedia.org/wikipedia/commons/a/ab/Rust_(programming_language).png",
                ),
                MdBlock.TextBlock("See"),
                MdBlock.ImageBlock("Shot", "screenshots/demo_(1).png"),
                MdBlock.TextBlock("for review."),
                MdBlock.ImageBlock("Thumb", "https://example.com/thumb_(1).png"),
                MdBlock.TextBlock("Broken ![Oops](https://example.com/a_(b) stays text."),
            ),
            blocks,
        )
    }

    @Test
    fun parseMarkdownBlocksStaysLinearOnRepeatedUnclosedImagePrefixes() {
        val unclosedBare = "![a](".repeat(20_000)
        assertEquals(listOf(MdBlock.TextBlock(unclosedBare)), parseMarkdownBlocks(unclosedBare))

        val unclosedAngle = "![a](<".repeat(20_000)
        assertEquals(listOf(MdBlock.TextBlock(unclosedAngle)), parseMarkdownBlocks(unclosedAngle))

        val unclosedLinked = "[![a](".repeat(20_000)
        assertEquals(listOf(MdBlock.TextBlock(unclosedLinked)), parseMarkdownBlocks(unclosedLinked))
    }
}
