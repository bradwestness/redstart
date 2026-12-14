package cc.westness.redstart

import uniffi.redstart_core.CoreFoldRange
import uniffi.redstart_core.coreComputeVisibleFoldIndices
import uniffi.redstart_core.coreFoldCommentAndImportStarts
import uniffi.redstart_core.coreFoldSummaryLabel
import uniffi.redstart_core.coreFoldTopLevelStarts
import uniffi.redstart_core.coreNormalizeFoldRanges
import uniffi.redstart_core.coreSliceAndRebaseFolds

private fun FoldRangeUi.toCore(): CoreFoldRange = CoreFoldRange(start = start, end = end, kind = kind)
private fun CoreFoldRange.toUi(): FoldRangeUi = FoldRangeUi(start = start, end = end, kind = kind)

/**
 * Thin UniFFI facade over `redstart-protocol`'s `code_fold` module (via `redstart-core`).
 */
internal fun normalizeFoldRanges(
    folds: List<FoldRangeUi>,
    rowCount: Int,
): List<FoldRangeUi> {
    if (folds.isEmpty() || rowCount < 2) return emptyList()
    return coreNormalizeFoldRanges(folds.map(FoldRangeUi::toCore), rowCount).map(CoreFoldRange::toUi)
}

internal fun sliceAndRebaseFolds(
    rawFolds: List<FoldRangeUi>,
    origLineIndices: List<Int>,
): List<FoldRangeUi> {
    if (rawFolds.isEmpty() || origLineIndices.size < 2) return emptyList()
    return coreSliceAndRebaseFolds(rawFolds.map(FoldRangeUi::toCore), origLineIndices).map(CoreFoldRange::toUi)
}

internal fun activeCollapsedStarts(
    collapsedStarts: Set<Int>,
    gapStates: Map<Int, HunkGapState>,
): Set<Int> {
    if (collapsedStarts.isEmpty() || gapStates.isEmpty()) return collapsedStarts
    return collapsedStarts.filterNotTo(LinkedHashSet(collapsedStarts.size)) { idx ->
        gapStates[idx]?.isFullyExpanded == true
    }
}

internal fun computeVisibleFoldIndices(
    rowCount: Int,
    foldByStart: Map<Int, FoldRangeUi>,
    collapsedStarts: Set<Int>,
): List<Int> {
    if (rowCount <= 0) return emptyList()
    if (collapsedStarts.isEmpty() || foldByStart.isEmpty()) {
        return List(rowCount) { it }
    }
    return coreComputeVisibleFoldIndices(
        rowCount = rowCount,
        folds = foldByStart.entries.map { (startKey, range) ->
            CoreFoldRange(start = startKey, end = range.end, kind = range.kind.coerceAtLeast(0))
        },
        collapsedStarts = collapsedStarts.toList(),
    )
}

internal fun foldTopLevelStarts(folds: List<FoldRangeUi>): Set<Int> =
    if (folds.isEmpty()) emptySet()
    else coreFoldTopLevelStarts(folds.map(FoldRangeUi::toCore)).toCollection(LinkedHashSet())

internal fun foldCommentAndImportStarts(folds: List<FoldRangeUi>): Set<Int> =
    if (folds.isEmpty()) emptySet()
    else coreFoldCommentAndImportStarts(folds.map(FoldRangeUi::toCore)).toCollection(LinkedHashSet())

internal fun foldSummaryLabel(hiddenCount: Int, kind: Int): String =
    coreFoldSummaryLabel(hiddenCount, kind)
