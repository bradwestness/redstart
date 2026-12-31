package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextDecoration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ComposerMarkdownTest {
    @Test
    fun appliesAndTogglesAllMarkdownActions() {
        val bold = ComposerMarkdownFormatter.applyFormat(
            TextFieldValue("hello world", TextRange(6, 11)),
            ComposerMarkdownAction.BOLD,
        )
        assertEquals("hello **world**", bold.text)
        assertEquals(TextRange(8, 13), bold.selection)

        val unbold = ComposerMarkdownFormatter.applyFormat(bold, ComposerMarkdownAction.BOLD)
        assertEquals("hello world", unbold.text)
        assertEquals(TextRange(6, 11), unbold.selection)

        val code = ComposerMarkdownFormatter.applyFormat(
            TextFieldValue("run cargo test", TextRange(4, 14)),
            ComposerMarkdownAction.CODE,
        )
        assertEquals("run `cargo test`", code.text)

        val italic = ComposerMarkdownFormatter.applyFormat(
            TextFieldValue("check this", TextRange(6, 10)),
            ComposerMarkdownAction.ITALIC,
        )
        assertEquals("check *this*", italic.text)

        val strike = ComposerMarkdownFormatter.applyFormat(
            TextFieldValue("old value", TextRange(0, 3)),
            ComposerMarkdownAction.STRIKE,
        )
        assertEquals("~~old~~ value", strike.text)

        val block = ComposerMarkdownFormatter.applyFormat(
            TextFieldValue("fn main() {}", TextRange(0, 12)),
            ComposerMarkdownAction.CODE_BLOCK,
        )
        assertEquals("```\nfn main() {}\n```", block.text)

        val quoted = ComposerMarkdownFormatter.applyFormat(
            TextFieldValue("line 1\nline 2", TextRange(0, 13)),
            ComposerMarkdownAction.QUOTE,
        )
        assertEquals("> line 1\n> line 2", quoted.text)

        val unquoted = ComposerMarkdownFormatter.applyFormat(quoted, ComposerMarkdownAction.QUOTE)
        assertEquals("line 1\nline 2", unquoted.text)
    }

    @Test
    fun detectsMarkdownSyntaxAccurately() {
        assertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("Check `main.rs`"))
        assertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("This is **bold**"))
        assertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("This is *italic*"))
        assertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("~~removed~~"))
        assertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("> quoted line"))
        assertTrue(ComposerMarkdownFormatter.hasMarkdownSyntax("```rust\nlet x = 1;\n```"))
        assertFalse(ComposerMarkdownFormatter.hasMarkdownSyntax("Just a plain sentence."))
    }

    @Suppress("DEPRECATION")
    @Test
    fun visualTransformationStylesMarkdownWithIdentityOffsets() {
        val raw = "Check `foo` and **bar** and *baz* and ~~old~~\n```\ncode\n```"
        val vt = ComposerMarkdownVisualTransformation(
            codeBg = Color.DarkGray,
            codeFg = Color.Cyan,
            delimColor = Color.Gray,
            quoteColor = Color.LightGray,
        )
        val transformed = vt.filter(AnnotatedString(raw))
        assertEquals(raw, transformed.text.text)
        assertEquals(0, transformed.offsetMapping.originalToTransformed(0))
        assertEquals(raw.length, transformed.offsetMapping.originalToTransformed(raw.length))
        assertEquals(raw.length, transformed.offsetMapping.transformedToOriginal(raw.length))

        val spans = transformed.text.spanStyles
        assertTrue(spans.any { it.item.fontFamily == FontFamily.Monospace })
        assertTrue(spans.any { it.item.fontWeight == FontWeight.Bold })
        assertTrue(spans.any { it.item.fontStyle == FontStyle.Italic })
        assertTrue(spans.any { it.item.textDecoration == TextDecoration.LineThrough })
    }
}
