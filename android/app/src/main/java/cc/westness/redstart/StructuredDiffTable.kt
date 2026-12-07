package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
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
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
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

private data class StructuredDiffTheme(
    val palette: SyntaxPalette,
    val bgBase: Color,
    val addBg: Color,
    val delBg: Color,
    val addIntraBg: Color,
    val delIntraBg: Color,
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
            addIntraBg = if (isDark) Color(0x6B2EA043) else Color(0x613FB950),
            delIntraBg = if (isDark) Color(0x6BF85149) else Color(0x66FF8182),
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
    intraline: List<IntralineRange>,
    shift: Int,
    palette: SyntaxPalette,
    intralineBg: Color?,
): AnnotatedString {
    if (text.isEmpty() || (spans.isEmpty() && intraline.isEmpty())) {
        return AnnotatedString(text.ifEmpty { " " })
    }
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
        if (intralineBg != null) {
            val bgStyle = SpanStyle(background = intralineBg)
            for (range in intraline) {
                val start = (range.start - shift).coerceIn(0, text.length)
                val end = (range.start - shift + range.length).coerceIn(start, text.length)
                if (end > start) addStyle(bgStyle, start, end)
            }
        }
    }
}

@Composable
internal fun StructuredDiffTable(
    patch: String,
    highlight: SemanticHighlightUi?,
    expandTarget: DiffExpandTarget? = null,
    onLoadContext: DiffContextLoader? = null,
    modifier: Modifier = Modifier,
) {
    val rows = remember(patch, highlight) { parseStructuredDiffRows(patch, highlight) }
    val theme = rememberStructuredDiffTheme()
    val scope = rememberCoroutineScope()
    val activeTarget = expandTarget?.takeIf { !it.disabled && onLoadContext != null }
    var visibleLimit by remember(patch) { mutableIntStateOf(MAX_INITIAL_STRUCTURED_DIFF_ROWS) }
    val expandCtrl = remember(patch, activeTarget, onLoadContext) {
        DiffExpandController(
            initialGaps = if (activeTarget != null) buildInitialHunkGaps(rows, activeTarget.useOldSide) else emptyMap(),
            initialBottom = if (activeTarget != null && !activeTarget.disableBottomExpand) {
                buildInitialBottomExpand(rows, activeTarget.useOldSide)
            } else {
                null
            },
            target = activeTarget,
            loader = onLoadContext,
            scope = scope,
        )
    }
    DisposableEffect(expandCtrl) {
        onDispose { expandCtrl.cancelAll() }
    }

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
            StructuredDiffRowsContent(
                visibleRows = visibleRows,
                gapStates = expandCtrl.gapStates,
                loadingKeys = expandCtrl.loadingKeys,
                theme = theme,
                onExpandGap = expandCtrl::expandGap,
            )
            val footer = expandCtrl.bottomState
            if (remaining == 0 && footer != null) {
                BottomExpandRowsSection(
                    footer = footer,
                    isLoading = "bottom" in expandCtrl.loadingKeys,
                    theme = theme,
                    onExpandDown = expandCtrl::expandBottom,
                )
            }
        }
        if (remaining > 0) {
            DiffTruncationExpandFooter(
                remaining = remaining,
                totalRows = rows.size,
                theme = theme,
                onExpandNext = { visibleLimit += remaining.coerceAtMost(MAX_INITIAL_STRUCTURED_DIFF_ROWS) },
                onShowAll = { visibleLimit = rows.size },
            )
        }
    }
}

@Composable
private fun StructuredDiffRowsContent(
    visibleRows: List<StructuredDiffRow>,
    gapStates: Map<Int, HunkGapState>,
    loadingKeys: Set<String>,
    theme: StructuredDiffTheme,
    onExpandGap: (Int, DiffExpandDirection) -> Unit,
) {
    visibleRows.forEachIndexed { idx, row ->
        val gap = gapStates[idx]
        if (row.kind == StructuredDiffRowKind.HUNK && gap != null) {
            gap.aboveRows.forEach { StructuredDiffRowItem(row = it, theme = theme) }
            if (!gap.isFullyExpanded) {
                HunkSeparatorRowItem(
                    label = row.code,
                    gap = gap,
                    isLoading = "gap:$idx" in loadingKeys,
                    theme = theme,
                    onExpand = { dir -> onExpandGap(idx, dir) },
                )
            }
            gap.belowRows.forEach { StructuredDiffRowItem(row = it, theme = theme) }
        } else {
            StructuredDiffRowItem(row = row, theme = theme)
        }
    }
}

@Composable
private fun BottomExpandRowsSection(
    footer: BottomExpandState,
    isLoading: Boolean,
    theme: StructuredDiffTheme,
    onExpandDown: () -> Unit,
) {
    footer.rows.forEach { StructuredDiffRowItem(row = it, theme = theme) }
    if (!footer.reachedEnd) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(theme.hunkBg)
                .padding(horizontal = 6.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            DiffGutterCell(text = "…", color = theme.gutterColor)
            DiffGutterCell(text = "…", color = theme.gutterColor)
            BottomExpandPill(
                isLoading = isLoading,
                accentColor = theme.palette.diffHunk,
                onExpandDown = onExpandDown,
            )
        }
    }
}

@Composable
private fun HunkSeparatorRowItem(
    label: String,
    gap: HunkGapState,
    isLoading: Boolean,
    theme: StructuredDiffTheme,
    onExpand: (DiffExpandDirection) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(theme.hunkBg)
            .padding(horizontal = 6.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DiffGutterCell(text = "…", color = theme.gutterColor)
        DiffGutterCell(text = "…", color = theme.gutterColor)
        HunkExpandButtons(
            gap = gap,
            isLoading = isLoading,
            accentColor = theme.palette.diffHunk,
            onExpand = onExpand,
        )
        Text(
            text = label,
            fontFamily = FontFamily.Monospace,
            fontSize = 11.sp,
            lineHeight = 16.sp,
            color = theme.palette.diffHunk,
            softWrap = false,
            modifier = Modifier.padding(end = 10.dp),
        )
    }
}

@Composable
private fun DiffTruncationExpandFooter(
    remaining: Int,
    totalRows: Int,
    theme: StructuredDiffTheme,
    onExpandNext: () -> Unit,
    onShowAll: () -> Unit,
) {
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
            modifier = Modifier.clickable(onClick = onExpandNext),
        )
        if (remaining > MAX_INITIAL_STRUCTURED_DIFF_ROWS && totalRows > step) {
            Text(
                text = "Show all",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = theme.gutterColor,
                modifier = Modifier.clickable(onClick = onShowAll),
            )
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
    val intraBg = when (row.kind) {
        StructuredDiffRowKind.ADD -> theme.addIntraBg
        StructuredDiffRowKind.DEL -> theme.delIntraBg
        else -> null
    }
    val signColor = when (row.kind) {
        StructuredDiffRowKind.ADD -> theme.palette.diffAdd
        StructuredDiffRowKind.DEL -> theme.palette.diffDel
        StructuredDiffRowKind.HUNK -> theme.palette.diffHunk
        else -> theme.gutterColor
    }
    val isHunk = row.kind == StructuredDiffRowKind.HUNK
    val codeText = remember(row, theme.palette, intraBg) {
        if (isHunk || row.kind == StructuredDiffRowKind.META) {
            AnnotatedString(row.code)
        } else {
            buildHighlightedCode(row.code, row.spans, row.intraline, row.spanShift, theme.palette, intraBg)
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

@Composable
internal fun SingleDiffPreviewCard(
    preview: FilePreviewUi,
    onLoadDiffContext: DiffContextLoader?,
) {
    val singleSections = remember(preview.content, preview.highlight) {
        splitUnifiedDiffByFile(preview.content, preview.highlight)
    }
    if (singleSections.isNotEmpty()) {
        val first = singleSections.first()
        Surface(
            shape = MaterialTheme.shapes.medium,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            StructuredDiffTable(
                patch = first.patch,
                highlight = first.highlight,
                expandTarget = resolveSingleDiffExpandTarget(preview.path, first, isTruncated = preview.truncated),
                onLoadContext = onLoadDiffContext,
            )
        }
    } else {
        CodeBlockCard(
            language = "diff",
            code = preview.content.ifBlank { "(empty)" },
            syntaxHint = preview.path,
            precomputedHighlight = preview.highlight,
            isDiff = true,
        )
    }
}
