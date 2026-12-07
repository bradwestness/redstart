package cc.westness.redstart

private fun foldKindPriority(kind: Int): Int = when (kind) {
    SemanticFoldKind.HUNK -> 4
    SemanticFoldKind.REGION -> 3
    SemanticFoldKind.IMPORTS -> 2
    SemanticFoldKind.COMMENT -> 1
    else -> 0
}

/**
 * Validates, deduplicates, sorts, and enforces strict well-nestedness on host fold ranges
 * for a document or table with [rowCount] lines.
 */
internal fun normalizeFoldRanges(
    folds: List<FoldRangeUi>,
    rowCount: Int,
): List<FoldRangeUi> {
    if (folds.isEmpty() || rowCount < 2) return emptyList()
    val sorted = folds
        .filter { it.start >= 0 && it.end > it.start && it.end < rowCount }
        .sortedWith(
            compareBy<FoldRangeUi> { it.start }
                .thenByDescending { foldKindPriority(it.kind) }
                .thenByDescending { it.end },
        )
    if (sorted.isEmpty()) return emptyList()

    val out = ArrayList<FoldRangeUi>(sorted.size)
    val activeEnds = ArrayList<Int>()
    var lastStart = -1
    for (cand in sorted) {
        if (cand.start == lastStart) continue
        while (activeEnds.isNotEmpty() && cand.start > activeEnds.last()) {
            activeEnds.removeAt(activeEnds.lastIndex)
        }
        if (activeEnds.isNotEmpty() && cand.end > activeEnds.last()) {
            continue
        }
        out.add(cand)
        activeEnds.add(cand.end)
        lastStart = cand.start
    }
    return out
}

/**
 * Remaps raw multi-file diff fold coordinates into a single file section's local 0-based rows.
 */
internal fun sliceAndRebaseFolds(
    rawFolds: List<FoldRangeUi>,
    origLineIndices: List<Int>,
): List<FoldRangeUi> {
    if (rawFolds.isEmpty() || origLineIndices.size < 2) return emptyList()
    val origToLocal = HashMap<Int, Int>(origLineIndices.size)
    origLineIndices.forEachIndexed { localIdx, origIdx ->
        if (origIdx >= 0) origToLocal.putIfAbsent(origIdx, localIdx)
    }
    val mapped = ArrayList<FoldRangeUi>()
    for (f in rawFolds) {
        val localStart = origToLocal[f.start] ?: continue
        val localEnd = origToLocal[f.end] ?: continue
        if (localEnd > localStart) {
            mapped.add(FoldRangeUi(localStart, localEnd, f.kind))
        }
    }
    return normalizeFoldRanges(mapped, origLineIndices.size)
}

/**
 * Excludes collapsed hunk fold indices whose context gap has been fully expanded (so their
 * hunk separator bar is no longer rendered), preventing their hunk rows from being stranded
 * hidden without an unfold control.
 */
internal fun activeCollapsedStarts(
    collapsedStarts: Set<Int>,
    gapStates: Map<Int, HunkGapState>,
): Set<Int> {
    if (collapsedStarts.isEmpty() || gapStates.isEmpty()) return collapsedStarts
    return collapsedStarts.filterNotTo(LinkedHashSet(collapsedStarts.size)) { idx ->
        gapStates[idx]?.isFullyExpanded == true
    }
}

/**
 * Returns the ordered list of visible 0-based row indices in a single O(N) pass.
 */
internal fun computeVisibleFoldIndices(
    rowCount: Int,
    foldByStart: Map<Int, FoldRangeUi>,
    collapsedStarts: Set<Int>,
): List<Int> {
    if (rowCount <= 0) return emptyList()
    if (collapsedStarts.isEmpty() || foldByStart.isEmpty()) {
        return List(rowCount) { it }
    }
    val visible = ArrayList<Int>(rowCount)
    var hiddenUntil = -1
    for (i in 0 until rowCount) {
        if (i <= hiddenUntil) continue
        visible.add(i)
        if (i in collapsedStarts) {
            val fold = foldByStart[i]
            if (fold != null && fold.end > hiddenUntil) {
                hiddenUntil = fold.end
            }
        }
    }
    return visible
}

internal fun foldTopLevelStarts(folds: List<FoldRangeUi>): Set<Int> {
    if (folds.isEmpty()) return emptySet()
    val out = LinkedHashSet<Int>()
    var coveredUntil = -1
    for (f in folds) {
        if (f.start > coveredUntil) {
            out.add(f.start)
            coveredUntil = f.end
        }
    }
    return out
}

internal fun foldCommentAndImportStarts(folds: List<FoldRangeUi>): Set<Int> =
    folds
        .filter { it.kind == SemanticFoldKind.COMMENT || it.kind == SemanticFoldKind.IMPORTS }
        .mapTo(LinkedHashSet()) { it.start }

internal fun foldSummaryLabel(hiddenCount: Int, kind: Int): String {
    val noun = if (hiddenCount == 1) "line" else "lines"
    return when (kind) {
        SemanticFoldKind.COMMENT -> "… $hiddenCount comment $noun"
        SemanticFoldKind.IMPORTS -> "… $hiddenCount import $noun"
        SemanticFoldKind.HUNK -> "… $hiddenCount $noun hidden"
        else -> "… $hiddenCount $noun"
    }
}
