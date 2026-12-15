package cc.westness.redstart

private data class OpenBlockContext(
    val inOpenFence: Boolean,
    val inOpenMath: Boolean,
)

private data class OpenDelimEntry(
    val delim: String,
    val startIdx: Int,
    val contentStart: Int,
)

private data class TrailingLinkMatch(
    val prefixStart: Int,
    val labelStart: Int,
    val labelEnd: Int,
    val isImage: Boolean,
)

private data class LinkScanState(
    var inCode: Int = 0,
    var openBracket: Int = -1,
    var bracketIsImage: Boolean = false,
)

private val LEADING_MARKER_REGEX = Regex("""^\s*(?:>\s*|#{1,6}\s+|(?:[-*+]|\d+\.)\s+)""")
private val BARE_PREFIX_REGEX = Regex("""^(?:`{1,2}|~{1,2}|#{1,6})$""")

private fun scanOpenBlockContext(lines: List<String>): OpenBlockContext {
    var openFence: String? = null
    var inOpenMath = false
    for (line in lines) {
        val trimmed = line.trim()
        if (openFence != null) {
            if (line.trimStart().startsWith(openFence)) openFence = null
            continue
        }
        if (inOpenMath) {
            if (trimmed == "$$" || (trimmed.endsWith("$$") && trimmed.length > 2)) {
                inOpenMath = false
            }
            continue
        }
        when {
            trimmed.startsWith("```") -> openFence = "```"
            trimmed.startsWith("~~~") -> openFence = "~~~"
            trimmed.startsWith("$$") && !(trimmed.length > 4 && trimmed.endsWith("$$")) -> {
                inOpenMath = true
            }
        }
    }
    return OpenBlockContext(inOpenFence = openFence != null, inOpenMath = inOpenMath)
}

private fun isAsciiWordChar(ch: Char?): Boolean =
    ch != null && (ch in 'a'..'z' || ch in 'A'..'Z' || ch in '0'..'9')

private fun isInlineSpace(ch: Char?): Boolean =
    ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n'

private fun scanBalancedParenEnd(line: String, openParenIdx: Int): Int {
    var depth = 1
    var j = openParenIdx + 1
    while (j < line.length && depth > 0) {
        val c = line[j]
        if (c == '\\') {
            j += 2
            continue
        }
        if (c == '(') depth += 1
        else if (c == ')') depth -= 1
        j += 1
    }
    return if (depth == 0) j else -1
}

private fun countBacktickRun(line: String, start: Int): Int {
    var ticks = 1
    while (start + ticks < line.length && line[start + ticks] == '`') ticks += 1
    return ticks
}

private fun handleClosingBracket(
    line: String,
    bracketCloseIdx: Int,
    scan: LinkScanState,
): Pair<TrailingLinkMatch?, Int> {
    val openBracket = scan.openBracket
    val isImage = scan.bracketIsImage
    scan.openBracket = -1
    val hasParen = bracketCloseIdx + 1 < line.length && line[bracketCloseIdx + 1] == '('
    if (!hasParen) return null to (bracketCloseIdx + 1)
    val endIdx = scanBalancedParenEnd(line, bracketCloseIdx + 1)
    if (endIdx < 0) {
        val labelStart = if (isImage) openBracket + 2 else openBracket + 1
        return TrailingLinkMatch(openBracket, labelStart, bracketCloseIdx, isImage) to line.length
    }
    return null to endIdx
}

private fun stepLinkScanOutsideCode(
    line: String,
    idx: Int,
    scan: LinkScanState,
): Pair<TrailingLinkMatch?, Int> {
    val ch = line[idx]
    if (ch == '!' && line.getOrNull(idx + 1) == '[') {
        scan.openBracket = idx
        scan.bracketIsImage = true
        return null to (idx + 2)
    }
    if (ch == '[') {
        scan.openBracket = idx
        scan.bracketIsImage = false
        return null to (idx + 1)
    }
    if (ch == ']' && scan.openBracket >= 0) {
        return handleClosingBracket(line, idx, scan)
    }
    return null to (idx + 1)
}

private fun toggleCodeFenceTicks(currentTicks: Int, seenTicks: Int): Int = when {
    currentTicks == 0 -> seenTicks
    currentTicks == seenTicks -> 0
    else -> currentTicks
}

private fun findTrailingIncompleteLink(line: String): Pair<TrailingLinkMatch?, Int> {
    val scan = LinkScanState()
    var i = 0
    while (i < line.length) {
        val ch = line[i]
        if (ch == '\\' && scan.inCode == 0) {
            i += 2
        } else if (ch == '`') {
            val ticks = countBacktickRun(line, i)
            scan.inCode = toggleCodeFenceTicks(scan.inCode, ticks)
            i += ticks
        } else if (scan.inCode > 0) {
            i += 1
        } else {
            val (match, nextIdx) = stepLinkScanOutsideCode(line, i, scan)
            if (match != null) return match to -1
            i = nextIdx
        }
    }
    val openImage = if (scan.inCode == 0 && scan.openBracket >= 0 && scan.bracketIsImage) {
        scan.openBracket
    } else {
        -1
    }
    return null to openImage
}

private fun stripIncompleteTrailingLinkOrImage(line: String): String {
    val (linkMatch, openImageBracket) = findTrailingIncompleteLink(line)
    if (linkMatch != null) {
        if (linkMatch.isImage) return line.substring(0, linkMatch.prefixStart)
        val label = line.substring(linkMatch.labelStart, linkMatch.labelEnd)
        return line.substring(0, linkMatch.prefixStart) + label
    }
    if (openImageBracket >= 0) return line.substring(0, openImageBracket)
    return line
}

private fun matchInlineDelimAt(line: String, i: Int): String? = when {
    line.startsWith("***", i) -> "***"
    line.startsWith("**", i) -> "**"
    line.startsWith("~~", i) -> "~~"
    line.startsWith("__", i) -> {
        val prev = line.getOrNull(i - 1)
        val next = line.getOrNull(i + 2)
        if (isAsciiWordChar(prev) && isAsciiWordChar(next)) null else "__"
    }
    line[i] == '*' -> "*"
    else -> null
}

private fun applyInlineDelimToken(
    line: String,
    idx: Int,
    token: String,
    stack: MutableList<OpenDelimEntry>,
) {
    val existingIdx = stack.indexOfLast { it.delim == token }
    if (existingIdx >= 0 && !isInlineSpace(line.getOrNull(idx - 1))) {
        while (stack.size > existingIdx) stack.removeAt(stack.lastIndex)
    } else if (!isInlineSpace(line.getOrNull(idx + token.length))) {
        stack.add(OpenDelimEntry(token, idx, idx + token.length))
    }
}

private fun closeOpenInlineTokens(
    line: String,
    openCode: OpenDelimEntry?,
    stack: List<OpenDelimEntry>,
): String {
    var healed = line
    if (openCode != null) {
        healed = if (openCode.contentStart >= healed.length) {
            healed.substring(0, openCode.startIdx)
        } else {
            healed + openCode.delim
        }
    }
    for (s in stack.lastIndex downTo 0) {
        val entry = stack[s]
        val inner = if (entry.contentStart <= healed.length) healed.substring(entry.contentStart) else ""
        healed = if (inner.isBlank()) healed.substring(0, entry.startIdx) else healed + entry.delim
    }
    return healed
}

private fun updateOpenCodeSpan(
    openCode: OpenDelimEntry?,
    idx: Int,
    ticks: Int,
): OpenDelimEntry? = when {
    openCode == null && ticks <= 2 -> OpenDelimEntry("`".repeat(ticks), idx, idx + ticks)
    openCode != null && openCode.delim.length == ticks -> null
    else -> openCode
}

private fun healInlineDelimitersOnLine(rawLine: String): String {
    val line = stripIncompleteTrailingLinkOrImage(rawLine)
    if (line.isEmpty()) return line

    val startOffset = LEADING_MARKER_REGEX.find(line)?.range?.last?.plus(1) ?: 0
    val stack = mutableListOf<OpenDelimEntry>()
    var openCode: OpenDelimEntry? = null
    var i = startOffset

    while (i < line.length) {
        val ch = line[i]
        if (ch == '\\' && openCode == null) {
            i += 2
        } else if (ch == '`') {
            val ticks = countBacktickRun(line, i)
            openCode = updateOpenCodeSpan(openCode, i, ticks)
            i += ticks
        } else if (openCode != null) {
            i += 1
        } else {
            val token = matchInlineDelimAt(line, i)
            if (token != null) {
                applyInlineDelimToken(line, i, token, stack)
                i += token.length
            } else {
                i += 1
            }
        }
    }
    return closeOpenInlineTokens(line, openCode, stack)
}

/**
 * Optimistically heals incomplete trailing Markdown syntax during active streaming so unclosed
 * bold/italic/code/strikethrough delimiters, partial link URLs, and bare heading/fence prefixes
 * never flash as raw punctuation before snapping into formatted output.
 */
internal fun healStreamingMarkdown(raw: String): String {
    if (raw.isEmpty()) return raw
    val lines = raw.split('\n').toMutableList()
    val ctx = scanOpenBlockContext(lines)
    if (ctx.inOpenFence || ctx.inOpenMath) return raw

    val lastIdx = lines.lastIndex
    val lastLine = lines[lastIdx]
    if (BARE_PREFIX_REGEX.matches(lastLine.trim())) {
        lines[lastIdx] = ""
        return lines.joinToString("\n").trimEnd('\n')
    }

    val healedLast = healInlineDelimitersOnLine(lastLine)
    if (healedLast == lastLine) return raw
    lines[lastIdx] = healedLast
    return lines.joinToString("\n")
}
