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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private data class StructuredDiffTheme(
    val isDark: Boolean,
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
            isDark = isDark,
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

@Composable
internal fun StructuredDiffTable(
    patch: String,
    highlight: SemanticHighlightUi?,
    expandTarget: DiffExpandTarget? = null,
    onLoadContext: DiffContextLoader? = null,
    modifier: Modifier = Modifier,
) {
    val rows = remember(patch, highlight) { parseStructuredDiffRows(patch, highlight) }
    val folds = remember(rows.size, highlight) {
        normalizeFoldRanges(highlight?.folds.orEmpty(), rows.size)
    }
    val foldByStart = remember(folds) { folds.associateBy { it.start } }
    val theme = rememberStructuredDiffTheme()
    val scope = rememberCoroutineScope()
    val activeTarget = expandTarget?.takeIf { !it.disabled && onLoadContext != null }
    var visibleLimit by remember(patch) { mutableIntStateOf(MAX_INITIAL_STRUCTURED_DIFF_ROWS) }
    var collapsedStarts by remember(patch, highlight) { mutableStateOf(emptySet<Int>()) }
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

    val effectiveCollapsed = remember(collapsedStarts, expandCtrl.gapStates) {
        activeCollapsedStarts(collapsedStarts, expandCtrl.gapStates)
    }
    val visibleIndices = remember(rows.size, foldByStart, effectiveCollapsed) {
        computeVisibleFoldIndices(rows.size, foldByStart, effectiveCollapsed)
    }
    val displayedIndices = if (visibleIndices.size <= visibleLimit) {
        visibleIndices
    } else {
        visibleIndices.take(visibleLimit)
    }
    val remaining = (visibleIndices.size - displayedIndices.size).coerceAtLeast(0)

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
                rows = rows,
                visibleIndices = displayedIndices,
                foldByStart = foldByStart,
                collapsedStarts = effectiveCollapsed,
                gapStates = expandCtrl.gapStates,
                loadingKeys = expandCtrl.loadingKeys,
                theme = theme,
                onExpandGap = expandCtrl::expandGap,
                onToggleFold = { idx ->
                    collapsedStarts = if (idx in effectiveCollapsed) {
                        effectiveCollapsed - idx
                    } else {
                        effectiveCollapsed + idx
                    }
                },
            )
            val footer = expandCtrl.bottomState
            if (remaining == 0 && footer != null) {
                BottomExpandRowsSection(
                    footer = footer,
                    isLoading = "bottom" in expandCtrl.loadingKeys,
                    hasAnyFolds = folds.isNotEmpty(),
                    theme = theme,
                    onExpandDown = expandCtrl::expandBottom,
                )
            }
        }
        if (remaining > 0) {
            DiffTruncationExpandFooter(
                remaining = remaining,
                totalRows = visibleIndices.size,
                theme = theme,
                onExpandNext = { visibleLimit += remaining.coerceAtMost(MAX_INITIAL_STRUCTURED_DIFF_ROWS) },
                onShowAll = { visibleLimit = visibleIndices.size },
            )
        }
    }
}

@Composable
private fun StructuredDiffRowsContent(
    rows: List<StructuredDiffRow>,
    visibleIndices: List<Int>,
    foldByStart: Map<Int, FoldRangeUi>,
    collapsedStarts: Set<Int>,
    gapStates: Map<Int, HunkGapState>,
    loadingKeys: Set<String>,
    theme: StructuredDiffTheme,
    onExpandGap: (Int, DiffExpandDirection) -> Unit,
    onToggleFold: (Int) -> Unit,
) {
    val hasAnyFolds = foldByStart.isNotEmpty()
    for (idx in visibleIndices) {
        val row = rows[idx]
        val fold = foldByStart[idx]
        val isCollapsed = fold != null && idx in collapsedStarts
        val gap = gapStates[idx]
        if (row.kind == StructuredDiffRowKind.HUNK && gap != null) {
            gap.aboveRows.forEach {
                StructuredDiffRowItem(row = it, theme = theme, hasAnyFolds = hasAnyFolds)
            }
            if (!gap.isFullyExpanded) {
                HunkSeparatorRowItem(
                    label = row.code,
                    gap = gap,
                    isLoading = "gap:$idx" in loadingKeys,
                    hasAnyFolds = hasAnyFolds,
                    fold = fold,
                    isCollapsed = isCollapsed,
                    theme = theme,
                    onExpand = { dir -> onExpandGap(idx, dir) },
                    onToggleFold = { onToggleFold(idx) },
                )
            }
            gap.belowRows.forEach {
                StructuredDiffRowItem(row = it, theme = theme, hasAnyFolds = hasAnyFolds)
            }
        } else {
            StructuredDiffRowItem(
                row = row,
                theme = theme,
                hasAnyFolds = hasAnyFolds,
                fold = fold,
                isCollapsed = isCollapsed,
                onToggleFold = { onToggleFold(idx) },
            )
        }
    }
}

@Composable
private fun BottomExpandRowsSection(
    footer: BottomExpandState,
    isLoading: Boolean,
    hasAnyFolds: Boolean,
    theme: StructuredDiffTheme,
    onExpandDown: () -> Unit,
) {
    footer.rows.forEach {
        StructuredDiffRowItem(row = it, theme = theme, hasAnyFolds = hasAnyFolds)
    }
    if (!footer.reachedEnd) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(theme.hunkBg)
                .padding(horizontal = 6.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (hasAnyFolds) {
                FoldChevronCell(hasFold = false, isCollapsed = false, tint = theme.gutterColor, onToggle = {})
            }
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
    hasAnyFolds: Boolean,
    fold: FoldRangeUi?,
    isCollapsed: Boolean,
    theme: StructuredDiffTheme,
    onExpand: (DiffExpandDirection) -> Unit,
    onToggleFold: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(theme.hunkBg)
            .padding(horizontal = 6.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (hasAnyFolds) {
            FoldChevronCell(
                hasFold = fold != null,
                isCollapsed = isCollapsed,
                tint = theme.palette.diffHunk,
                onToggle = onToggleFold,
            )
        }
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
        if (fold != null && isCollapsed) {
            FoldSummaryPill(
                hiddenCount = fold.end - fold.start,
                kind = fold.kind,
                accentColor = theme.palette.diffHunk,
                onExpand = onToggleFold,
            )
        }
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

private data class DiffRowVisuals(
    val rowBg: Color,
    val intraBg: Color?,
    val signColor: Color,
    val textColor: Color,
)

private fun resolveDiffRowVisuals(
    kind: StructuredDiffRowKind,
    theme: StructuredDiffTheme,
): DiffRowVisuals = when (kind) {
    StructuredDiffRowKind.ADD -> DiffRowVisuals(theme.addBg, theme.addIntraBg, theme.palette.diffAdd, theme.palette.defaultText)
    StructuredDiffRowKind.DEL -> DiffRowVisuals(theme.delBg, theme.delIntraBg, theme.palette.diffDel, theme.palette.defaultText)
    StructuredDiffRowKind.HUNK -> DiffRowVisuals(theme.hunkBg, null, theme.palette.diffHunk, theme.palette.diffHunk)
    StructuredDiffRowKind.META -> DiffRowVisuals(Color.Transparent, null, theme.gutterColor, theme.gutterColor)
    StructuredDiffRowKind.CONTEXT -> DiffRowVisuals(Color.Transparent, null, theme.gutterColor, theme.palette.defaultText)
}

@Composable
private fun StructuredDiffRowItem(
    row: StructuredDiffRow,
    theme: StructuredDiffTheme,
    hasAnyFolds: Boolean = false,
    fold: FoldRangeUi? = null,
    isCollapsed: Boolean = false,
    onToggleFold: () -> Unit = {},
) {
    val visuals = resolveDiffRowVisuals(row.kind, theme)
    val isHunk = row.kind == StructuredDiffRowKind.HUNK
    val codeText = remember(row, theme.isDark, visuals.intraBg) {
        if (isHunk || row.kind == StructuredDiffRowKind.META) {
            AnnotatedString(row.code)
        } else {
            applySemanticHighlightLine(
                line = row.code.ifEmpty { " " },
                spans = row.spans,
                isDark = theme.isDark,
                shiftUtf16 = row.spanShift,
                intraline = row.intraline,
                intralineBg = visuals.intraBg,
            )
        }
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .background(visuals.rowBg)
            .padding(horizontal = 6.dp, vertical = if (isHunk) 3.dp else 1.dp),
    ) {
        if (hasAnyFolds) {
            FoldChevronCell(
                hasFold = fold != null,
                isCollapsed = isCollapsed,
                tint = if (isHunk) theme.palette.diffHunk else theme.gutterColor,
                onToggle = onToggleFold,
            )
        }
        DiffGutterCell(text = if (isHunk) "…" else (row.oldLine?.toString() ?: ""), color = theme.gutterColor)
        DiffGutterCell(text = if (isHunk) "…" else (row.newLine?.toString() ?: ""), color = theme.gutterColor)
        Text(
            text = row.sign,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            color = visuals.signColor,
            softWrap = false,
            modifier = Modifier.width(14.dp),
        )
        Text(
            text = codeText,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            color = visuals.textColor,
            softWrap = false,
            modifier = Modifier.padding(end = 10.dp),
        )
        if (fold != null && isCollapsed) {
            FoldSummaryPill(
                hiddenCount = fold.end - fold.start,
                kind = fold.kind,
                accentColor = theme.palette.diffHunk,
                onExpand = onToggleFold,
            )
        }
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
