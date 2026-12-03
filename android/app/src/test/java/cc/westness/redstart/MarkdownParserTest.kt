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
}
