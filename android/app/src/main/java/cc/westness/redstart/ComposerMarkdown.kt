package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextDecoration

internal enum class ComposerMarkdownAction {
    BOLD,
    ITALIC,
    CODE,
    CODE_BLOCK,
    STRIKE,
    QUOTE,
}

internal object ComposerMarkdownFormatter {
    private val SYNTAX_REGEX = Regex(
        """(`[^`\n]+`|```|\*\*[^*\n]+\*\*|__[^_\n]+__|~~[^~\n]+~~|(?<![\w*])\*[^*\n]+\*(?![\w*])|(?<![\w_])_[^_\n]+_(?![\w_])|^\s{0,3}(?:>\s?|#{1,6}\s|[-*+]\s|\d+\.\s)|\[[^\]\n]+\]\([^)\n]+\))""",
        setOf(RegexOption.MULTILINE),
    )

    fun hasMarkdownSyntax(text: String): Boolean =
        text.isNotEmpty() && SYNTAX_REGEX.containsMatchIn(text)

    fun resolveShortcut(ev: KeyEvent): ComposerMarkdownAction? {
        if (!ev.isCtrlPressed && !ev.isMetaPressed) return null
        return when {
            !ev.isShiftPressed && ev.key == Key.B -> ComposerMarkdownAction.BOLD
            !ev.isShiftPressed && ev.key == Key.I -> ComposerMarkdownAction.ITALIC
            !ev.isShiftPressed && ev.key == Key.E -> ComposerMarkdownAction.CODE
            ev.isShiftPressed && ev.key == Key.X -> ComposerMarkdownAction.STRIKE
            ev.isShiftPressed && ev.key == Key.C -> ComposerMarkdownAction.CODE_BLOCK
            else -> null
        }
    }

    fun applyFormat(value: TextFieldValue, action: ComposerMarkdownAction): TextFieldValue {
        val text = value.text
        val start = value.selection.min.coerceIn(0, text.length)
        val end = value.selection.max.coerceIn(start, text.length)
        return when (action) {
            ComposerMarkdownAction.BOLD -> toggleWrap(text, start, end, "**")
            ComposerMarkdownAction.ITALIC -> toggleWrap(text, start, end, "*")
            ComposerMarkdownAction.CODE -> toggleWrap(text, start, end, "`")
            ComposerMarkdownAction.STRIKE -> toggleWrap(text, start, end, "~~")
            ComposerMarkdownAction.CODE_BLOCK -> applyCodeBlock(text, start, end)
            ComposerMarkdownAction.QUOTE -> toggleQuote(text, start, end)
        }
    }

    private fun toggleWrap(text: String, start: Int, end: Int, delim: String): TextFieldValue {
        val len = delim.length
        val selected = text.substring(start, end)
        val wrappedOutside = start >= len &&
            end + len <= text.length &&
            text.substring(start - len, start) == delim &&
            text.substring(end, end + len) == delim
        if (wrappedOutside) {
            val next = text.substring(0, start - len) + selected + text.substring(end + len)
            return TextFieldValue(next, TextRange(start - len, end - len))
        }
        val wrappedInside = selected.length >= len * 2 &&
            selected.startsWith(delim) &&
            selected.endsWith(delim)
        if (wrappedInside) {
            val inner = selected.substring(len, selected.length - len)
            val next = text.substring(0, start) + inner + text.substring(end)
            return TextFieldValue(next, TextRange(start, start + inner.length))
        }
        val next = text.substring(0, start) + delim + selected + delim + text.substring(end)
        val caret = start + len
        return TextFieldValue(next, TextRange(caret, caret + selected.length))
    }

    private fun applyCodeBlock(text: String, start: Int, end: Int): TextFieldValue {
        val selected = text.substring(start, end)
        val prefix = if (start > 0 && text[start - 1] != '\n') "\n```\n" else "```\n"
        val suffix = if (end < text.length && text[end] != '\n') "\n```\n" else "\n```"
        val next = text.substring(0, start) + prefix + selected + suffix + text.substring(end)
        val innerStart = start + prefix.length
        return TextFieldValue(next, TextRange(innerStart, innerStart + selected.length))
    }

    private fun toggleQuote(text: String, start: Int, end: Int): TextFieldValue {
        val lineStart = text.lastIndexOf('\n', (start - 1).coerceAtLeast(0))
            .let { if (start == 0 || it < 0) 0 else it + 1 }
        val lineEnd = text.indexOf('\n', end).let { if (it < 0) text.length else it }
        val lines = text.substring(lineStart, lineEnd).split('\n')
        val allQuoted = lines.all { it.startsWith("> ") || it == ">" }
        val updated = lines.joinToString("\n") { line ->
            if (allQuoted) {
                when {
                    line.startsWith("> ") -> line.drop(2)
                    line.startsWith(">") -> line.drop(1)
                    else -> line
                }
            } else {
                "> $line"
            }
        }
        val next = text.substring(0, lineStart) + updated + text.substring(lineEnd)
        return TextFieldValue(next, TextRange(lineStart, lineStart + updated.length))
    }
}

@Suppress("DEPRECATION")
internal class ComposerMarkdownVisualTransformation(
    private val codeBg: Color,
    private val codeFg: Color,
    private val delimColor: Color,
    private val quoteColor: Color,
) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        if (!ComposerMarkdownFormatter.hasMarkdownSyntax(text.text)) {
            return TransformedText(text, OffsetMapping.Identity)
        }
        val raw = text.text
        val styled = buildAnnotatedString {
            append(raw)
            highlightDocument(raw)
        }
        return TransformedText(styled, OffsetMapping.Identity)
    }

    private fun AnnotatedString.Builder.highlightDocument(raw: String) {
        var offset = 0
        var inFence = false
        val lines = raw.split('\n')
        for (line in lines) {
            val end = offset + line.length
            val trimmed = line.trimStart()
            if (trimmed.startsWith("```")) {
                addStyle(SpanStyle(color = delimColor, fontFamily = FontFamily.Monospace), offset, end)
                inFence = !inFence
            } else if (inFence) {
                addStyle(
                    SpanStyle(color = codeFg, background = codeBg, fontFamily = FontFamily.Monospace),
                    offset,
                    end,
                )
            } else {
                highlightLine(line, offset)
            }
            offset = end + 1
        }
    }

    private fun AnnotatedString.Builder.highlightLine(line: String, lineOffset: Int) {
        val quoteMatch = QUOTE_PREFIX.find(line)
        if (quoteMatch != null) {
            val markerEnd = lineOffset + quoteMatch.value.length
            addStyle(SpanStyle(color = delimColor), lineOffset, markerEnd)
            addStyle(
                SpanStyle(color = quoteColor, fontStyle = FontStyle.Italic),
                markerEnd,
                lineOffset + line.length,
            )
            highlightInline(line.substring(quoteMatch.value.length), markerEnd)
            return
        }
        highlightInline(line, lineOffset)
    }

    private fun AnnotatedString.Builder.highlightInline(segment: String, baseOffset: Int) {
        val occupied = BooleanArray(segment.length)
        applyPattern(segment, baseOffset, occupied, INLINE_CODE_REGEX, delimLen = 1) { s, e ->
            addStyle(
                SpanStyle(color = codeFg, background = codeBg, fontFamily = FontFamily.Monospace),
                s,
                e,
            )
        }
        applyPattern(segment, baseOffset, occupied, BOLD_ITALIC_REGEX, delimLen = 3) { s, e ->
            addStyle(SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic), s, e)
        }
        applyPattern(segment, baseOffset, occupied, BOLD_REGEX, delimLen = 2) { s, e ->
            addStyle(SpanStyle(fontWeight = FontWeight.Bold), s, e)
        }
        applyPattern(segment, baseOffset, occupied, STRIKE_REGEX, delimLen = 2) { s, e ->
            addStyle(SpanStyle(textDecoration = TextDecoration.LineThrough, color = quoteColor), s, e)
        }
        applyPattern(segment, baseOffset, occupied, ITALIC_REGEX, delimLen = 1) { s, e ->
            addStyle(SpanStyle(fontStyle = FontStyle.Italic), s, e)
        }
    }

    private fun AnnotatedString.Builder.applyPattern(
        segment: String,
        baseOffset: Int,
        occupied: BooleanArray,
        regex: Regex,
        delimLen: Int,
        styleInner: (Int, Int) -> Unit,
    ) {
        for (match in regex.findAll(segment)) {
            val r = match.range
            if (isRangeOccupied(occupied, r)) continue
            markRangeOccupied(occupied, r)
            val absStart = baseOffset + r.first
            val absEnd = baseOffset + r.last + 1
            addStyle(SpanStyle(color = delimColor), absStart, absStart + delimLen)
            addStyle(SpanStyle(color = delimColor), absEnd - delimLen, absEnd)
            styleInner(absStart + delimLen, absEnd - delimLen)
        }
    }

    private fun isRangeOccupied(occupied: BooleanArray, range: IntRange): Boolean {
        for (i in range) {
            if (occupied[i]) return true
        }
        return false
    }

    private fun markRangeOccupied(occupied: BooleanArray, range: IntRange) {
        for (i in range) occupied[i] = true
    }

    private companion object {
        val QUOTE_PREFIX = Regex("""^\s{0,3}>\s?""")
        val INLINE_CODE_REGEX = Regex("""`[^`\n]+`""")
        val BOLD_ITALIC_REGEX = Regex("""\*\*\*[^*\n]+\*\*\*""")
        val BOLD_REGEX = Regex("""\*\*[^*\n]+\*\*|__[^_\n]+__""")
        val STRIKE_REGEX = Regex("""~~[^~\n]+~~""")
        val ITALIC_REGEX = Regex("""(?<![\w*])\*[^*\n]+\*(?![\w*])|(?<![\w_])_[^_\n]+_(?![\w_])""")
    }
}
