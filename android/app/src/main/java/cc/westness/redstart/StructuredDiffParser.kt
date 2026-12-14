package cc.westness.redstart

import uniffi.redstart_core.CoreStructuredDiffRow
import uniffi.redstart_core.CoreStructuredDiffRowKind
import uniffi.redstart_core.coreParseStructuredDiffRows
import uniffi.redstart_core.coreSplitUnifiedDiffByFile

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

private fun CoreStructuredDiffRowKind.toUi(): StructuredDiffRowKind = when (this) {
    CoreStructuredDiffRowKind.HUNK -> StructuredDiffRowKind.HUNK
    CoreStructuredDiffRowKind.ADD -> StructuredDiffRowKind.ADD
    CoreStructuredDiffRowKind.DEL -> StructuredDiffRowKind.DEL
    CoreStructuredDiffRowKind.CONTEXT -> StructuredDiffRowKind.CONTEXT
    CoreStructuredDiffRowKind.META -> StructuredDiffRowKind.META
}

internal fun StructuredDiffRowKind.toCore(): CoreStructuredDiffRowKind = when (this) {
    StructuredDiffRowKind.HUNK -> CoreStructuredDiffRowKind.HUNK
    StructuredDiffRowKind.ADD -> CoreStructuredDiffRowKind.ADD
    StructuredDiffRowKind.DEL -> CoreStructuredDiffRowKind.DEL
    StructuredDiffRowKind.CONTEXT -> CoreStructuredDiffRowKind.CONTEXT
    StructuredDiffRowKind.META -> CoreStructuredDiffRowKind.META
}

internal fun StructuredDiffRow.toCore(): CoreStructuredDiffRow = CoreStructuredDiffRow(
    kind = kind.toCore(),
    oldLine = oldLine,
    newLine = newLine,
    sign = sign,
    code = code,
    spanShift = spanShift,
    hunkOldStart = hunkOldStart,
    hunkOldCount = hunkOldCount,
    hunkNewStart = hunkNewStart,
    hunkNewCount = hunkNewCount,
)

private fun sliceSectionHighlight(
    highlight: SemanticHighlightUi?,
    origIndices: List<Int>,
): SemanticHighlightUi? = highlight?.let {
    val spans = origIndices.map { idx -> it.lines.getOrNull(idx).orEmpty() }
    val intra = origIndices.map { idx -> it.intraline.getOrNull(idx).orEmpty() }
    val hasIntra = intra.any { r -> r.isNotEmpty() }
    SemanticHighlightUi(
        language = it.language,
        lines = spans,
        intraline = if (hasIntra) intra else emptyList(),
        folds = sliceAndRebaseFolds(it.folds, origIndices),
    )
}

internal fun splitUnifiedDiffByFile(
    rawDiff: String,
    highlight: SemanticHighlightUi? = null,
): List<DiffFileSection> {
    if (rawDiff.isBlank()) return emptyList()
    return coreSplitUnifiedDiffByFile(rawDiff).map { sec ->
        DiffFileSection(
            path = sec.path,
            patch = sec.patch,
            highlight = sliceSectionHighlight(highlight, sec.origLineIndices),
            inferredStatus = sec.inferredStatus,
            oldPath = sec.oldPath,
        )
    }
}

internal fun parseStructuredDiffRows(
    patch: String,
    highlight: SemanticHighlightUi? = null,
): List<StructuredDiffRow> {
    if (patch.isBlank()) return emptyList()
    return coreParseStructuredDiffRows(patch).mapIndexed { idx, row ->
        val kind = row.kind.toUi()
        val hasSpans = kind == StructuredDiffRowKind.ADD ||
            kind == StructuredDiffRowKind.DEL ||
            kind == StructuredDiffRowKind.CONTEXT
        val hasIntra = kind == StructuredDiffRowKind.ADD || kind == StructuredDiffRowKind.DEL
        StructuredDiffRow(
            kind = kind,
            oldLine = row.oldLine,
            newLine = row.newLine,
            sign = row.sign,
            code = row.code,
            spans = if (hasSpans) highlight?.lines?.getOrNull(idx).orEmpty() else emptyList(),
            spanShift = row.spanShift,
            intraline = if (hasIntra) highlight?.intraline?.getOrNull(idx).orEmpty() else emptyList(),
            hunkOldStart = row.hunkOldStart,
            hunkOldCount = row.hunkOldCount,
            hunkNewStart = row.hunkNewStart,
            hunkNewCount = row.hunkNewCount,
        )
    }
}
