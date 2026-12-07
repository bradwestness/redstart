package cc.westness.redstart

internal enum class StructuredDiffRowKind {
    HUNK,
    ADD,
    DEL,
    CONTEXT,
    META,
}

internal data class StructuredDiffRow(
    val kind: StructuredDiffRowKind,
    val oldLine: Int?,
    val newLine: Int?,
    val sign: String,
    val code: String,
    val spans: List<SemanticSpan>,
    val spanShift: Int,
    val intraline: List<IntralineRange> = emptyList(),
    val hunkOldStart: Int? = null,
    val hunkOldCount: Int? = null,
    val hunkNewStart: Int? = null,
    val hunkNewCount: Int? = null,
)

internal const val MAX_INITIAL_STRUCTURED_DIFF_ROWS = 250

internal data class DiffFileSection(
    val path: String,
    val patch: String,
    val highlight: SemanticHighlightUi? = null,
    val inferredStatus: String? = null,
    val oldPath: String? = null,
)

private fun isSkippedDiffHeaderLine(line: String): Boolean =
    line.startsWith("index ") ||
        line.startsWith("mode ") ||
        line.startsWith("--- ") ||
        line.startsWith("+++ ") ||
        line.startsWith("old mode ") ||
        line.startsWith("new mode ") ||
        line.startsWith("new file mode ") ||
        line.startsWith("deleted file mode ") ||
        line.startsWith("similarity index ") ||
        line.startsWith("dissimilarity index ") ||
        line.startsWith("rename from ") ||
        line.startsWith("copy from ")

private fun extractDiffDestPathHeader(line: String): String? = when {
    line.startsWith("rename to ") -> line.removePrefix("rename to ").ifEmpty { null }
    line.startsWith("copy to ") -> line.removePrefix("copy to ").ifEmpty { null }
    else -> null
}

private fun extractDiffSourcePathHeader(line: String): String? = when {
    line.startsWith("rename from ") -> line.removePrefix("rename from ").ifEmpty { null }
    line.startsWith("copy from ") -> line.removePrefix("copy from ").ifEmpty { null }
    else -> null
}

private fun inferStatusFromDiffHeader(line: String): String? = when {
    line.startsWith("new file mode ") -> "A"
    line.startsWith("deleted file mode ") -> "D"
    line.startsWith("rename from ") || line.startsWith("rename to ") -> "R"
    line.startsWith("copy from ") || line.startsWith("copy to ") -> "C"
    else -> null
}

private fun sliceSectionHighlight(
    highlight: SemanticHighlightUi?,
    spans: List<List<SemanticSpan>>,
    intra: List<List<IntralineRange>>,
    origIndices: List<Int>,
): SemanticHighlightUi? = highlight?.let {
    val hasIntra = intra.any { r -> r.isNotEmpty() }
    val rebasedFolds = sliceAndRebaseFolds(it.folds, origIndices)
    SemanticHighlightUi(
        language = it.language,
        lines = spans.toList(),
        intraline = if (hasIntra) intra.toList() else emptyList(),
        folds = rebasedFolds,
    )
}

internal fun splitUnifiedDiffByFile(
    rawDiff: String,
    highlight: SemanticHighlightUi? = null,
): List<DiffFileSection> {
    if (rawDiff.isBlank()) return emptyList()
    val rawLines = rawDiff.split('\n').map { it.removeSuffix("\r") }
    val sections = mutableListOf<DiffFileSection>()
    var currentPath: String? = null
    var currentOldPath: String? = null
    var currentStatus: String? = null
    val currentLines = mutableListOf<String>()
    val currentSpans = mutableListOf<List<SemanticSpan>>()
    val currentIntra = mutableListOf<List<IntralineRange>>()
    val currentOrigIndices = mutableListOf<Int>()
    val tracker = DiffHunkTracker()
    fun flush() {
        val p = currentPath ?: return
        sections.add(
            DiffFileSection(
                path = p,
                patch = currentLines.joinToString("\n"),
                highlight = sliceSectionHighlight(highlight, currentSpans, currentIntra, currentOrigIndices),
                inferredStatus = currentStatus,
                oldPath = currentOldPath,
            ),
        )
        currentLines.clear()
        currentSpans.clear()
        currentIntra.clear()
        currentOrigIndices.clear()
        currentOldPath = null
        currentStatus = null
    }
    rawLines.forEachIndexed { idx, line ->
        tracker.prepareLine(rawLines, idx)
        if (isDiffFileBoundary(line)) {
            flush()
            currentPath = parseDiffFileBoundaryPath(line)
            return@forEachIndexed
        }
        if (!tracker.inHunk) {
            inferStatusFromDiffHeader(line)?.let { currentStatus = it }
            extractDiffSourcePathHeader(line)?.let { currentOldPath = it }
            val destOverride = extractDiffDestPathHeader(line)
            if (destOverride != null) {
                currentPath = destOverride
                return@forEachIndexed
            }
            if (isSkippedDiffHeaderLine(line)) return@forEachIndexed
        }
        if (line.isEmpty() && idx == rawLines.lastIndex) return@forEachIndexed
        if (currentPath == null) currentPath = "diff"
        tracker.consume(line)
        currentLines.add(line)
        currentSpans.add(highlight?.lines?.getOrNull(idx).orEmpty())
        currentIntra.add(highlight?.intraline?.getOrNull(idx).orEmpty())
        currentOrigIndices.add(idx)
    }
    flush()
    return sections
}

private val HUNK_START_REGEX = Regex("""^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$""")

private data class HunkCursor(
    var oldLine: Int = 0,
    var newLine: Int = 0,
    var hasHunk: Boolean = false,
)

private data class ParsedHunkMeta(
    val label: String,
    val oldStart: Int?,
    val oldCount: Int?,
    val newStart: Int?,
    val newCount: Int?,
)

private fun parseHunkMeta(line: String, cursor: HunkCursor): ParsedHunkMeta {
    val m = HUNK_START_REGEX.matchEntire(line)
        ?: return ParsedHunkMeta(line, null, null, null, null)
    cursor.oldLine = m.groupValues[1].toIntOrNull() ?: 0
    val oldCount = m.groupValues[2].ifEmpty { "1" }.toIntOrNull() ?: 1
    cursor.newLine = m.groupValues[3].toIntOrNull() ?: 0
    val newCount = m.groupValues[4].ifEmpty { "1" }.toIntOrNull() ?: 1
    cursor.hasHunk = true
    val ctx = m.groupValues[5].trim()
    val label = if (ctx.isNotEmpty()) {
        "Lines ${cursor.oldLine} to ${cursor.newLine} · $ctx"
    } else {
        "Lines ${cursor.oldLine} to ${cursor.newLine}"
    }
    return ParsedHunkMeta(label, cursor.oldLine, oldCount, cursor.newLine, newCount)
}

private fun parseSingleDiffRow(
    line: String,
    role: DiffLineRole,
    rawSpans: List<SemanticSpan>,
    rawIntra: List<IntralineRange>,
    cursor: HunkCursor,
): StructuredDiffRow = when {
    role == DiffLineRole.HUNK -> {
        val meta = parseHunkMeta(line, cursor)
        StructuredDiffRow(
            kind = StructuredDiffRowKind.HUNK,
            oldLine = null,
            newLine = null,
            sign = "",
            code = meta.label,
            spans = emptyList(),
            spanShift = 0,
            hunkOldStart = meta.oldStart,
            hunkOldCount = meta.oldCount,
            hunkNewStart = meta.newStart,
            hunkNewCount = meta.newCount,
        )
    }
    line.startsWith("\\ No newline") || role == DiffLineRole.FILE_HEADER -> StructuredDiffRow(
        kind = StructuredDiffRowKind.META,
        oldLine = null,
        newLine = null,
        sign = "",
        code = line,
        spans = emptyList(),
        spanShift = 0,
    )
    role == DiffLineRole.ADD -> StructuredDiffRow(
        kind = StructuredDiffRowKind.ADD,
        oldLine = null,
        newLine = if (cursor.hasHunk) cursor.newLine++ else null,
        sign = "+",
        code = line.drop(1),
        spans = rawSpans,
        spanShift = 1,
        intraline = rawIntra,
    )
    role == DiffLineRole.DEL -> StructuredDiffRow(
        kind = StructuredDiffRowKind.DEL,
        oldLine = if (cursor.hasHunk) cursor.oldLine++ else null,
        newLine = null,
        sign = "-",
        code = line.drop(1),
        spans = rawSpans,
        spanShift = 1,
        intraline = rawIntra,
    )
    else -> {
        val hasSp = line.startsWith(' ')
        val o = if (cursor.oldLine > 0) cursor.oldLine++ else null
        val n = if (cursor.newLine > 0) cursor.newLine++ else null
        StructuredDiffRow(
            kind = StructuredDiffRowKind.CONTEXT,
            oldLine = o,
            newLine = n,
            sign = " ",
            code = if (hasSp) line.drop(1) else line,
            spans = rawSpans,
            spanShift = if (hasSp) 1 else 0,
        )
    }
}

internal fun parseStructuredDiffRows(
    patch: String,
    highlight: SemanticHighlightUi? = null,
): List<StructuredDiffRow> {
    if (patch.isBlank()) return emptyList()
    val lines = patch.split('\n').map { it.removeSuffix("\r") }
    val cursor = HunkCursor()
    val tracker = DiffHunkTracker()
    return lines.mapIndexed { idx, line ->
        tracker.prepareLine(lines, idx)
        val role = if (line.startsWith("\\ No newline")) DiffLineRole.CONTEXT else tracker.consume(line)
        parseSingleDiffRow(
            line = line,
            role = role,
            rawSpans = highlight?.lines?.getOrNull(idx).orEmpty(),
            rawIntra = highlight?.intraline?.getOrNull(idx).orEmpty(),
            cursor = cursor,
        )
    }
}
