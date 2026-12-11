package cc.westness.redstart

import uniffi.redstart_core.CoreDiffLineRole
import uniffi.redstart_core.classifyDiffLines as coreClassifyDiffLines
import uniffi.redstart_core.isDiffFileBoundary as coreIsDiffFileBoundary
import uniffi.redstart_core.isDiffHunkHeader as coreIsDiffHunkHeader
import uniffi.redstart_core.isDiffHunkHeaderWithSpace as coreIsDiffHunkHeaderWithSpace
import uniffi.redstart_core.isUnifiedDiff as coreIsUnifiedDiff
import uniffi.redstart_core.parseDiffFileBoundaryPath as coreParseDiffFileBoundaryPath
import uniffi.redstart_core.parseDiffHunkCounts as coreParseDiffHunkCounts
import uniffi.redstart_core.summarizeDiff as coreSummarizeDiff

internal enum class DiffLineRole {
    ADD,
    DEL,
    HUNK,
    FILE_HEADER,
    CONTEXT,
}

internal data class DiffSummary(
    val added: Int,
    val removed: Int,
)

private fun CoreDiffLineRole.toUi(): DiffLineRole = when (this) {
    CoreDiffLineRole.ADD -> DiffLineRole.ADD
    CoreDiffLineRole.DEL -> DiffLineRole.DEL
    CoreDiffLineRole.HUNK -> DiffLineRole.HUNK
    CoreDiffLineRole.FILE_HEADER -> DiffLineRole.FILE_HEADER
    CoreDiffLineRole.CONTEXT -> DiffLineRole.CONTEXT
}

internal fun isDiffFileBoundary(line: String): Boolean = coreIsDiffFileBoundary(line)

internal fun parseDiffFileBoundaryPath(line: String): String = coreParseDiffFileBoundaryPath(line)

internal fun isDiffHunkHeader(line: String): Boolean = coreIsDiffHunkHeader(line)

internal fun isDiffHunkHeaderWithSpace(line: String): Boolean = coreIsDiffHunkHeaderWithSpace(line)

internal fun parseDiffHunkCounts(line: String): Pair<Int, Int>? =
    coreParseDiffHunkCounts(line)?.let { it.oldCount.toInt() to it.newCount.toInt() }

internal fun isDiffFileHeaderTransition(lines: List<String>, idx: Int): Boolean =
    idx + 2 < lines.size &&
        lines[idx].startsWith("--- ") &&
        lines[idx + 1].startsWith("+++ ") &&
        isDiffHunkHeaderWithSpace(lines[idx + 2])

internal fun classifyDiffLines(lines: List<String>): List<DiffLineRole> =
    coreClassifyDiffLines(lines).map(CoreDiffLineRole::toUi)

internal fun isUnifiedDiff(language: String, code: String): Boolean = coreIsUnifiedDiff(language, code)

internal fun isToolDetailUnifiedDiff(kind: String?, detail: String?): Boolean {
    if (detail.isNullOrBlank()) return false
    val k = kind.orEmpty().trim()
    val lang = if (k.equals("edit", ignoreCase = true) || k.equals("other", ignoreCase = true)) "" else k
    return isUnifiedDiff(lang, detail)
}

internal fun summarizeDiff(code: String): DiffSummary {
    val summary = coreSummarizeDiff(code)
    return DiffSummary(added = summary.added.toInt(), removed = summary.removed.toInt())
}

private fun decrementRemaining(rem: Int): Int =
    if (rem > 0 && rem != Int.MAX_VALUE) rem - 1 else rem

internal class DiffHunkTracker {
    private var oldRem = 0
    private var newRem = 0

    val inHunk: Boolean
        get() = oldRem > 0 || newRem > 0

    fun reset() {
        oldRem = 0
        newRem = 0
    }

    fun prepareLine(lines: List<String>, idx: Int) {
        val line = lines[idx]
        if (isDiffFileBoundary(line) || (inHunk && isDiffFileHeaderTransition(lines, idx))) {
            reset()
        }
    }

    fun consume(line: String): DiffLineRole {
        if (isDiffHunkHeader(line)) {
            val counts = parseDiffHunkCounts(line)
            oldRem = counts?.first ?: Int.MAX_VALUE
            newRem = counts?.second ?: Int.MAX_VALUE
            return DiffLineRole.HUNK
        }
        if (!inHunk && (line.startsWith("--- ") || line.startsWith("+++ "))) {
            return DiffLineRole.FILE_HEADER
        }
        return when {
            line.startsWith("+") -> {
                newRem = decrementRemaining(newRem)
                DiffLineRole.ADD
            }
            line.startsWith("-") -> {
                oldRem = decrementRemaining(oldRem)
                DiffLineRole.DEL
            }
            else -> {
                if (inHunk && line.startsWith(" ")) {
                    oldRem = decrementRemaining(oldRem)
                    newRem = decrementRemaining(newRem)
                }
                DiffLineRole.CONTEXT
            }
        }
    }
}
