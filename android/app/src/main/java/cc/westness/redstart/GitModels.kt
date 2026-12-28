package cc.westness.redstart

data class GitFileChangeUi(
    val path: String,
    val status: String,
    val staged: Boolean,
    val added: Int,
    val removed: Int,
    val binary: Boolean = false,
    val generated: Boolean = false,
    val vendored: Boolean = false,
    val oldPath: String? = null,
    val indexStatus: String? = null,
    val worktreeStatus: String? = null,
)

data class WorkspaceFilesUi(
    val files: List<String>,
    val truncated: Boolean = false,
    val nestedChildren: Map<String, List<String>> = emptyMap(),
    val compactFolders: Boolean = true,
    val nestedExpandDefault: Boolean = false,
    val excludedCount: Int = 0,
)

data class WorkspaceFilesMetaUi(
    val compactFolders: Boolean = true,
    val nestedExpandDefault: Boolean = false,
    val excludedCount: Int = 0,
    val includeExcluded: Boolean = false,
)

data class GitStatusUi(
    val isRepo: Boolean = false,
    val branch: String? = null,
    val ahead: Int = 0,
    val behind: Int = 0,
    val files: List<GitFileChangeUi> = emptyList(),
)

data class CommitFileStatUi(
    val path: String,
    val added: Int,
    val removed: Int,
    val binary: Boolean,
    val status: String? = null,
    val oldPath: String? = null,
)

data class CommitDetailUi(
    val hash: String,
    val shortHash: String,
    val parents: List<String>,
    val author: String,
    val authorEmail: String,
    val timestamp: Long,
    val subject: String,
    val body: String,
    val files: List<CommitFileStatUi>,
)

data class GitAllChangesUi(
    val mode: String,
    val baseRef: String?,
    val headRef: String?,
    val files: List<CommitFileStatUi>,
    val filterPaths: List<String>? = null,
) {
    val isTurnFiltered: Boolean
        get() = mode == "working" && !filterPaths.isNullOrEmpty()

    fun visibleFiles(): List<CommitFileStatUi> = filterCommitFileStats(
        files = files,
        filterPaths = filterPaths.takeIf { isTurnFiltered },
    )
}

internal data class DiffNavUi(
    val index: Int,
    val total: Int,
    val prevPath: String?,
    val nextPath: String?,
)
