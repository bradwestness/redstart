package cc.westness.redstart

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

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
    val tracker = DiffHunkTracker()
    fun flush() {
        val p = currentPath ?: return
        val sectionHl = highlight?.let { SemanticHighlightUi(it.language, currentSpans.toList()) }
        sections.add(
            DiffFileSection(
                path = p,
                patch = currentLines.joinToString("\n"),
                highlight = sectionHl,
                inferredStatus = currentStatus,
                oldPath = currentOldPath,
            ),
        )
        currentLines.clear()
        currentSpans.clear()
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
    }
    flush()
    return sections
}

private val HUNK_START_REGEX = Regex("""^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$""")

private data class HunkCursor(
    var oldLine: Int = 0,
    var newLine: Int = 0,
    var hasHunk: Boolean = false,
)

private fun parseHunkLabel(line: String, cursor: HunkCursor): String {
    val m = HUNK_START_REGEX.matchEntire(line) ?: return line
    cursor.oldLine = m.groupValues[1].toIntOrNull() ?: 0
    cursor.newLine = m.groupValues[2].toIntOrNull() ?: 0
    cursor.hasHunk = true
    val ctx = m.groupValues[3].trim()
    return if (ctx.isNotEmpty()) {
        "Lines ${cursor.oldLine} to ${cursor.newLine} · $ctx"
    } else {
        "Lines ${cursor.oldLine} to ${cursor.newLine}"
    }
}

private fun parseSingleDiffRow(
    line: String,
    role: DiffLineRole,
    rawSpans: List<SemanticSpan>,
    cursor: HunkCursor,
): StructuredDiffRow = when {
    role == DiffLineRole.HUNK -> StructuredDiffRow(
        kind = StructuredDiffRowKind.HUNK,
        oldLine = null,
        newLine = null,
        sign = "",
        code = parseHunkLabel(line, cursor),
        spans = emptyList(),
        spanShift = 0,
    )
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
    )
    role == DiffLineRole.DEL -> StructuredDiffRow(
        kind = StructuredDiffRowKind.DEL,
        oldLine = if (cursor.hasHunk) cursor.oldLine++ else null,
        newLine = null,
        sign = "-",
        code = line.drop(1),
        spans = rawSpans,
        spanShift = 1,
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
        parseSingleDiffRow(line, role, highlight?.lines?.getOrNull(idx).orEmpty(), cursor)
    }
}

private data class StructuredDiffTheme(
    val palette: SyntaxPalette,
    val bgBase: Color,
    val addBg: Color,
    val delBg: Color,
    val hunkBg: Color,
    val gutterColor: Color,
)

@Composable
private fun rememberStructuredDiffTheme(): StructuredDiffTheme {
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val gutterColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f)
    return remember(isDark, gutterColor) {
        StructuredDiffTheme(
            palette = if (isDark) SyntaxPalette.Dark else SyntaxPalette.Light,
            bgBase = if (isDark) Color(0xFF09101D) else Color(0xFFFFFFFF),
            addBg = if (isDark) Color(0x2622C55E) else Color(0xFFE6FFEC),
            delBg = if (isDark) Color(0x26EF4444) else Color(0xFFFFEBE9),
            hunkBg = if (isDark) Color(0x243B82F6) else Color(0xFFDDF4FF),
            gutterColor = gutterColor,
        )
    }
}

private fun spanStyleForKind(kind: Int, palette: SyntaxPalette): SpanStyle? = when (kind) {
    SemanticTokenKind.KEYWORD -> SpanStyle(color = palette.keyword, fontWeight = FontWeight.Medium)
    SemanticTokenKind.TYPE -> SpanStyle(color = palette.typeName)
    SemanticTokenKind.STRING -> SpanStyle(color = palette.string)
    SemanticTokenKind.COMMENT -> SpanStyle(color = palette.comment, fontStyle = FontStyle.Italic)
    SemanticTokenKind.NUMBER -> SpanStyle(color = palette.number)
    SemanticTokenKind.ANNOTATION -> SpanStyle(color = palette.annotation)
    SemanticTokenKind.PROPERTY -> SpanStyle(color = palette.property)
    SemanticTokenKind.FUNCTION -> SpanStyle(color = palette.function)
    SemanticTokenKind.OPERATOR -> SpanStyle(color = palette.operator)
    else -> null
}

private fun buildHighlightedCode(
    text: String,
    spans: List<SemanticSpan>,
    shift: Int,
    palette: SyntaxPalette,
): AnnotatedString {
    if (text.isEmpty() || spans.isEmpty()) return AnnotatedString(text.ifEmpty { " " })
    return buildAnnotatedString {
        append(text)
        for (span in spans) {
            val start = (span.start - shift).coerceIn(0, text.length)
            val end = (span.start - shift + span.length).coerceIn(start, text.length)
            if (end > start) {
                spanStyleForKind(span.kind, palette)?.let { style ->
                    addStyle(style, start, end)
                }
            }
        }
    }
}

@Composable
internal fun StructuredDiffTable(
    patch: String,
    highlight: SemanticHighlightUi?,
    modifier: Modifier = Modifier,
) {
    val rows = remember(patch, highlight) { parseStructuredDiffRows(patch, highlight) }
    val theme = rememberStructuredDiffTheme()
    var visibleLimit by remember(patch) { mutableIntStateOf(MAX_INITIAL_STRUCTURED_DIFF_ROWS) }

    if (rows.isEmpty()) {
        Text(
            text = "(no text changes)",
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = modifier.padding(10.dp),
        )
        return
    }

    val visibleRows = if (rows.size <= visibleLimit) rows else rows.take(visibleLimit)
    val remaining = (rows.size - visibleRows.size).coerceAtLeast(0)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(theme.bgBase)
            .padding(vertical = 4.dp),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
        ) {
            visibleRows.forEach { row ->
                StructuredDiffRowItem(row = row, theme = theme)
            }
        }
        if (remaining > 0) {
            val step = remaining.coerceAtMost(MAX_INITIAL_STRUCTURED_DIFF_ROWS)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                Text(
                    text = if (remaining <= MAX_INITIAL_STRUCTURED_DIFF_ROWS) {
                        "Show remaining $remaining lines…"
                    } else {
                        "Show next $step lines ($remaining remaining)…"
                    },
                    style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                    color = theme.palette.diffHunk,
                    modifier = Modifier.clickable { visibleLimit += step },
                )
                if (remaining > MAX_INITIAL_STRUCTURED_DIFF_ROWS) {
                    Text(
                        text = "Show all",
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = theme.gutterColor,
                        modifier = Modifier.clickable { visibleLimit = rows.size },
                    )
                }
            }
        }
    }
}

@Composable
private fun StructuredDiffRowItem(
    row: StructuredDiffRow,
    theme: StructuredDiffTheme,
) {
    val rowBg = when (row.kind) {
        StructuredDiffRowKind.ADD -> theme.addBg
        StructuredDiffRowKind.DEL -> theme.delBg
        StructuredDiffRowKind.HUNK -> theme.hunkBg
        else -> Color.Transparent
    }
    val signColor = when (row.kind) {
        StructuredDiffRowKind.ADD -> theme.palette.diffAdd
        StructuredDiffRowKind.DEL -> theme.palette.diffDel
        StructuredDiffRowKind.HUNK -> theme.palette.diffHunk
        else -> theme.gutterColor
    }
    val isHunk = row.kind == StructuredDiffRowKind.HUNK
    val codeText = remember(row, theme.palette) {
        if (isHunk || row.kind == StructuredDiffRowKind.META) {
            AnnotatedString(row.code)
        } else {
            buildHighlightedCode(row.code, row.spans, row.spanShift, theme.palette)
        }
    }
    val textColor = when (row.kind) {
        StructuredDiffRowKind.HUNK -> theme.palette.diffHunk
        StructuredDiffRowKind.META -> theme.gutterColor
        else -> theme.palette.defaultText
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(rowBg)
            .padding(horizontal = 6.dp, vertical = if (isHunk) 3.dp else 1.dp),
    ) {
        DiffGutterCell(text = if (isHunk) "…" else (row.oldLine?.toString() ?: ""), color = theme.gutterColor)
        DiffGutterCell(text = if (isHunk) "…" else (row.newLine?.toString() ?: ""), color = theme.gutterColor)
        Text(
            text = row.sign,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            color = signColor,
            softWrap = false,
            modifier = Modifier.width(14.dp),
        )
        Text(
            text = codeText,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            color = textColor,
            softWrap = false,
            modifier = Modifier.padding(end = 10.dp),
        )
    }
}

@Composable
private fun DiffGutterCell(text: String, color: Color) {
    Text(
        text = text,
        fontFamily = FontFamily.Monospace,
        fontSize = 11.sp,
        lineHeight = 16.sp,
        color = color,
        textAlign = TextAlign.End,
        softWrap = false,
        modifier = Modifier.width(34.dp).padding(end = 6.dp),
    )
}
