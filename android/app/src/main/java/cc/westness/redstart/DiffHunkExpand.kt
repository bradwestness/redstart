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
import uniffi.redstart_core.CoreDiffExpandDirection
import uniffi.redstart_core.coreBuildInitialBottomExpand
import uniffi.redstart_core.coreBuildInitialHunkGaps
import uniffi.redstart_core.coreComputeGapFetchRange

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

private fun DiffExpandDirection.toCore(): CoreDiffExpandDirection = when (this) {
    DiffExpandDirection.UP -> CoreDiffExpandDirection.UP
    DiffExpandDirection.DOWN -> CoreDiffExpandDirection.DOWN
    DiffExpandDirection.ALL -> CoreDiffExpandDirection.ALL
}

internal fun buildInitialHunkGaps(
    rows: List<StructuredDiffRow>,
    useOldSide: Boolean,
): Map<Int, HunkGapState> {
    if (rows.isEmpty()) return emptyMap()
    val gaps = LinkedHashMap<Int, HunkGapState>()
    for (g in coreBuildInitialHunkGaps(rows.map(StructuredDiffRow::toCore), useOldSide)) {
        gaps[g.hunkRowIndex] = HunkGapState(
            gapStart = g.gapStart,
            gapEnd = g.gapEnd,
            delta = g.delta,
            isFirstHunk = g.isFirstHunk,
        )
    }
    return gaps
}

internal fun buildInitialBottomExpand(
    rows: List<StructuredDiffRow>,
    useOldSide: Boolean,
): BottomExpandState? {
    if (rows.isEmpty()) return null
    val init = coreBuildInitialBottomExpand(rows.map(StructuredDiffRow::toCore), useOldSide) ?: return null
    return BottomExpandState(afterLine = init.afterLine, delta = init.delta)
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

internal fun computeGapFetchRange(gap: HunkGapState, dir: DiffExpandDirection): IntRange? =
    coreComputeGapFetchRange(gap.gapStart, gap.gapEnd, dir.toCore())?.let { it.startLine..it.endLine }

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
