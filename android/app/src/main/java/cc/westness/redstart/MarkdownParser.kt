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

private val STANDALONE_IMAGE_REGEX = Regex("""^!\[([^]]*)]\(([^)\s]+)(?:\s+"[^"]*")?\)$""")
private val LINKED_IMAGE_REGEX = Regex("""^\[!\[([^]]*)]\(([^)\s]+)(?:\s+"[^"]*")?\)]\([^)]+\)$""")
private val HR_REGEX = Regex("""^(?:[-*_]\s*){3,}$""")
private val TASK_ITEM_REGEX = Regex("""^(\s*)[-*+]\s+\[([ xX])]\s+(.*)$""")
private val TABLE_SEP_CELL_REGEX = Regex("""^:?-{3,}:?$""")
private val CALLOUT_HEADER_REGEX = Regex("""^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)]\s*$""", RegexOption.IGNORE_CASE)

private data class ParsedBlock(val block: MdBlock, val nextIdx: Int)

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

private fun parseStandaloneImage(trimmed: String): MdBlock.ImageBlock? {
    STANDALONE_IMAGE_REGEX.matchEntire(trimmed)?.let { m ->
        return MdBlock.ImageBlock(alt = m.groupValues[1], url = m.groupValues[2])
    }
    LINKED_IMAGE_REGEX.matchEntire(trimmed)?.let { m ->
        return MdBlock.ImageBlock(alt = m.groupValues[1], url = m.groupValues[2])
    }
    return null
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

private fun parseBlockquoteBlock(lines: List<String>, startIdx: Int): ParsedBlock? {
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
        return ParsedBlock(MdBlock.CalloutBlock(kind, body), idx)
    }
    return ParsedBlock(MdBlock.BlockquoteBlock(rawLines.joinToString("\n").trimEnd()), idx)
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

private fun tryParseStructuredBlock(lines: List<String>, idx: Int): ParsedBlock? {
    val trimmed = lines[idx].trim()
    return parseFencedCodeBlock(lines, idx)
        ?: parseMathBlock(lines, idx)
        ?: parsePipeTableBlock(lines, idx)
        ?: parseStandaloneImage(trimmed)?.let { ParsedBlock(it, idx + 1) }
        ?: (if (trimmed.isNotEmpty() && HR_REGEX.matches(trimmed)) ParsedBlock(MdBlock.HorizontalRule, idx + 1) else null)
        ?: parseBlockquoteBlock(lines, idx)
        ?: parseTaskListBlock(lines, idx)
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
        val parsed = tryParseStructuredBlock(lines, idx)
        if (parsed != null) {
            flushText()
            blocks.add(parsed.block)
            idx = parsed.nextIdx
        } else {
            if (textBuf.isNotEmpty()) textBuf.append('\n')
            textBuf.append(lines[idx])
            idx++
        }
    }

    flushText()
    return blocks
}
