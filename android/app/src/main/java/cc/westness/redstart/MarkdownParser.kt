package cc.westness.redstart

internal enum class TableAlign { LEFT, CENTER, RIGHT }

internal enum class CalloutKind { NOTE, TIP, IMPORTANT, WARNING, CAUTION }

internal data class TaskListItem(
    val checked: Boolean,
    val text: String,
    val indentLevel: Int = 0,
)

internal sealed interface MdBlock {
    data class TextBlock(val text: String) : MdBlock
    data class CodeBlock(val language: String, val code: String, val closed: Boolean = true) : MdBlock
    data class MathBlock(val latex: String, val closed: Boolean = true) : MdBlock
    data class TableBlock(
        val headers: List<String>,
        val alignments: List<TableAlign>,
        val rows: List<List<String>>,
    ) : MdBlock
    data class ImageBlock(val alt: String, val url: String) : MdBlock
    data class BlockquoteBlock(val text: String) : MdBlock
    data class CalloutBlock(val kind: CalloutKind, val text: String) : MdBlock
    data class TaskListBlock(val items: List<TaskListItem>) : MdBlock
    data object HorizontalRule : MdBlock
}

private const val MD_DEST_PATTERN = """(<[^>\r\n]+>|[^)\s]+)"""
private const val MD_DEST_NON_CAP = """(?:<[^>\r\n]+>|[^)\s]+)"""
private val STANDALONE_IMAGE_REGEX = Regex("""^!\[([^\[\]]*)]\($MD_DEST_PATTERN(?:\s+"[^"]*")?\)$""")
private val LINKED_IMAGE_REGEX = Regex("""^\[!\[([^\[\]]*)]\($MD_DEST_PATTERN(?:\s+"[^"]*")?\)]\($MD_DEST_NON_CAP\)$""")
private val INLINE_IMAGE_REGEX = Regex(
    """\[!\[([^\[\]]*)]\($MD_DEST_PATTERN(?:\s+"[^"]*")?\)]\($MD_DEST_NON_CAP\)|!\[([^\[\]]*)]\($MD_DEST_PATTERN(?:\s+"[^"]*")?\)""",
)
private val BARE_LIST_PREFIX_REGEX = Regex("""^\s*(?:[-*+]|\d+[.)])\s*$""")
private val HR_REGEX = Regex("""^(?:[-*_]\s*){3,}$""")
private val TASK_ITEM_REGEX = Regex("""^(\s*)[-*+]\s+\[([ xX])]\s+(.*)$""")
private val TABLE_SEP_CELL_REGEX = Regex("""^:?-{3,}:?$""")
private val CALLOUT_HEADER_REGEX = Regex("""^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)]\s*$""", RegexOption.IGNORE_CASE)

private data class ParsedBlock(val block: MdBlock, val nextIdx: Int)
private data class ParsedBlocks(val blocks: List<MdBlock>, val nextIdx: Int)

private fun splitTableRow(line: String): List<String> {
    var s = line.trim()
    if (s.startsWith('|')) s = s.drop(1)
    if (s.endsWith('|') && !s.endsWith("\\|")) s = s.dropLast(1)
    val cells = mutableListOf<String>()
    val cur = StringBuilder()
    var i = 0
    while (i < s.length) {
        if (s[i] == '\\' && i + 1 < s.length && s[i + 1] == '|') {
            cur.append('|')
            i += 2
        } else if (s[i] == '|') {
            cells.add(cur.toString().trim())
            cur.clear()
            i += 1
        } else {
            cur.append(s[i])
            i += 1
        }
    }
    cells.add(cur.toString().trim())
    return cells
}

private fun parseTableSeparator(line: String): List<TableAlign>? {
    if (!line.contains('|') && !line.contains('-')) return null
    val cells = splitTableRow(line)
    if (cells.isEmpty() || cells.any { it.isEmpty() || !TABLE_SEP_CELL_REGEX.matches(it) }) {
        return null
    }
    return cells.map { cell ->
        val left = cell.startsWith(':')
        val right = cell.endsWith(':')
        when {
            left && right -> TableAlign.CENTER
            right -> TableAlign.RIGHT
            else -> TableAlign.LEFT
        }
    }
}

private fun normalizeImageDestination(raw: String): String {
    val trimmed = raw.trim()
    if (trimmed.startsWith("<") && trimmed.endsWith(">") && trimmed.length >= 2) {
        val inner = trimmed.substring(1, trimmed.length - 1).trim()
        return if (inner.any { it.isWhitespace() }) "<$inner>" else inner
    }
    return trimmed
}

private fun parseStandaloneImage(trimmed: String): MdBlock.ImageBlock? {
    STANDALONE_IMAGE_REGEX.matchEntire(trimmed)?.let { m ->
        return MdBlock.ImageBlock(alt = m.groupValues[1], url = normalizeImageDestination(m.groupValues[2]))
    }
    LINKED_IMAGE_REGEX.matchEntire(trimmed)?.let { m ->
        return MdBlock.ImageBlock(alt = m.groupValues[1], url = normalizeImageDestination(m.groupValues[2]))
    }
    return null
}

private fun findCodeSpanRanges(line: String): List<IntRange> {
    if (!line.contains('`')) return emptyList()
    val ranges = mutableListOf<IntRange>()
    var i = 0
    while (i < line.length) {
        if (line[i] != '`') {
            i++
            continue
        }
        val delim = if (i + 1 < line.length && line[i + 1] == '`') "``" else "`"
        val close = line.indexOf(delim, i + delim.length)
        if (close > i) {
            ranges.add(i..(close + delim.length - 1))
            i = close + delim.length
        } else {
            i += delim.length
        }
    }
    return ranges
}

internal data class ParsedLinkDestination(
    val url: String,
    val endExclusive: Int,
)

internal fun isSafeWebLinkUrl(url: String): Boolean {
    val validScheme = url.startsWith("https://", ignoreCase = true) ||
        url.startsWith("http://", ignoreCase = true) ||
        url.startsWith("mailto:", ignoreCase = true)
    return validScheme && url.none { it.isWhitespace() || it.isISOControl() }
}

internal fun isSafeFileLinkUrl(url: String): Boolean =
    url.startsWith("file:///", ignoreCase = true) && url.none { it.isISOControl() }

private fun parseAngleBracketLinkDestination(line: String, start: Int): ParsedLinkDestination? {
    var i = start + 1
    while (i < line.length) {
        val ch = line[i]
        if (ch == '<' || ch == '\r' || ch == '\n') return null
        if (ch == '>') {
            val closeParen = i + 1
            if (line.getOrNull(closeParen) != ')') return null
            val inner = line.substring(start + 1, i).trim()
            return if (inner.isEmpty()) null else ParsedLinkDestination(inner, closeParen + 1)
        }
        i++
    }
    return null
}

/**
 * Parses a CommonMark inline link destination starting at `(` in `[label](dest)`.
 * Supports `<...>` destinations (allowing spaces and parentheses, rejecting nested `<` or newlines)
 * and bare destinations terminated by `)` (rejecting internal whitespace).
 */
internal fun parseMarkdownLinkDestination(line: String, openParenIndex: Int): ParsedLinkDestination? {
    val start = openParenIndex + 1
    if (start >= line.length) return null
    if (line[start] == '<') return parseAngleBracketLinkDestination(line, start)
    val closeParen = line.indexOf(')', start)
    if (closeParen <= start) return null
    val raw = line.substring(start, closeParen).trim()
    if (raw.isEmpty() || raw.any { it.isWhitespace() }) return null
    return ParsedLinkDestination(url = raw, endExclusive = closeParen + 1)
}

internal fun splitLineWithInlineImages(line: String, wrapText: (String) -> MdBlock): List<MdBlock>? {
    if (!line.contains("![")) return null
    val codeRanges = findCodeSpanRanges(line)
    val matches = INLINE_IMAGE_REGEX.findAll(line)
        .filter { m -> codeRanges.none { r -> m.range.first <= r.last && r.first <= m.range.last } }
        .toList()
    if (matches.isEmpty()) return null
    val out = mutableListOf<MdBlock>()
    var cursor = 0
    for (m in matches) {
        val rawBefore = line.substring(cursor, m.range.first)
        val before = if (cursor == 0) rawBefore.trimEnd() else rawBefore.trim()
        if (before.isNotBlank() && !BARE_LIST_PREFIX_REGEX.matches(before)) {
            out.add(wrapText(before))
        }
        val isLinked = m.groups[1] != null
        val alt = if (isLinked) m.groupValues[1] else m.groupValues[3]
        val dest = if (isLinked) m.groupValues[2] else m.groupValues[4]
        out.add(MdBlock.ImageBlock(alt = alt, url = normalizeImageDestination(dest)))
        cursor = m.range.last + 1
    }
    val after = line.substring(cursor).trim()
    if (after.isNotEmpty()) out.add(wrapText(after))
    return out
}

internal fun splitMultilineWithInlineImages(text: String): List<MdBlock> {
    if (text.isBlank()) return emptyList()
    if (!text.contains("![")) return listOf(MdBlock.TextBlock(text))
    val out = mutableListOf<MdBlock>()
    val buf = StringBuilder()
    fun flush() {
        val s = buf.toString().trimEnd()
        if (s.isNotEmpty()) out.add(MdBlock.TextBlock(s))
        buf.clear()
    }
    for (line in text.lines()) {
        val split = splitLineWithInlineImages(line) { MdBlock.TextBlock(it) }
        if (split != null) {
            flush()
            out.addAll(split)
        } else {
            if (buf.isNotEmpty()) buf.append('\n')
            buf.append(line)
        }
    }
    flush()
    return out
}

private fun parseFencedCodeBlock(lines: List<String>, startIdx: Int): ParsedBlock? {
    val trimmed = lines[startIdx].trim()
    val fence = when {
        trimmed.startsWith("```") -> "```"
        trimmed.startsWith("~~~") -> "~~~"
        else -> return null
    }
    val lang = trimmed.removePrefix(fence).trim()
    val codeBuf = StringBuilder()
    var closed = false
    var idx = startIdx + 1
    while (idx < lines.size) {
        val inner = lines[idx]
        if (inner.trimStart().startsWith(fence)) {
            closed = true
            idx++
            break
        }
        if (codeBuf.isNotEmpty()) codeBuf.append('\n')
        codeBuf.append(inner)
        idx++
    }
    return ParsedBlock(MdBlock.CodeBlock(lang, codeBuf.toString().trimEnd(), closed), idx)
}

private fun parseMathBlock(lines: List<String>, startIdx: Int): ParsedBlock? {
    val trimmed = lines[startIdx].trim()
    if (!trimmed.startsWith("$$")) return null
    if (trimmed.length > 4 && trimmed.endsWith("$$")) {
        val inner = trimmed.removePrefix("$$").removeSuffix("$$").trim()
        return ParsedBlock(MdBlock.MathBlock(inner, closed = true), startIdx + 1)
    }
    val buf = StringBuilder()
    val firstRest = trimmed.removePrefix("$$").trim()
    if (firstRest.isNotEmpty()) buf.append(firstRest)
    var closed = false
    var idx = startIdx + 1
    while (idx < lines.size) {
        val cur = lines[idx].trim()
        if (cur == "$$") {
            closed = true
            idx++
            break
        }
        if (cur.endsWith("$$") && cur.length > 2) {
            if (buf.isNotEmpty()) buf.append('\n')
            buf.append(cur.removeSuffix("$$").trim())
            closed = true
            idx++
            break
        }
        if (buf.isNotEmpty()) buf.append('\n')
        buf.append(lines[idx])
        idx++
    }
    return ParsedBlock(MdBlock.MathBlock(buf.toString().trim(), closed), idx)
}

private fun parsePipeTableBlock(lines: List<String>, startIdx: Int): ParsedBlock? {
    val line = lines[startIdx]
    if (!line.contains('|') || startIdx + 1 >= lines.size) return null
    val sep = parseTableSeparator(lines[startIdx + 1]) ?: return null
    val headers = splitTableRow(line)
    if (headers.size != sep.size) return null
    var idx = startIdx + 2
    val rows = mutableListOf<List<String>>()
    while (idx < lines.size) {
        val rowLine = lines[idx]
        if (rowLine.isBlank() || !rowLine.contains('|')) break
        val cells = splitTableRow(rowLine)
        rows.add(List(headers.size) { c -> cells.getOrElse(c) { "" } })
        idx++
    }
    return ParsedBlock(MdBlock.TableBlock(headers = headers, alignments = sep, rows = rows), idx)
}

private fun parseBlockquoteBlocks(lines: List<String>, startIdx: Int): ParsedBlocks? {
    if (!lines[startIdx].trim().startsWith(">")) return null
    val rawLines = mutableListOf<String>()
    var idx = startIdx
    while (idx < lines.size) {
        val qt = lines[idx].trimStart()
        if (!qt.startsWith(">")) break
        rawLines.add(qt.removePrefix(">").removePrefix(" "))
        idx++
    }
    val first = rawLines.firstOrNull()?.trim().orEmpty()
    val calloutMatch = CALLOUT_HEADER_REGEX.matchEntire(first)
    if (calloutMatch != null) {
        val kind = runCatching { CalloutKind.valueOf(calloutMatch.groupValues[1].uppercase()) }
            .getOrDefault(CalloutKind.NOTE)
        val body = rawLines.drop(1).joinToString("\n").trimEnd()
        return ParsedBlocks(listOf(MdBlock.CalloutBlock(kind, body)), idx)
    }
    val out = mutableListOf<MdBlock>()
    val quoteBuf = StringBuilder()
    fun flushQuote() {
        val s = quoteBuf.toString().trimEnd()
        if (s.isNotEmpty()) out.add(MdBlock.BlockquoteBlock(s))
        quoteBuf.clear()
    }
    for (qLine in rawLines) {
        val split = splitLineWithInlineImages(qLine) { MdBlock.BlockquoteBlock(it) }
        if (split != null) {
            flushQuote()
            out.addAll(split)
        } else {
            if (quoteBuf.isNotEmpty()) quoteBuf.append('\n')
            quoteBuf.append(qLine)
        }
    }
    flushQuote()
    if (out.isEmpty()) out.add(MdBlock.BlockquoteBlock(""))
    return ParsedBlocks(out, idx)
}

private fun parseTaskListBlock(lines: List<String>, startIdx: Int): ParsedBlock? {
    if (TASK_ITEM_REGEX.matchEntire(lines[startIdx]) == null) return null
    val items = mutableListOf<TaskListItem>()
    var idx = startIdx
    while (idx < lines.size) {
        val m = TASK_ITEM_REGEX.matchEntire(lines[idx]) ?: break
        items.add(
            TaskListItem(
                checked = m.groupValues[2].equals("x", ignoreCase = true),
                text = m.groupValues[3],
                indentLevel = (m.groupValues[1].length / 2).coerceAtMost(4),
            ),
        )
        idx++
    }
    return ParsedBlock(MdBlock.TaskListBlock(items), idx)
}

private fun tryParseStructuredBlocks(lines: List<String>, idx: Int): ParsedBlocks? {
    val trimmed = lines[idx].trim()
    val single = parseFencedCodeBlock(lines, idx)
        ?: parseMathBlock(lines, idx)
        ?: parsePipeTableBlock(lines, idx)
        ?: parseStandaloneImage(trimmed)?.let { ParsedBlock(it, idx + 1) }
        ?: (if (trimmed.isNotEmpty() && HR_REGEX.matches(trimmed)) ParsedBlock(MdBlock.HorizontalRule, idx + 1) else null)
        ?: parseTaskListBlock(lines, idx)
    if (single != null) return ParsedBlocks(listOf(single.block), single.nextIdx)
    return parseBlockquoteBlocks(lines, idx)
}

internal fun parseMarkdownBlocks(raw: String): List<MdBlock> {
    val blocks = mutableListOf<MdBlock>()
    val lines = raw.lines()
    val textBuf = StringBuilder()

    fun flushText() {
        val s = textBuf.toString().trimEnd()
        if (s.isNotEmpty()) blocks.add(MdBlock.TextBlock(s))
        textBuf.clear()
    }

    var idx = 0
    while (idx < lines.size) {
        val parsed = tryParseStructuredBlocks(lines, idx)
        if (parsed != null) {
            flushText()
            blocks.addAll(parsed.blocks)
            idx = parsed.nextIdx
            continue
        }
        val inlineSplit = splitLineWithInlineImages(lines[idx]) { MdBlock.TextBlock(it) }
        if (inlineSplit != null) {
            flushText()
            blocks.addAll(inlineSplit)
        } else {
            if (textBuf.isNotEmpty()) textBuf.append('\n')
            textBuf.append(lines[idx])
        }
        idx++
    }

    flushText()
    return blocks
}
