package cc.westness.redstart

enum class InlineDiffSide {
    NEW,
    OLD,
    HUNK,
}

enum class ChangesPillScope {
    TURN,
    UNCOMMITTED,
}

data class InlineDiffAnchor(
    val path: String,
    val side: InlineDiffSide,
    val lineStart: Int,
    val lineEnd: Int? = null,
    val hunkHeader: String? = null,
    val codeSnippet: String = "",
)

data class InlineDiffComment(
    val id: String,
    val cwd: String,
    val path: String,
    val side: InlineDiffSide,
    val lineStart: Int,
    val lineEnd: Int? = null,
    val hunkHeader: String? = null,
    val codeSnippet: String = "",
    val comment: String,
    val createdAtMs: Long = 0L,
)

data class ChangesPillSummary(
    val scope: ChangesPillScope,
    val fileCount: Int,
    val added: Int,
    val removed: Int,
    val paths: List<String>,
)

data class InlineDiffReviewState(
    val comments: List<InlineDiffComment> = emptyList(),
    val preferredScope: ChangesPillScope = ChangesPillScope.UNCOMMITTED,
    val userPickedScope: Boolean = false,
)

data class InlineDiffReviewActions(
    val comments: List<InlineDiffComment>,
    val onUpsertComment: (InlineDiffAnchor, String, String?) -> Boolean,
    val onRemoveComment: (String) -> Unit,
    val onClearComments: () -> Unit,
    val onSendReview: () -> Boolean,
)

internal data class ChangesPillUiData(
    val active: ChangesPillSummary,
    val hasTurn: Boolean,
    val hasUncommitted: Boolean,
    val queuedCommentCount: Int,
    val onOpenChanges: (ChangesPillSummary) -> Unit,
    val onToggleScope: () -> Unit,
    val onOpenReviewQueue: () -> Unit,
    val onSendReview: () -> Unit,
)

internal data class ResolvedChangesSummaries(
    val active: ChangesPillSummary,
    val turn: ChangesPillSummary,
    val uncommitted: ChangesPillSummary,
)

internal object InlineDiffReviewLogic {
    const val MAX_COMMENTS = 50
    const val MAX_SNIPPET_CHARS = 240
    const val MAX_COMMENT_CHARS = 2000

    private val editToolTitleRegex = Regex(
        "\\b(edit|write|patch|replace|create_file|write_file|edit_file|multi_edit|str_replace|apply_patch)\\b",
        RegexOption.IGNORE_CASE,
    )
    private val diffHeaderRegex = Regex("(?:^|\\n)(?:diff --git |diff --cc |diff --combined |--- |\\+\\+\\+ )")
    private val backtickRunRegex = Regex("`+")

    fun normalizeCwd(cwd: String?): String =
        (cwd ?: ".").trim().replace('\\', '/').trimEnd('/').ifEmpty { "." }

    fun normalizeDiffPath(rawPath: String, cwd: String? = null): String {
        var p = rawPath.trim().replace('\\', '/')
        if (p.isEmpty() || p == "/dev/null") return ""
        val normCwd = normalizeCwd(cwd)
        if (normCwd != "." && p.startsWith("$normCwd/")) {
            p = p.substring(normCwd.length + 1)
        }
        return p.removePrefix("./").trimStart('/')
    }

    private fun sideOrder(side: InlineDiffSide): Int = when (side) {
        InlineDiffSide.HUNK -> 0
        InlineDiffSide.OLD -> 1
        InlineDiffSide.NEW -> 2
    }

    fun sortComments(list: List<InlineDiffComment>): List<InlineDiffComment> =
        list.sortedWith(
            compareBy<InlineDiffComment>({ it.path }, { it.lineStart }, { sideOrder(it.side) }, { it.createdAtMs }),
        )

    fun commentsForCwd(comments: List<InlineDiffComment>, cwd: String): List<InlineDiffComment> {
        val target = normalizeCwd(cwd)
        return sortComments(comments.filter { it.cwd == target })
    }

    fun upsertComment(
        state: InlineDiffReviewState,
        cwd: String,
        anchor: InlineDiffAnchor,
        commentText: String,
        existingId: String? = null,
        nextId: String,
        nowMs: Long = System.currentTimeMillis(),
    ): Pair<InlineDiffReviewState, Boolean> {
        val trimmed = commentText.trim().take(MAX_COMMENT_CHARS)
        val normCwd = normalizeCwd(cwd)
        val path = normalizeDiffPath(anchor.path, normCwd)
        if (trimmed.isEmpty() || path.isEmpty()) return state to false

        if (existingId != null) {
            val idx = state.comments.indexOfFirst { it.id == existingId && it.cwd == normCwd }
            if (idx >= 0) {
                val updated = state.comments.toMutableList()
                updated[idx] = updated[idx].copy(comment = trimmed)
                return state.copy(comments = updated) to true
            }
        }

        if (state.comments.count { it.cwd == normCwd } >= MAX_COMMENTS) return state to false

        val cleanSnippet = anchor.codeSnippet.replace('\r', ' ').replace('\n', ' ').trim().take(MAX_SNIPPET_CHARS)
        val entry = InlineDiffComment(
            id = nextId,
            cwd = normCwd,
            path = path,
            side = anchor.side,
            lineStart = anchor.lineStart.coerceAtLeast(0),
            lineEnd = anchor.lineEnd?.takeIf { it > 0 },
            hunkHeader = anchor.hunkHeader?.trim()?.take(180)?.ifEmpty { null },
            codeSnippet = cleanSnippet,
            comment = trimmed,
            createdAtMs = nowMs,
        )
        return state.copy(comments = state.comments + entry) to true
    }

    fun removeComment(state: InlineDiffReviewState, id: String): InlineDiffReviewState =
        state.copy(comments = state.comments.filterNot { it.id == id })

    fun clearCommentsForCwd(state: InlineDiffReviewState, cwd: String): InlineDiffReviewState {
        val target = normalizeCwd(cwd)
        return state.copy(comments = state.comments.filterNot { it.cwd == target })
    }

    fun formatAnchorLabel(side: InlineDiffSide, lineStart: Int, hunkHeader: String? = null): String =
        when (side) {
            InlineDiffSide.HUNK -> when {
                !hunkHeader.isNullOrBlank() -> hunkHeader
                lineStart > 0 -> "Hunk @ line $lineStart"
                else -> "Hunk"
            }
            InlineDiffSide.OLD -> if (lineStart > 0) "Old line $lineStart" else "Removed line"
            InlineDiffSide.NEW -> if (lineStart > 0) "Line $lineStart" else "Line"
        }

    private fun safeBacktickFence(text: String): String {
        val maxRun = backtickRunRegex.findAll(text).maxOfOrNull { it.value.length } ?: 0
        return "`".repeat(maxOf(2, maxRun) + 1)
    }

    fun formatReviewPrompt(comments: List<InlineDiffComment>): String {
        if (comments.isEmpty()) return ""
        val grouped = sortComments(comments).groupBy { it.path }
        val lines = mutableListOf("Please address the following inline diff review comments:")
        for ((path, fileComments) in grouped) {
            lines.add("")
            lines.add("### `$path`")
            for (c in fileComments) {
                lines.add("- ${formatPromptLocation(path, c)}:")
                if (c.codeSnippet.isNotEmpty() && c.side != InlineDiffSide.HUNK) {
                    val fence = safeBacktickFence(c.codeSnippet)
                    lines.add("  $fence")
                    lines.add("  ${c.codeSnippet}")
                    lines.add("  $fence")
                }
                c.comment.replace("\r\n", "\n").split('\n').forEach { nl ->
                    lines.add("  $nl")
                }
            }
        }
        return lines.joinToString("\n")
    }

    private fun formatPromptLocation(path: String, c: InlineDiffComment): String = when (c.side) {
        InlineDiffSide.HUNK -> when {
            !c.hunkHeader.isNullOrBlank() -> "**Hunk** (`${c.hunkHeader}`)"
            c.lineStart > 0 -> "**Hunk** (`$path:${c.lineStart}`)"
            else -> "**Hunk**"
        }
        InlineDiffSide.OLD -> if (c.lineStart > 0) {
            "**Old line ${c.lineStart}** (`$path:${c.lineStart}`, removed)"
        } else {
            "**Removed line**"
        }
        InlineDiffSide.NEW -> if (c.lineStart > 0) {
            "**Line ${c.lineStart}** (`$path:${c.lineStart}`)"
        } else {
            "**Line**"
        }
    }

    fun computeUncommittedSummary(gitStatus: GitStatusUi?): ChangesPillSummary {
        val seen = linkedMapOf<String, Pair<Int, Int>>()
        for (f in gitStatus?.files.orEmpty()) {
            val path = normalizeDiffPath(f.path)
            if (path.isEmpty()) continue
            val add = f.added.coerceAtLeast(0)
            val del = f.removed.coerceAtLeast(0)
            val prev = seen[path]
            seen[path] = if (prev == null) add to del else maxOf(prev.first, add) to maxOf(prev.second, del)
        }
        return ChangesPillSummary(
            scope = ChangesPillScope.UNCOMMITTED,
            fileCount = seen.size,
            added = seen.values.sumOf { it.first },
            removed = seen.values.sumOf { it.second },
            paths = seen.keys.toList(),
        )
    }

    private data class MutableFileDelta(var added: Int = 0, var removed: Int = 0, var hasDiff: Boolean = false)

    fun computeTurnEditSummary(
        items: List<TimelineItem>,
        cwd: String,
        gitStatus: GitStatusUi? = null,
    ): ChangesPillSummary {
        val lastUserIdx = items.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        val turnItems = if (lastUserIdx >= 0) items.subList(lastUserIdx + 1, items.size) else items
        val byPath = linkedMapOf<String, MutableFileDelta>()
        val gitLookup = gitStatus?.files.orEmpty().mapNotNull { f ->
            normalizeDiffPath(f.path, cwd).takeIf { it.isNotEmpty() }?.let { it to (f.added.coerceAtLeast(0) to f.removed.coerceAtLeast(0)) }
        }.toMap()

        for (item in turnItems) {
            if (item !is TimelineItem.Tool) continue
            val detail = item.detail.orEmpty()
            if (diffHeaderRegex.containsMatchIn(detail)) {
                collectUnifiedDiffDeltas(detail, cwd, byPath)
            } else if (isEditToolItem(item)) {
                extractTitleFilePath(item.title, cwd)?.let { p ->
                    byPath.getOrPut(p) { MutableFileDelta() }
                }
            }
        }

        var totalAdded = 0
        var totalRemoved = 0
        for ((p, delta) in byPath) {
            val fallback = if (!delta.hasDiff) gitLookup[p] else null
            totalAdded += fallback?.first ?: delta.added
            totalRemoved += fallback?.second ?: delta.removed
        }
        return ChangesPillSummary(
            scope = ChangesPillScope.TURN,
            fileCount = byPath.size,
            added = totalAdded,
            removed = totalRemoved,
            paths = byPath.keys.toList(),
        )
    }

    private fun isEditToolItem(item: TimelineItem.Tool): Boolean {
        val kindLow = item.kind?.lowercase().orEmpty()
        return kindLow == "edit" || kindLow == "write" || editToolTitleRegex.containsMatchIn(item.title)
    }

    private fun extractTitleFilePath(title: String, cwd: String): String? {
        val token = title.split(' ').lastOrNull { it.contains('/') || it.contains('.') } ?: return null
        val cleaned = token.trim('"', '\'', '`', ',', ')', '(')
        return normalizeDiffPath(cleaned, cwd).takeIf { it.isNotEmpty() }
    }

    private fun parseUnifiedHeaderPath(line: String, marker: String, stripPrefix: String): String {
        val raw = line.removePrefix(marker).substringBefore('\t').trim()
        if (raw.isEmpty() || raw == "/dev/null") return ""
        return if (raw.startsWith(stripPrefix)) raw.removePrefix(stripPrefix) else raw
    }

    private fun decrementHunkRem(rem: Int): Int =
        if (rem > 0 && rem != Int.MAX_VALUE) rem - 1 else rem

    private class DiffDeltaAccumulator(
        private val cwd: String,
        private val byPath: MutableMap<String, MutableFileDelta>,
    ) {
        private var curPath = ""
        private var curAdd = 0
        private var curDel = 0
        private var sawGitHeader = false
        private var inHeader = false
        private var oldRem = 0
        private var newRem = 0

        private val inHunk: Boolean
            get() = oldRem > 0 || newRem > 0

        fun flush() {
            val norm = normalizeDiffPath(curPath, cwd)
            if (norm.isNotEmpty()) {
                val entry = byPath.getOrPut(norm) { MutableFileDelta() }
                entry.added += curAdd
                entry.removed += curDel
                if (curAdd > 0 || curDel > 0) entry.hasDiff = true
            }
            curPath = ""
            curAdd = 0
            curDel = 0
        }

        fun feedAll(lines: List<String>) {
            for (idx in lines.indices) {
                feedLine(lines, idx)
            }
            flush()
        }

        private fun feedLine(lines: List<String>, idx: Int) {
            val line = lines[idx]
            if (isDiffFileBoundary(line)) {
                handleGitDiffHeader(line)
                return
            }
            val hunkEndsExactPair = oldRem == 1 && newRem == 1
            if (inHunk && !hunkEndsExactPair && isDiffFileHeaderTransition(lines, idx)) {
                resetHunkState()
            }
            if (isDiffHunkHeader(line)) {
                handleHunkHeader(line)
                return
            }
            if (!inHunk && handleOutsideHunkHeader(line)) return
            consumeBodyLine(line)
        }

        private fun resetHunkState() {
            oldRem = 0
            newRem = 0
            sawGitHeader = false
            inHeader = false
        }

        private fun handleGitDiffHeader(line: String) {
            flush()
            oldRem = 0
            newRem = 0
            curPath = parseDiffFileBoundaryPath(line)
            sawGitHeader = true
            inHeader = true
        }

        private fun handleHunkHeader(line: String) {
            val counts = parseDiffHunkCounts(line)
            oldRem = counts?.first ?: Int.MAX_VALUE
            newRem = counts?.second ?: Int.MAX_VALUE
            sawGitHeader = false
            inHeader = false
        }

        private fun handleOutsideHunkHeader(line: String): Boolean = when {
            line.startsWith("rename to ") || line.startsWith("copy to ") -> {
                val dest = line.substringAfter(" to ").trim()
                if (dest.isNotEmpty()) curPath = dest
                true
            }
            line.startsWith("--- ") -> {
                handleMinusHeader(line)
                true
            }
            line.startsWith("+++ ") -> {
                handlePlusHeader(line)
                true
            }
            else -> false
        }

        private fun handleMinusHeader(line: String) {
            val cand = parseUnifiedHeaderPath(line, "--- ", "a/")
            if (sawGitHeader) {
                if (curPath.isEmpty() && cand.isNotEmpty()) curPath = cand
            } else {
                flush()
                curPath = cand
            }
            inHeader = true
        }

        private fun handlePlusHeader(line: String) {
            val cand = parseUnifiedHeaderPath(line, "+++ ", "b/")
            if (sawGitHeader) {
                if (curPath.isEmpty() && cand.isNotEmpty()) curPath = cand
                sawGitHeader = false
            } else {
                if (!inHeader) flush()
                if (cand.isNotEmpty()) curPath = cand
            }
            inHeader = false
        }

        private fun consumeBodyLine(line: String) {
            when {
                line.startsWith("+") -> {
                    newRem = decrementHunkRem(newRem)
                    if (curPath.isNotEmpty()) curAdd += 1
                }
                line.startsWith("-") -> {
                    oldRem = decrementHunkRem(oldRem)
                    if (curPath.isNotEmpty()) curDel += 1
                }
                inHunk && (line.startsWith(" ") || (line.isEmpty() && oldRem > 0 && newRem > 0)) -> {
                    oldRem = decrementHunkRem(oldRem)
                    newRem = decrementHunkRem(newRem)
                }
            }
        }
    }

    private fun collectUnifiedDiffDeltas(
        detail: String,
        cwd: String,
        byPath: MutableMap<String, MutableFileDelta>,
    ) {
        val lines = detail.split('\n').map { it.removeSuffix("\r") }
        DiffDeltaAccumulator(cwd, byPath).feedAll(lines)
    }

    fun resolveActiveSummaries(
        items: List<TimelineItem>,
        cwd: String,
        gitStatus: GitStatusUi?,
        reviewState: InlineDiffReviewState,
    ): ResolvedChangesSummaries {
        val turn = computeTurnEditSummary(items, cwd, gitStatus)
        val uncommitted = computeUncommittedSummary(gitStatus)
        val scope = when {
            !reviewState.userPickedScope ->
                if (uncommitted.fileCount > 0) ChangesPillScope.UNCOMMITTED
                else if (turn.fileCount > 0) ChangesPillScope.TURN
                else ChangesPillScope.UNCOMMITTED
            reviewState.preferredScope == ChangesPillScope.TURN && turn.fileCount == 0 && uncommitted.fileCount > 0 ->
                ChangesPillScope.UNCOMMITTED
            reviewState.preferredScope == ChangesPillScope.UNCOMMITTED && uncommitted.fileCount == 0 && turn.fileCount > 0 ->
                ChangesPillScope.TURN
            else -> reviewState.preferredScope
        }
        return ResolvedChangesSummaries(
            active = if (scope == ChangesPillScope.TURN) turn else uncommitted,
            turn = turn,
            uncommitted = uncommitted,
        )
    }
}
