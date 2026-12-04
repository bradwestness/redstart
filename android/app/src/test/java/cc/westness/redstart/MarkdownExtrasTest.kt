package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkdownExtrasTest {
    @Test
    fun parsesDisplayMathBlocksSingleAndMultiline() {
        val md = """
            Intro
            $$ E = mc^2 $$
            $$
            \frac{a}{b}
            $$
            $$
            x + y
        """.trimIndent()
        val blocks = parseMarkdownBlocks(md)
        assertEquals(4, blocks.size)
        assertEquals(MdBlock.TextBlock("Intro"), blocks[0])
        assertEquals(MdBlock.MathBlock("E = mc^2", closed = true), blocks[1])
        assertEquals(MdBlock.MathBlock("\\frac{a}{b}", closed = true), blocks[2])
        assertEquals(MdBlock.MathBlock("x + y", closed = false), blocks[3])
    }

    @Test
    fun tracksClosedFlagOnMermaidFence() {
        val closed = parseMarkdownBlocks("```mermaid\nflowchart LR\n  A --> B\n```")
        assertEquals(1, closed.size)
        val cBlock = closed[0] as MdBlock.CodeBlock
        assertEquals("mermaid", cBlock.language)
        assertTrue(cBlock.closed)

        val streaming = parseMarkdownBlocks("```mermaid\nflowchart LR\n  A --> B")
        assertEquals(1, streaming.size)
        val sBlock = streaming[0] as MdBlock.CodeBlock
        assertFalse(sBlock.closed)
    }

    @Test
    fun parsesGitHubCalloutsSeparatelyFromBlockquotes() {
        val md = """
            > [!WARNING]
            > Watch out for edge cases.

            > Plain quote line.
        """.trimIndent()
        val blocks = parseMarkdownBlocks(md)
        assertEquals(2, blocks.size)
        val callout = blocks[0] as MdBlock.CalloutBlock
        assertEquals(CalloutKind.WARNING, callout.kind)
        assertEquals("Watch out for edge cases.", callout.text)
        assertEquals(MdBlock.BlockquoteBlock("Plain quote line."), blocks[1])
    }

    @Test
    fun formatsDoubleBackticksInlineMathAndOrderedLists() {
        val rendered = renderInlineMarkdown(
            text = "1. Use `` ` `` and \$E = mc^2\$ (not \$5 or \$5-\$10)\n  - nested item",
            codeBg = Color.DarkGray,
            primaryColor = Color.Blue,
        ).text
        assertTrue("Expected literal backtick code span: $rendered", rendered.contains(" ` "))
        assertTrue("Expected inline math rendered without $: $rendered", rendered.contains("E = mc2"))
        assertTrue("Expected currency preserved: $rendered", rendered.contains("\$5 or \$5-\$10"))
        assertTrue("Expected numbered item preserved: $rendered", rendered.contains("1. "))
        assertTrue("Expected nested bullet preserved: $rendered", rendered.contains("  • nested item"))
    }

    @Test
    fun rejectsUnsafeSvgPayloadsAndHandlesComposerHistoryNav() {
        assertTrue(isSafeHostSvg("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"))
        assertFalse(isSafeHostSvg("<!DOCTYPE svg><svg></svg>"))
        assertFalse(isSafeHostSvg("<svg><script>alert(1)</script></svg>"))
        assertFalse(isSafeHostSvg("<svg><use href=\"#a\"/></svg>"))

        val nav = ComposerHistoryNavigator()
        var editedId: String? = null
        var draft = ""
        val queued = listOf(QueuedFollowUp(id = "q-1", text = "queued follow-up"))
        val history = listOf("first prompt", "second prompt")

        // ArrowUp when composer is empty edits latest queued prompt.
        assertTrue(nav.onUp("s1", "", queued, history, { editedId = it }, { draft = it }))
        assertEquals("q-1", editedId)

        // ArrowUp with empty queue walks backward through sent history, ArrowDown restores draft.
        assertTrue(nav.onUp("s1", "wip", emptyList(), history, {}, { draft = it }))
        assertEquals("second prompt", draft)
        assertTrue(nav.onUp("s1", draft, emptyList(), history, {}, { draft = it }))
        assertEquals("first prompt", draft)
        assertTrue(nav.onDown("s1", history) { draft = it })
        assertEquals("second prompt", draft)
        assertTrue(nav.onDown("s1", history) { draft = it })
        assertEquals("wip", draft)
    }
}
