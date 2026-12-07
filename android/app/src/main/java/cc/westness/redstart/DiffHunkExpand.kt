package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

internal const val DIFF_EXPAND_STEP = 20

data class DiffContextSliceUi(
    val path: String,
    val startLine: Int,
    val endLine: Int,
    val totalLines: Int,
    val lines: List<String>,
    val highlight: SemanticHighlightUi? = null,
)

internal data class DiffExpandTarget(
    val path: String,
    val gitRef: String? = null,
    val repoRelative: Boolean = false,
    val useOldSide: Boolean = false,
    val disabled: Boolean = false,
    val disableBottomExpand: Boolean = false,
)

internal fun resolveCommitExpandTarget(
    section: DiffFileSection,
    stat: CommitFileStatUi?,
    commit: CommitDetailUi,
): DiffExpandTarget {
    val status = stat?.status ?: section.inferredStatus ?: "M"
    val isDeleted = classifyGitStatus(status) == GitChangeKind.DELETED
    val isAdded = classifyGitStatus(status) == GitChangeKind.ADDED
    return DiffExpandTarget(
        path = section.path,
        gitRef = commit.hash,
        repoRelative = true,
        useOldSide = false,
        disabled = stat?.binary == true || isAdded || isDeleted,
    )
}

internal fun resolveAllChangesExpandTarget(
    section: DiffFileSection,
    stat: CommitFileStatUi?,
    allChanges: GitAllChangesUi,
): DiffExpandTarget {
    val status = stat?.status ?: section.inferredStatus ?: "M"
    val isDeleted = classifyGitStatus(status) == GitChangeKind.DELETED
    val isAdded = classifyGitStatus(status) == GitChangeKind.ADDED
    val isBranch = allChanges.mode == "branch"
    return DiffExpandTarget(
        path = section.path,
        gitRef = if (isBranch) "HEAD" else null,
        useOldSide = false,
        disabled = stat?.binary == true || isAdded || isDeleted,
    )
}

internal fun resolveSingleDiffExpandTarget(
    previewPath: String,
    section: DiffFileSection,
    isTruncated: Boolean = false,
): DiffExpandTarget {
    val status = section.inferredStatus ?: "M"
    val isDeleted = classifyGitStatus(status) == GitChangeKind.DELETED
    val isAdded = classifyGitStatus(status) == GitChangeKind.ADDED
    val targetPath = previewPath.trim().ifEmpty { section.path }
    return DiffExpandTarget(
        path = targetPath,
        gitRef = null,
        useOldSide = false,
        disabled = isAdded || isDeleted || targetPath.isBlank() || targetPath == "diff",
        disableBottomExpand = isTruncated,
    )
}

typealias DiffContextLoader = suspend (
    path: String,
    gitRef: String?,
    startLine: Int,
    endLine: Int,
    repoRelative: Boolean,
) -> DiffContextSliceUi?

internal enum class DiffExpandDirection {
    UP,
    DOWN,
    ALL,
}

internal data class HunkGapState(
    val gapStart: Int,
    val gapEnd: Int,
    val delta: Int,
    val isFirstHunk: Boolean,
    val aboveRows: List<StructuredDiffRow> = emptyList(),
    val belowRows: List<StructuredDiffRow> = emptyList(),
) {
    val remainingCount: Int get() = (gapEnd - gapStart + 1).coerceAtLeast(0)
    val isFullyExpanded: Boolean get() = remainingCount == 0
}

internal data class BottomExpandState(
    val afterLine: Int,
    val delta: Int,
    val rows: List<StructuredDiffRow> = emptyList(),
    val reachedEnd: Boolean = false,
)

private fun effectiveHunkStart(start: Int, count: Int?): Int =
    if (count == 0) start + 1 else start

private fun computeGapForHunk(
    row: StructuredDiffRow,
    prevOldEnd: Int,
    prevNewEnd: Int,
    seenHunk: Boolean,
    useOldSide: Boolean,
): HunkGapState? {
    val hOld = row.hunkOldStart ?: return null
    val hNew = row.hunkNewStart ?: return null
    val effOldStart = effectiveHunkStart(hOld, row.hunkOldCount)
    val effNewStart = effectiveHunkStart(hNew, row.hunkNewCount)
    val targetStart = if (useOldSide) effOldStart else effNewStart
    val prevEnd = if (useOldSide) prevOldEnd else prevNewEnd
    val gapStart = if (!seenHunk) 1 else prevEnd + 1
    val gapEnd = targetStart - 1
    if (gapEnd < gapStart || gapStart < 1) return null
    return HunkGapState(
        gapStart = gapStart,
        gapEnd = gapEnd,
        delta = effOldStart - effNewStart,
        isFirstHunk = !seenHunk,
    )
}

private class BottomHunkAccumulator {
    var hasStandardHunk = false
    var lastOld = 0
    var lastNew = 0
    var oldRem = 0
    var newRem = 0

    fun recordHunk(row: StructuredDiffRow) {
        val hOld = row.hunkOldStart
        val hNew = row.hunkNewStart
        if (hOld == null || hNew == null) {
            oldRem = 0
            newRem = 0
            return
        }
        hasStandardHunk = true
        oldRem = row.hunkOldCount ?: 0
        newRem = row.hunkNewCount ?: 0
        if (row.hunkOldCount == 0) lastOld = maxOf(lastOld, hOld)
        if (row.hunkNewCount == 0) lastNew = maxOf(lastNew, hNew)
    }

    fun recordRow(row: StructuredDiffRow) {
        when (row.kind) {
            StructuredDiffRowKind.HUNK -> recordHunk(row)
            StructuredDiffRowKind.ADD -> {
                oldRem = oldRem.coerceAtLeast(0)
                if (newRem > 0) newRem--
                row.newLine?.let { lastNew = it }
            }
            StructuredDiffRowKind.DEL -> {
                if (oldRem > 0) oldRem--
                row.oldLine?.let { lastOld = it }
            }
            StructuredDiffRowKind.CONTEXT -> {
                if (oldRem > 0) oldRem--
                if (newRem > 0) newRem--
                row.oldLine?.let { lastOld = it }
                row.newLine?.let { lastNew = it }
            }
            StructuredDiffRowKind.META -> Unit
        }
    }
}

internal fun buildInitialHunkGaps(
    rows: List<StructuredDiffRow>,
    useOldSide: Boolean,
): Map<Int, HunkGapState> {
    val gaps = LinkedHashMap<Int, HunkGapState>()
    var prevOldEnd = 0
    var prevNewEnd = 0
    var seenHunk = false
    rows.forEachIndexed { idx, row ->
        if (row.kind == StructuredDiffRowKind.HUNK) {
            computeGapForHunk(row, prevOldEnd, prevNewEnd, seenHunk, useOldSide)?.let { gaps[idx] = it }
            if (row.hunkOldCount == 0) row.hunkOldStart?.let { prevOldEnd = maxOf(prevOldEnd, it) }
            if (row.hunkNewCount == 0) row.hunkNewStart?.let { prevNewEnd = maxOf(prevNewEnd, it) }
            seenHunk = true
        } else {
            row.oldLine?.let { prevOldEnd = it }
            row.newLine?.let { prevNewEnd = it }
        }
    }
    return gaps
}

internal fun buildInitialBottomExpand(
    rows: List<StructuredDiffRow>,
    useOldSide: Boolean,
): BottomExpandState? {
    val acc = BottomHunkAccumulator()
    rows.forEach(acc::recordRow)
    if (!acc.hasStandardHunk || acc.oldRem > 0 || acc.newRem > 0) return null
    val afterLine = if (useOldSide) acc.lastOld else acc.lastNew
    return if (afterLine < 0) null else BottomExpandState(afterLine = afterLine, delta = acc.lastOld - acc.lastNew)
}

internal class DiffExpandController(
    initialGaps: Map<Int, HunkGapState>,
    initialBottom: BottomExpandState?,
    private val target: DiffExpandTarget?,
    private val loader: DiffContextLoader?,
    private val scope: CoroutineScope,
) {
    var gapStates by mutableStateOf(initialGaps)
        private set
    var bottomState by mutableStateOf(initialBottom)
        private set
    var loadingKeys by mutableStateOf<Set<String>>(emptySet())
        private set

    private val activeJobs = HashMap<String, Job>()

    fun expandGap(idx: Int, dir: DiffExpandDirection) {
        val activeTarget = target ?: return
        val activeLoader = loader ?: return
        val gap = gapStates[idx] ?: return
        val range = computeGapFetchRange(gap, dir) ?: return
        val key = "gap:$idx"
        if (key in loadingKeys) return
        loadingKeys = loadingKeys + key
        val job = scope.launch {
            try {
                val slice = activeLoader(
                    activeTarget.path,
                    activeTarget.gitRef,
                    range.first,
                    range.last,
                    activeTarget.repoRelative,
                )
                if (slice != null) {
                    val latest = gapStates[idx] ?: gap
                    gapStates = gapStates + (idx to applyGapExpansion(latest, dir, slice, activeTarget.useOldSide))
                }
            } finally {
                loadingKeys = loadingKeys - key
                activeJobs.remove(key)
            }
        }
        if (job.isActive) activeJobs[key] = job
    }

    fun expandBottom() {
        val activeTarget = target ?: return
        val activeLoader = loader ?: return
        val footer = bottomState ?: return
        if (footer.reachedEnd) return
        val key = "bottom"
        if (key in loadingKeys) return
        loadingKeys = loadingKeys + key
        val job = scope.launch {
            try {
                val slice = activeLoader(
                    activeTarget.path,
                    activeTarget.gitRef,
                    footer.afterLine + 1,
                    footer.afterLine + DIFF_EXPAND_STEP,
                    activeTarget.repoRelative,
                )
                if (slice != null) {
                    val latest = bottomState ?: footer
                    bottomState = applyBottomExpansion(latest, slice, activeTarget.useOldSide)
                }
            } finally {
                loadingKeys = loadingKeys - key
                activeJobs.remove(key)
            }
        }
        if (job.isActive) activeJobs[key] = job
    }

    fun cancelAll() {
        val jobs = activeJobs.values.toList()
        activeJobs.clear()
        loadingKeys = emptySet()
        jobs.forEach { it.cancel() }
    }
}

internal fun computeGapFetchRange(gap: HunkGapState, dir: DiffExpandDirection): IntRange? {
    if (gap.remainingCount <= 0) return null
    return when (dir) {
        DiffExpandDirection.ALL -> gap.gapStart..minOf(gap.gapEnd, gap.gapStart + 79)
        DiffExpandDirection.DOWN -> gap.gapStart..minOf(gap.gapEnd, gap.gapStart + DIFF_EXPAND_STEP - 1)
        DiffExpandDirection.UP -> maxOf(gap.gapStart, gap.gapEnd - DIFF_EXPAND_STEP + 1)..gap.gapEnd
    }
}

internal fun sliceToContextRows(
    slice: DiffContextSliceUi,
    useOldSide: Boolean,
    delta: Int,
): List<StructuredDiffRow> = slice.lines.mapIndexed { idx, line ->
    val lineNum = slice.startLine + idx
    val oldLn = if (useOldSide) lineNum else lineNum + delta
    val newLn = if (useOldSide) lineNum - delta else lineNum
    StructuredDiffRow(
        kind = StructuredDiffRowKind.CONTEXT,
        oldLine = oldLn.takeIf { it > 0 },
        newLine = newLn.takeIf { it > 0 },
        sign = " ",
        code = line,
        spans = slice.highlight?.lines?.getOrNull(idx).orEmpty(),
        spanShift = 0,
    )
}

internal fun applyGapExpansion(
    gap: HunkGapState,
    dir: DiffExpandDirection,
    slice: DiffContextSliceUi,
    useOldSide: Boolean,
): HunkGapState {
    val newRows = sliceToContextRows(slice, useOldSide, gap.delta)
    return when (dir) {
        DiffExpandDirection.DOWN, DiffExpandDirection.ALL -> {
            val nextStart = if (slice.lines.isEmpty()) gap.gapEnd + 1 else slice.endLine + 1
            gap.copy(gapStart = nextStart, aboveRows = gap.aboveRows + newRows)
        }
        DiffExpandDirection.UP -> {
            val nextEnd = if (slice.lines.isEmpty()) gap.gapStart - 1 else slice.startLine - 1
            gap.copy(gapEnd = nextEnd, belowRows = newRows + gap.belowRows)
        }
    }
}

internal fun applyBottomExpansion(
    state: BottomExpandState,
    slice: DiffContextSliceUi,
    useOldSide: Boolean,
): BottomExpandState {
    val newRows = sliceToContextRows(slice, useOldSide, state.delta)
    val reachedEnd = slice.lines.isEmpty() || slice.endLine >= slice.totalLines
    val nextAfter = if (slice.lines.isEmpty()) state.afterLine else slice.endLine
    return state.copy(
        afterLine = nextAfter,
        rows = state.rows + newRows,
        reachedEnd = reachedEnd,
    )
}

@Composable
internal fun HunkExpandButtons(
    gap: HunkGapState,
    isLoading: Boolean,
    accentColor: Color,
    onExpand: (DiffExpandDirection) -> Unit,
) {
    val count = gap.remainingCount
    if (count <= 0) return
    Row(
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        when {
            count <= DIFF_EXPAND_STEP -> ExpandActionPill(
                icon = Icons.Default.UnfoldMore,
                label = "Expand $count",
                accentColor = accentColor,
                enabled = !isLoading,
                onClick = { onExpand(DiffExpandDirection.ALL) },
            )
            gap.isFirstHunk -> ExpandActionPill(
                icon = Icons.Default.KeyboardArrowUp,
                label = "+$DIFF_EXPAND_STEP up",
                accentColor = accentColor,
                enabled = !isLoading,
                onClick = { onExpand(DiffExpandDirection.UP) },
            )
            else -> {
                ExpandActionPill(
                    icon = Icons.Default.KeyboardArrowDown,
                    label = "+$DIFF_EXPAND_STEP",
                    accentColor = accentColor,
                    enabled = !isLoading,
                    onClick = { onExpand(DiffExpandDirection.DOWN) },
                )
                ExpandActionPill(
                    icon = Icons.Default.KeyboardArrowUp,
                    label = "+$DIFF_EXPAND_STEP",
                    accentColor = accentColor,
                    enabled = !isLoading,
                    onClick = { onExpand(DiffExpandDirection.UP) },
                )
            }
        }
    }
}

@Composable
internal fun BottomExpandPill(
    isLoading: Boolean,
    accentColor: Color,
    onExpandDown: () -> Unit,
) {
    ExpandActionPill(
        icon = Icons.Default.KeyboardArrowDown,
        label = "Expand $DIFF_EXPAND_STEP lines below",
        accentColor = accentColor,
        enabled = !isLoading,
        onClick = onExpandDown,
    )
}

@Composable
private fun ExpandActionPill(
    icon: ImageVector,
    label: String,
    accentColor: Color,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(5.dp),
        color = accentColor.copy(alpha = if (enabled) 0.14f else 0.06f),
        border = BorderStroke(1.dp, accentColor.copy(alpha = if (enabled) 0.42f else 0.2f)),
        modifier = Modifier.clickable(enabled = enabled, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = label,
                tint = accentColor.copy(alpha = if (enabled) 1f else 0.5f),
                modifier = Modifier.size(13.dp),
            )
            Text(
                text = label,
                fontFamily = FontFamily.Monospace,
                fontSize = 11.sp,
                lineHeight = 14.sp,
                color = accentColor.copy(alpha = if (enabled) 1f else 0.5f),
            )
        }
    }
}
