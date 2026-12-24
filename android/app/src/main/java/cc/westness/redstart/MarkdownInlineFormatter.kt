package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.em

private const val MAX_INLINE_DEPTH = 8

private data class InlineFormatContext(
    val codeBg: Color,
    val primaryColor: Color,
    val onOpenUrl: ((String) -> Unit)?,
    val onWorkspaceFile: ((String) -> Unit)?,
    val codeFontFamily: FontFamily = FontFamily.Monospace,
    val depth: Int = 0,
    val inLink: Boolean = false,
)

internal fun findInlineCodeSpanEnd(line: String, start: Int): Int {
    if (line.startsWith("``", start)) {
        val end = line.indexOf("``", start + 2)
        if (end > start + 2) return end + 2
    }
    val end = line.indexOf('`', start + 1)
    return if (end > start + 1) end + 1 else -1
}

private fun findClosingLinkBracket(line: String, start: Int): Int {
    var scan = start + 1
    while (scan < line.length) {
        val ch = line[scan]
        if (ch == '`') {
            val codeEnd = findInlineCodeSpanEnd(line, scan)
            if (codeEnd > scan) {
                scan = codeEnd
                continue
            }
        }
        if (ch == '[') return -1
        if (ch == ']') return scan
        scan++
    }
    return -1
}

internal fun findMarkdownLinkEnd(
    line: String,
    start: Int,
    cache: InlineLinkScanCache? = null,
): Int {
    val closeBracket = findClosingLinkBracket(line, start)
    val validBrackets = closeBracket > start + 1 && closeBracket + 1 < line.length && line[closeBracket + 1] == '('
    val dest = if (validBrackets) parseMarkdownLinkDestination(line, closeBracket + 1, cache) else null
    return dest?.endExclusive ?: -1
}

private fun findClosingDelimiter(
    line: String,
    contentStart: Int,
    delimiter: String,
    cache: InlineLinkScanCache,
): Int {
    var j = contentStart
    val limit = line.length - delimiter.length
    while (j <= limit) {
        val skipEnd = when (line[j]) {
            '`' -> findInlineCodeSpanEnd(line, j)
            '[' -> findMarkdownLinkEnd(line, j, cache)
            '<' -> parseAngleAutoLinkUrl(line, j)?.endExclusive ?: -1
            else -> -1
        }
        if (skipEnd > j) {
            j = skipEnd
            continue
        }
        if (line.startsWith(delimiter, j)) return j
        j++
    }
    return -1
}

private fun AnnotatedString.Builder.tryAppendDelimitedSpan(
    line: String,
    start: Int,
    delimiter: String,
    style: SpanStyle,
    ctx: InlineFormatContext,
    exhaustedDelims: MutableSet<String>,
    cache: InlineLinkScanCache,
): Int {
    val contentStart = start + delimiter.length
    if (ctx.depth >= MAX_INLINE_DEPTH || delimiter in exhaustedDelims) {
        append(delimiter)
        return contentStart
    }
    val end = findClosingDelimiter(line, contentStart, delimiter, cache)
    if (end <= contentStart) {
        if (end == -1) exhaustedDelims.add(delimiter)
        append(delimiter)
        return contentStart
    }
    val inner = line.substring(contentStart, end)
    withStyle(style) {
        appendFormattedRunsInternal(inner, ctx.copy(depth = ctx.depth + 1))
    }
    return end + delimiter.length
}

private fun AnnotatedString.Builder.appendInlineCodeRun(inner: String, ctx: InlineFormatContext) {
    val autoUrl = if (ctx.inLink) null else safeAutoLinkHttpUrl(inner)
    val baseStyle = SpanStyle(
        fontFamily = ctx.codeFontFamily,
        fontFeatureSettings = "calt, liga",
        background = ctx.codeBg,
        fontSize = 0.86.em,
    )
    if (autoUrl != null) {
        val linkStyle = TextLinkStyles(
            style = baseStyle.copy(color = ctx.primaryColor, textDecoration = TextDecoration.Underline),
        )
        withLink(
            LinkAnnotation.Url(
                url = autoUrl,
                styles = linkStyle,
                linkInteractionListener = ctx.onOpenUrl?.let { handler ->
                    LinkInteractionListener { handler(autoUrl) }
                },
            ),
        ) { append(" $inner ") }
    } else {
        withStyle(baseStyle) { append(" $inner ") }
    }
}

private fun AnnotatedString.Builder.tryAppendInlineCode(
    line: String,
    start: Int,
    ctx: InlineFormatContext,
): Int {
    if (line.startsWith("``", start)) {
        val end = line.indexOf("``", start + 2)
        if (end > start + 2) {
            val raw = line.substring(start + 2, end)
            val inner = if (raw.length >= 2 && raw.startsWith(' ') && raw.endsWith(' ') && raw.isNotBlank()) {
                raw.substring(1, raw.length - 1)
            } else {
                raw
            }
            appendInlineCodeRun(inner, ctx)
            return end + 2
        }
    }
    val end = line.indexOf('`', start + 1)
    if (end <= start + 1) {
        append('`')
        return start + 1
    }
    appendInlineCodeRun(line.substring(start + 1, end), ctx)
    return end + 1
}

private fun AnnotatedString.Builder.tryAppendAutoLink(
    line: String,
    start: Int,
    ctx: InlineFormatContext,
    cache: InlineLinkScanCache,
): Int? {
    val parsed = parseAngleAutoLinkUrl(line, start) ?: parseBareHttpUrl(line, start, cache) ?: return null
    if (ctx.inLink) {
        append(line, start, parsed.endExclusive)
        return parsed.endExclusive
    }
    val linkStyle = TextLinkStyles(
        style = SpanStyle(
            color = ctx.primaryColor,
            fontWeight = FontWeight.Medium,
            textDecoration = TextDecoration.Underline,
        ),
    )
    withLink(
        LinkAnnotation.Url(
            url = parsed.url,
            styles = linkStyle,
            linkInteractionListener = ctx.onOpenUrl?.let { handler ->
                LinkInteractionListener { handler(parsed.url) }
            },
        ),
    ) { append(parsed.url) }
    return parsed.endExclusive
}

private fun AnnotatedString.Builder.appendLinkLabel(label: String, ctx: InlineFormatContext) {
    if (ctx.depth < MAX_INLINE_DEPTH) {
        appendFormattedRunsInternal(label, ctx.copy(depth = ctx.depth + 1, inLink = true))
    } else {
        append(label)
    }
}

private fun AnnotatedString.Builder.tryAppendMarkdownLink(
    line: String,
    start: Int,
    ctx: InlineFormatContext,
    cache: InlineLinkScanCache,
): Int {
    val closeBracket = findClosingLinkBracket(line, start)
    val validBrackets = closeBracket > start + 1 && closeBracket + 1 < line.length && line[closeBracket + 1] == '('
    val dest = if (validBrackets) parseMarkdownLinkDestination(line, closeBracket + 1, cache) else null
    if (dest == null) {
        append('[')
        return start + 1
    }
    val label = line.substring(start + 1, closeBracket)
    val url = dest.url
    val linkStyle = TextLinkStyles(
        style = SpanStyle(
            color = ctx.primaryColor,
            fontWeight = FontWeight.Medium,
            textDecoration = TextDecoration.Underline,
        ),
    )
    val fileHandler = ctx.onWorkspaceFile
    when {
        isSafeFileLinkUrl(url) && fileHandler != null -> {
            withLink(
                LinkAnnotation.Clickable(
                    tag = "workspace_file",
                    styles = linkStyle,
                    linkInteractionListener = LinkInteractionListener {
                        fileHandler(url)
                    },
                ),
            ) { appendLinkLabel(label, ctx) }
        }
        isSafeWebLinkUrl(url) -> {
            withLink(
                LinkAnnotation.Url(
                    url = url,
                    styles = linkStyle,
                    linkInteractionListener = ctx.onOpenUrl?.let { handler ->
                        LinkInteractionListener { handler(url) }
                    },
                ),
            ) { appendLinkLabel(label, ctx) }
        }
        else -> {
            withStyle(SpanStyle(color = ctx.primaryColor, fontWeight = FontWeight.Medium)) {
                appendLinkLabel(label, ctx)
            }
        }
    }
    return dest.endExclusive
}

private fun canStartInlineMath(line: String, index: Int, noMathUntil: Int): Boolean =
    line[index] == '$' &&
        index >= noMathUntil &&
        (index == 0 || (line[index - 1] != '\\' && line[index - 1] != '$'))

private fun canStartAutoLink(line: String, index: Int): Boolean =
    line[index] == '<' || line[index] == 'h' || line[index] == 'H'

private fun AnnotatedString.Builder.appendFormattedRunsInternal(
    line: String,
    ctx: InlineFormatContext,
) {
    val exhaustedDelims = HashSet<String>()
    val cache = InlineLinkScanCache()
    var noMathUntil = -1
    var i = 0
    while (i < line.length) {
        i = when {
            line.startsWith("***", i) -> tryAppendDelimitedSpan(
                line, i, "***", SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic),
                ctx, exhaustedDelims, cache,
            )
            line.startsWith("**", i) -> tryAppendDelimitedSpan(
                line, i, "**", SpanStyle(fontWeight = FontWeight.Bold),
                ctx, exhaustedDelims, cache,
            )
            line.startsWith("__", i) -> tryAppendDelimitedSpan(
                line, i, "__", SpanStyle(fontWeight = FontWeight.Bold),
                ctx, exhaustedDelims, cache,
            )
            line.startsWith("~~", i) -> tryAppendDelimitedSpan(
                line, i, "~~", SpanStyle(textDecoration = TextDecoration.LineThrough),
                ctx, exhaustedDelims, cache,
            )
            line[i] == '`' -> tryAppendInlineCode(line, i, ctx)
            canStartInlineMath(line, i, noMathUntil) -> {
                val res = tryAppendInlineMath(line, i, cache, allowLinks = !ctx.inLink)
                if (res.reachedEnd > noMathUntil) noMathUntil = res.reachedEnd
                res.nextIndex
            }
            line[i] == '*' -> tryAppendDelimitedSpan(
                line, i, "*", SpanStyle(fontStyle = FontStyle.Italic),
                ctx, exhaustedDelims, cache,
            )
            line[i] == '[' && !ctx.inLink -> tryAppendMarkdownLink(line, i, ctx, cache)
            canStartAutoLink(line, i) -> tryAppendAutoLink(line, i, ctx, cache) ?: run {
                append(line[i])
                i + 1
            }
            else -> {
                append(line[i])
                i + 1
            }
        }
    }
}

internal fun AnnotatedString.Builder.appendFormattedRuns(
    line: String,
    codeBg: Color,
    primaryColor: Color,
    onOpenUrl: ((String) -> Unit)? = null,
    onWorkspaceFile: ((String) -> Unit)? = null,
    codeFontFamily: FontFamily = FontFamily.Monospace,
) {
    appendFormattedRunsInternal(
        line,
        InlineFormatContext(codeBg, primaryColor, onOpenUrl, onWorkspaceFile, codeFontFamily),
    )
}

private val HEADING_REGEX = Regex("""^(#{1,6})\s+(.*)$""")
private val ORDERED_LIST_REGEX = Regex("""^(\d+)\.\s+(.*)$""")

internal fun renderInlineMarkdown(
    text: String,
    codeBg: Color,
    primaryColor: Color,
    onWorkspaceFile: ((String) -> Unit)? = null,
    onOpenUrl: ((String) -> Unit)? = null,
    codeFontFamily: FontFamily = FontFamily.Monospace,
): AnnotatedString = buildAnnotatedString {
    val lines = text.lines()
    lines.forEachIndexed { lineIdx, rawLine ->
        val trimmed = rawLine.trimStart()
        val indent = rawLine.length - trimmed.length
        val headingMatch = HEADING_REGEX.matchEntire(trimmed)
        val orderedMatch = if (headingMatch == null) ORDERED_LIST_REGEX.matchEntire(trimmed) else null
        if (headingMatch != null) {
            val level = headingMatch.groupValues[1].length
            val content = headingMatch.groupValues[2]
            val size = when (level) {
                1 -> 1.30.em
                2 -> 1.18.em
                3 -> 1.07.em
                4 -> 1.00.em
                else -> 0.94.em
            }
            withStyle(SpanStyle(fontWeight = FontWeight.Bold, fontSize = size)) {
                appendFormattedRuns(content, codeBg, primaryColor, onOpenUrl, onWorkspaceFile, codeFontFamily)
            }
        } else if (trimmed.startsWith("- ") || trimmed.startsWith("* ") || trimmed.startsWith("+ ")) {
            val prefixSpaces = " ".repeat((indent / 2).coerceAtMost(4) * 2)
            append("$prefixSpaces• ")
            appendFormattedRuns(trimmed.drop(2), codeBg, primaryColor, onOpenUrl, onWorkspaceFile, codeFontFamily)
        } else if (orderedMatch != null) {
            val prefixSpaces = " ".repeat((indent / 2).coerceAtMost(4) * 2)
            withStyle(SpanStyle(fontWeight = FontWeight.Medium)) {
                append("$prefixSpaces${orderedMatch.groupValues[1]}. ")
            }
            appendFormattedRuns(orderedMatch.groupValues[2], codeBg, primaryColor, onOpenUrl, onWorkspaceFile, codeFontFamily)
        } else {
            appendFormattedRuns(rawLine, codeBg, primaryColor, onOpenUrl, onWorkspaceFile, codeFontFamily)
        }

        if (lineIdx < lines.lastIndex) append('\n')
    }
}
