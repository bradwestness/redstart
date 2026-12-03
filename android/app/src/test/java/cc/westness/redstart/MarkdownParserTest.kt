package cc.westness.redstart

import org.junit.Assert.assertEquals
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
}
