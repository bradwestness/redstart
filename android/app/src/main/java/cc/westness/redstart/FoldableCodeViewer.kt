package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.UnfoldLess
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

internal const val MAX_INITIAL_FILE_VIEWER_ROWS = 300

@Composable
internal fun FoldChevronCell(
    hasFold: Boolean,
    isCollapsed: Boolean,
    tint: Color,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!hasFold) {
        Spacer(modifier = modifier.width(20.dp))
        return
    }
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .size(width = 20.dp, height = 18.dp)
            .clickable(onClick = onToggle),
    ) {
        Icon(
            imageVector = if (isCollapsed) {
                Icons.AutoMirrored.Filled.KeyboardArrowRight
            } else {
                Icons.Default.KeyboardArrowDown
            },
            contentDescription = if (isCollapsed) "Expand folded block" else "Fold block",
            tint = tint,
            modifier = Modifier.size(14.dp),
        )
    }
}

@Composable
internal fun FoldSummaryPill(
    hiddenCount: Int,
    kind: Int,
    accentColor: Color,
    onExpand: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val summaryLabel = remember(hiddenCount, kind) { foldSummaryLabel(hiddenCount, kind) }
    Surface(
        shape = RoundedCornerShape(4.dp),
        color = accentColor.copy(alpha = 0.14f),
        border = BorderStroke(1.dp, accentColor.copy(alpha = 0.35f)),
        modifier = modifier
            .padding(start = 6.dp)
            .clickable(onClick = onExpand),
    ) {
        Text(
            text = summaryLabel,
            fontFamily = FontFamily.Monospace,
            fontSize = 10.sp,
            lineHeight = 14.sp,
            color = accentColor,
            softWrap = false,
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
        )
    }
}

private fun resolveFoldableHeaderLabel(
    language: String,
    highlight: SemanticHighlightUi?,
): String {
    val clean = language.trim()
    if (clean.isNotEmpty()) return clean
    return highlight?.language
        ?.takeIf { it.isNotBlank() && it != "Plain Text" && it != "Code" }
        ?.lowercase()
        ?: "code"
}

@Composable
private fun FoldableCodeTruncationFooter(
    remaining: Int,
    accentColor: Color,
    gutterColor: Color,
    onExpandStep: (Int) -> Unit,
    onShowAll: () -> Unit,
) {
    val step = remaining.coerceAtMost(MAX_INITIAL_FILE_VIEWER_ROWS)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(
            text = if (remaining <= MAX_INITIAL_FILE_VIEWER_ROWS) {
                "Show remaining $remaining lines…"
            } else {
                "Show next $step lines ($remaining remaining)…"
            },
            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
            color = accentColor,
            modifier = Modifier.clickable { onExpandStep(step) },
        )
        if (remaining > MAX_INITIAL_FILE_VIEWER_ROWS) {
            Text(
                text = "Show all",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = gutterColor,
                modifier = Modifier.clickable(onClick = onShowAll),
            )
        }
    }
}

@Composable
internal fun FoldableCodeCard(
    language: String,
    code: String,
    highlight: SemanticHighlightUi?,
    modifier: Modifier = Modifier,
) {
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val bgBase = if (isDark) Color(0xFF09101D) else Color(0xFFF6F8FA)
    val headerBg = if (isDark) Color(0xFF141C2C) else Color(0xFFEAEEF2)
    val borderColor = MaterialTheme.colorScheme.outlineVariant
    val gutterColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.65f)
    val accentColor = MaterialTheme.colorScheme.primary

    val lines = remember(code) { code.split('\n').map { it.removeSuffix("\r") } }
    val folds = remember(lines.size, highlight) {
        normalizeFoldRanges(highlight?.folds.orEmpty(), lines.size)
    }
    val foldByStart = remember(folds) { folds.associateBy { it.start } }
    val hasCommentOrImportFolds = remember(folds) {
        folds.any { it.kind == SemanticFoldKind.COMMENT || it.kind == SemanticFoldKind.IMPORTS }
    }
    var collapsedStarts by remember(code, highlight) { mutableStateOf(emptySet<Int>()) }
    var visibleLimit by remember(code) { mutableIntStateOf(MAX_INITIAL_FILE_VIEWER_ROWS) }

    val visibleIndices = remember(lines.size, foldByStart, collapsedStarts) {
        computeVisibleFoldIndices(lines.size, foldByStart, collapsedStarts)
    }
    val displayedIndices = if (visibleIndices.size <= visibleLimit) {
        visibleIndices
    } else {
        visibleIndices.take(visibleLimit)
    }
    val remaining = (visibleIndices.size - displayedIndices.size).coerceAtLeast(0)
    val headerLabel = remember(language, highlight) { resolveFoldableHeaderLabel(language, highlight) }

    Surface(
        color = bgBase,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, borderColor),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            FoldableCodeHeaderRow(
                headerLabel = headerLabel,
                lineCount = lines.size,
                code = code,
                hasFolds = folds.isNotEmpty(),
                hasCommentOrImportFolds = hasCommentOrImportFolds,
                headerBg = headerBg,
                onFoldComments = {
                    collapsedStarts = collapsedStarts + foldCommentAndImportStarts(folds)
                },
                onFoldAll = { collapsedStarts = foldTopLevelStarts(folds) },
                onUnfoldAll = { collapsedStarts = emptySet() },
            )
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(vertical = 6.dp),
            ) {
                for (lineIdx in displayedIndices) {
                    val line = lines[lineIdx]
                    val spans = highlight?.lines?.getOrNull(lineIdx)
                    val fold = foldByStart[lineIdx]
                    val isCollapsed = fold != null && lineIdx in collapsedStarts
                    val toggle = {
                        collapsedStarts = if (isCollapsed) {
                            collapsedStarts - lineIdx
                        } else {
                            collapsedStarts + lineIdx
                        }
                    }
                    FoldableCodeLineRow(
                        lineNumber = lineIdx + 1,
                        lineText = line,
                        spans = spans,
                        isDark = isDark,
                        hasAnyFolds = folds.isNotEmpty(),
                        fold = fold,
                        isCollapsed = isCollapsed,
                        gutterColor = gutterColor,
                        accentColor = accentColor,
                        onToggleFold = toggle,
                    )
                }
            }
            if (remaining > 0) {
                FoldableCodeTruncationFooter(
                    remaining = remaining,
                    accentColor = accentColor,
                    gutterColor = gutterColor,
                    onExpandStep = { step -> visibleLimit += step },
                    onShowAll = { visibleLimit = visibleIndices.size },
                )
            }
        }
    }
}

@Composable
private fun FoldableCodeHeaderRow(
    headerLabel: String,
    lineCount: Int,
    code: String,
    hasFolds: Boolean,
    hasCommentOrImportFolds: Boolean,
    headerBg: Color,
    onFoldComments: () -> Unit,
    onFoldAll: () -> Unit,
    onUnfoldAll: () -> Unit,
) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(headerBg)
            .padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = headerLabel,
                style = MaterialTheme.typography.labelSmall.copy(
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = "$lineCount ${if (lineCount == 1) "line" else "lines"}",
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
            )
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (hasFolds) {
                if (hasCommentOrImportFolds) {
                    IconButton(onClick = onFoldComments, modifier = Modifier.size(28.dp)) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.List,
                            contentDescription = "Fold comments and imports",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(15.dp),
                        )
                    }
                }
                IconButton(onClick = onFoldAll, modifier = Modifier.size(28.dp)) {
                    Icon(
                        imageVector = Icons.Default.UnfoldLess,
                        contentDescription = "Fold all",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(15.dp),
                    )
                }
                IconButton(onClick = onUnfoldAll, modifier = Modifier.size(28.dp)) {
                    Icon(
                        imageVector = Icons.Default.UnfoldMore,
                        contentDescription = "Unfold all",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(15.dp),
                    )
                }
            }
            IconButton(
                onClick = {
                    val cm = context.getSystemService(android.content.Context.CLIPBOARD_SERVICE)
                        as? android.content.ClipboardManager
                    cm?.setPrimaryClip(android.content.ClipData.newPlainText("code", code))
                    copied = true
                },
                modifier = Modifier.size(28.dp),
            ) {
                Icon(
                    imageVector = if (copied) Icons.Default.Check else Icons.Default.ContentCopy,
                    contentDescription = "Copy code",
                    tint = if (copied) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(15.dp),
                )
            }
        }
    }
}

@Composable
private fun FoldableCodeLineRow(
    lineNumber: Int,
    lineText: String,
    spans: List<SemanticSpan>?,
    isDark: Boolean,
    hasAnyFolds: Boolean,
    fold: FoldRangeUi?,
    isCollapsed: Boolean,
    gutterColor: Color,
    accentColor: Color,
    onToggleFold: () -> Unit,
) {
    val annotated = remember(lineText, spans, isDark) {
        applySemanticHighlightLine(lineText.ifEmpty { " " }, spans, isDark = isDark)
    }
    val rowBg = if (isCollapsed) accentColor.copy(alpha = 0.06f) else Color.Transparent
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .background(rowBg)
            .padding(horizontal = 6.dp, vertical = 1.dp),
    ) {
        Text(
            text = lineNumber.toString(),
            fontFamily = FontFamily.Monospace,
            fontSize = 11.sp,
            lineHeight = 17.sp,
            color = gutterColor,
            textAlign = TextAlign.End,
            softWrap = false,
            modifier = Modifier.width(36.dp).padding(end = 6.dp),
        )
        if (hasAnyFolds) {
            FoldChevronCell(
                hasFold = fold != null,
                isCollapsed = isCollapsed,
                tint = gutterColor,
                onToggle = onToggleFold,
            )
        }
        Text(
            text = annotated,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            lineHeight = 17.sp,
            softWrap = false,
            modifier = Modifier.padding(start = 4.dp, end = 8.dp),
        )
        if (fold != null && isCollapsed) {
            FoldSummaryPill(
                hiddenCount = fold.end - fold.start,
                kind = fold.kind,
                accentColor = accentColor,
                onExpand = onToggleFold,
            )
        }
    }
}
