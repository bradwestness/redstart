package cc.westness.redstart

data class WorktreeInfoUi(
    val path: String,
    val mainRepoPath: String,
    val branch: String?,
    val headSha: String,
    val isMain: Boolean,
    val isManaged: Boolean,
    val isDirty: Boolean,
    val isMerged: Boolean,
    val baseRef: String?,
    val ahead: Int,
    val behind: Int,
    val locked: Boolean,
    val prunable: Boolean,
)

data class WorktreeListResultUi(
    val isRepo: Boolean,
    val mainRepoPath: String?,
    val defaultBaseRef: String?,
    val worktrees: List<WorktreeInfoUi>,
)

data class WorktreeCleanupResultUi(
    val removedPath: String,
    val mainRepoPath: String,
    val deletedBranch: String?,
    val pruned: Boolean,
    val branchDeleteWarning: String? = null,
)

enum class WorktreeStatusTone {
    MERGED,
    DIRTY,
    ACTIVE,
}

data class WorktreeStatusBadge(
    val label: String,
    val tone: WorktreeStatusTone,
)

internal object WorktreeLogic {
    fun normalizePath(raw: String?): String =
        (raw ?: "").trim().replace('\\', '/').trimEnd('/')

    fun findWorktreeForCwd(worktrees: List<WorktreeInfoUi>, cwd: String?): WorktreeInfoUi? {
        val norm = normalizePath(cwd)
        if (norm.isEmpty()) return null
        val exact = worktrees.firstOrNull { !it.isMain && normalizePath(it.path) == norm }
        if (exact != null) return exact
        return worktrees.firstOrNull { wt ->
            val wtNorm = normalizePath(wt.path)
            !wt.isMain && wtNorm.isNotEmpty() && norm.startsWith("$wtNorm/")
        }
    }

    fun formatStatus(wt: WorktreeInfoUi): WorktreeStatusBadge = when {
        wt.isDirty -> WorktreeStatusBadge("Dirty", WorktreeStatusTone.DIRTY)
        wt.isMerged -> WorktreeStatusBadge("Merged", WorktreeStatusTone.MERGED)
        wt.ahead > 0 -> WorktreeStatusBadge("+${wt.ahead}", WorktreeStatusTone.ACTIVE)
        else -> WorktreeStatusBadge("Worktree", WorktreeStatusTone.ACTIVE)
    }
}
