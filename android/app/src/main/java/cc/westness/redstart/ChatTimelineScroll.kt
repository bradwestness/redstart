package cc.westness.redstart

import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import uniffi.redstart_core.computeSmoothScrollStep

internal const val INITIAL_DISPLAY_ENTRY_WINDOW = 80
internal const val LOAD_EARLIER_DISPLAY_STEP = 80
private const val SCROLL_SNAP_EPSILON_PX = 1f
private const val SCROLL_TELEPORT_THRESHOLD_PX = 900f
private const val SCROLL_NANOS_PER_SEC = 1_000_000_000.0

/**
 * Computes one exponential-decay scroll step toward the bottom target via `redstart-core`.
 * Snaps immediately for sub-pixel remainders or large teleports (> 900 px).
 */
internal fun computeSmoothScrollStepPx(remainingPx: Float, dtSecs: Double): Float =
    computeSmoothScrollStep(remainingPx, dtSecs)

internal data class WindowedTimelineEntries(
    val visibleEntries: List<TimelineDisplayEntry>,
    val hiddenEntryCount: Int,
    val windowStartIndex: Int,
)

internal data class LoadEarlierAnchor(
    val stableKey: String,
    val offsetPx: Int,
)

internal fun initialDisplayEntryStartIndex(totalDisplayEntries: Int): Int =
    (totalDisplayEntries - INITIAL_DISPLAY_ENTRY_WINDOW).coerceAtLeast(0)

internal fun sliceDisplayEntriesWindow(
    allEntries: List<TimelineDisplayEntry>,
    requestedStartIndex: Int,
): WindowedTimelineEntries {
    val clampedStart = requestedStartIndex.coerceIn(0, allEntries.size)
    val visible = if (clampedStart > 0) allEntries.subList(clampedStart, allEntries.size) else allEntries
    return WindowedTimelineEntries(
        visibleEntries = visible,
        hiddenEntryCount = clampedStart,
        windowStartIndex = clampedStart,
    )
}

internal fun captureLoadEarlierAnchor(listState: LazyListState): LoadEarlierAnchor? =
    listState.layoutInfo.visibleItemsInfo
        .firstOrNull { it.key is String && it.key != "load_earlier" }
        ?.let { LoadEarlierAnchor(it.key as String, it.offset) }

@Suppress("LongParameterList")
@Composable
internal fun RestoreLoadEarlierAnchorEffect(
    windowStartIndex: Int,
    displayEntries: List<TimelineDisplayEntry>,
    hiddenCount: Int,
    pendingAnchor: LoadEarlierAnchor?,
    listState: LazyListState,
    onConsumeAnchor: () -> Unit,
    onProgrammaticDepthDelta: (Int) -> Unit,
) {
    LaunchedEffect(windowStartIndex, displayEntries.size) {
        val anchor = pendingAnchor ?: return@LaunchedEffect
        val entryIdx = displayEntries.indexOfFirst { it.stableKey == anchor.stableKey }
        onConsumeAnchor()
        if (entryIdx < 0) return@LaunchedEffect
        val rowIdx = entryIdx + (if (hiddenCount > 0) 1 else 0)
        onProgrammaticDepthDelta(1)
        try {
            if (anchor.offsetPx < 0) {
                listState.scrollToItem(rowIdx, -anchor.offsetPx)
            } else {
                listState.scrollToItem(rowIdx, 0)
                if (anchor.offsetPx > 0) {
                    listState.scrollBy(-anchor.offsetPx.toFloat())
                }
            }
        } finally {
            onProgrammaticDepthDelta(-1)
        }
    }
}

@Suppress("LongParameterList")
@Composable
internal fun TimelineUserScrollEffect(
    sessionKey: Pair<String?, Int>,
    listState: LazyListState,
    isUserDragging: Boolean,
    isAtBottom: Boolean,
    programmaticScrollDepth: Int,
    onPinnedChange: (Boolean) -> Unit,
    onResetUnseen: () -> Unit,
) {
    var wasUserScrolling by remember(sessionKey) { mutableStateOf(false) }
    LaunchedEffect(listState, isUserDragging, listState.isScrollInProgress, isAtBottom, programmaticScrollDepth) {
        val userActive = isUserDragging || (listState.isScrollInProgress && programmaticScrollDepth == 0)
        if (userActive) {
            wasUserScrolling = true
            onPinnedChange(isAtBottom)
            if (isAtBottom) onResetUnseen()
        } else if (wasUserScrolling && !listState.isScrollInProgress) {
            wasUserScrolling = false
            onPinnedChange(isAtBottom)
            if (isAtBottom) onResetUnseen()
        }
    }
}

internal fun computeBottomOverflowPx(
    lastVisibleIndex: Int,
    lastVisibleEndOffset: Int,
    totalItemsCount: Int,
    viewportEndOffset: Int,
    afterContentPadding: Int,
): Int {
    if (totalItemsCount <= 0) return 0
    if (lastVisibleIndex < totalItemsCount - 1) return Int.MAX_VALUE
    val contentEnd = viewportEndOffset - afterContentPadding
    return lastVisibleEndOffset - contentEnd
}

private fun LazyListState.bottomOverflowPx(): Int {
    val info = layoutInfo
    val total = info.totalItemsCount
    if (total <= 0) return 0
    val last = info.visibleItemsInfo.lastOrNull() ?: return Int.MAX_VALUE
    return computeBottomOverflowPx(
        lastVisibleIndex = last.index,
        lastVisibleEndOffset = last.offset + last.size,
        totalItemsCount = total,
        viewportEndOffset = info.viewportEndOffset,
        afterContentPadding = info.afterContentPadding,
    )
}

internal fun LazyListState.shouldSmoothFollowStreamingBottom(): Boolean {
    val overflow = bottomOverflowPx()
    return overflow > SCROLL_SNAP_EPSILON_PX.toInt() && overflow < SCROLL_TELEPORT_THRESHOLD_PX.toInt()
}

private fun canContinueSmoothFollow(
    listState: LazyListState,
    isPinned: Boolean,
    isDragging: Boolean,
): Boolean = isPinned && !isDragging && listState.canScrollForward

private suspend fun smoothFollowBottomToRest(
    listState: LazyListState,
    isUserDragging: () -> Boolean,
    isPinned: () -> Boolean,
    onProgrammaticDepthDelta: (Int) -> Unit,
) {
    onProgrammaticDepthDelta(1)
    try {
        var lastNanos = 0L
        while (canContinueSmoothFollow(listState, isPinned(), isUserDragging())) {
            val overflow = listState.bottomOverflowPx().toFloat()
            if (overflow <= SCROLL_SNAP_EPSILON_PX || overflow >= SCROLL_TELEPORT_THRESHOLD_PX) {
                break
            }
            val frameNanos = withFrameNanos { it }
            if (!canContinueSmoothFollow(listState, isPinned(), isUserDragging())) break
            val dtSecs = if (lastNanos == 0L) {
                1.0 / 60.0
            } else {
                ((frameNanos - lastNanos).coerceAtLeast(1L)) / SCROLL_NANOS_PER_SEC
            }
            lastNanos = frameNanos
            val step = computeSmoothScrollStepPx(listState.bottomOverflowPx().toFloat(), dtSecs)
            if (step <= 0f) break
            val consumed = listState.scrollBy(step)
            if (consumed <= 0.5f) break
        }
    } finally {
        onProgrammaticDepthDelta(-1)
    }
}

private data class LayoutPinSnapshot(
    val totalItems: Int,
    val lastVisibleIndex: Int,
    val overflowPx: Int,
    val viewportEndOffset: Int,
)

private suspend fun syncViewportShrinkImmediately(
    listState: LazyListState,
    overflowPx: Int,
    onProgrammaticDepthDelta: (Int) -> Unit,
) {
    onProgrammaticDepthDelta(1)
    try {
        if (listState.canScrollForward && overflowPx > SCROLL_SNAP_EPSILON_PX.toInt()) {
            listState.scrollBy(overflowPx.toFloat())
        }
    } finally {
        onProgrammaticDepthDelta(-1)
    }
}

@Suppress("LongParameterList")
@Composable
internal fun TimelineLayoutPinEffect(
    listState: LazyListState,
    isPinnedToBottom: Boolean,
    isUserDragging: Boolean,
    totalRowCount: Int,
    onProgrammaticDepthDelta: (Int) -> Unit,
    isStreaming: Boolean = false,
) {
    val currentTotalRows = rememberUpdatedState(totalRowCount)
    val currentDragging = rememberUpdatedState(isUserDragging)
    val currentPinned = rememberUpdatedState(isPinnedToBottom)
    val currentStreaming = rememberUpdatedState(isStreaming)
    LaunchedEffect(listState, isPinnedToBottom) {
        if (!isPinnedToBottom) return@LaunchedEffect
        var prevViewportEnd = -1
        snapshotFlow {
            val info = listState.layoutInfo
            val last = info.visibleItemsInfo.lastOrNull()
            LayoutPinSnapshot(
                totalItems = info.totalItemsCount,
                lastVisibleIndex = last?.index ?: -1,
                overflowPx = listState.bottomOverflowPx(),
                viewportEndOffset = info.viewportEndOffset,
            )
        }.distinctUntilChanged().collectLatest { snap ->
            val viewportShrank = prevViewportEnd > 0 && snap.viewportEndOffset < prevViewportEnd
            prevViewportEnd = snap.viewportEndOffset
            if (
                snap.overflowPx <= 1 ||
                currentDragging.value ||
                listState.isScrollInProgress ||
                !listState.canScrollForward
            ) {
                return@collectLatest
            }
            val withinSmallRange = snap.overflowPx < SCROLL_TELEPORT_THRESHOLD_PX.toInt()
            when {
                // Viewport height is actively shrinking (Plan card, queue bar, or IME keyboard):
                // track 1:1 in the same frame so animations never fight or lag behind each other.
                viewportShrank && withinSmallRange -> syncViewportShrinkImmediately(
                    listState = listState,
                    overflowPx = snap.overflowPx,
                    onProgrammaticDepthDelta = onProgrammaticDepthDelta,
                )
                currentStreaming.value && withinSmallRange -> smoothFollowBottomToRest(
                    listState = listState,
                    isUserDragging = { currentDragging.value },
                    isPinned = { currentPinned.value },
                    onProgrammaticDepthDelta = onProgrammaticDepthDelta,
                )
                else -> scrollTimelineToAbsoluteBottom(
                    listState = listState,
                    totalRowCount = currentTotalRows.value,
                    animate = false,
                    onProgrammaticDepthDelta = onProgrammaticDepthDelta,
                )
            }
        }
    }
}

private suspend fun settleBottomStep(
    listState: LazyListState,
    totalRowCount: Int,
    animate: Boolean,
): Boolean {
    val info = listState.layoutInfo
    val total = info.totalItemsCount.coerceAtLeast(totalRowCount)
    val last = info.visibleItemsInfo.lastOrNull() ?: return false
    if (last.index < total - 1) {
        listState.scrollToItem(total - 1, 0)
        return true
    }
    val remaining = computeBottomOverflowPx(
        lastVisibleIndex = last.index,
        lastVisibleEndOffset = last.offset + last.size,
        totalItemsCount = total,
        viewportEndOffset = info.viewportEndOffset,
        afterContentPadding = info.afterContentPadding,
    ).toFloat()
    if (remaining <= 1f || !listState.canScrollForward) return false
    if (animate) listState.animateScrollBy(remaining) else listState.scrollBy(remaining)
    return true
}

private suspend fun settleLastItemBottom(
    listState: LazyListState,
    totalRowCount: Int,
    animate: Boolean,
    lastAlreadyVisible: Boolean,
) {
    for (attempt in 0 until 4) {
        val waitedFrame = attempt > 0 || !lastAlreadyVisible
        if (waitedFrame) {
            withFrameNanos { }
            if (listState.isScrollInProgress) return
        }
        val moved = settleBottomStep(listState, totalRowCount, animate)
        if (!moved && waitedFrame) return
    }
}

internal suspend fun scrollTimelineToAbsoluteBottom(
    listState: LazyListState,
    totalRowCount: Int,
    animate: Boolean,
    onProgrammaticDepthDelta: (Int) -> Unit,
) {
    if (totalRowCount <= 0) return
    val targetIndex = totalRowCount - 1
    onProgrammaticDepthDelta(1)
    try {
        val initialLast = listState.layoutInfo.visibleItemsInfo.lastOrNull()
        val lastAlreadyVisible = initialLast != null && initialLast.index >= targetIndex
        if (!lastAlreadyVisible) {
            if (animate) listState.animateScrollToItem(targetIndex, 0)
            else listState.scrollToItem(targetIndex, 0)
        }
        settleLastItemBottom(listState, totalRowCount, animate, lastAlreadyVisible)
    } finally {
        onProgrammaticDepthDelta(-1)
    }
}

internal fun LazyListState.isScrolledToBottom(): Boolean {
    val info = layoutInfo
    val total = info.totalItemsCount
    if (total <= 0 || !canScrollForward) return true
    val lastVisible = info.visibleItemsInfo.lastOrNull() ?: return true
    if (lastVisible.index < total - 1) return false
    val contentEnd = info.viewportEndOffset - info.afterContentPadding
    return (lastVisible.offset + lastVisible.size) <= contentEnd + 96
}

internal fun timelineItemTailSignature(last: TimelineItem?): Int = when (last) {
    is TimelineItem.Chat -> last.body.length + last.thought.length
    is TimelineItem.Tool -> (last.detail?.length ?: 0) + last.status.length
    is TimelineItem.Subagent -> (last.summary?.length ?: 0) + last.toolCount * 31 + last.status.hashCode()
    is TimelineItem.Elicitation -> (last.resolvedLabel?.length ?: 0) + last.fields.size
    is TimelineItem.Permission -> last.resolvedLabel?.length ?: 0
    is TimelineItem.SystemDivider -> last.label.length
    is TimelineItem.SharedMedia -> last.path.length + last.label.length
    null -> 0
}
