package cc.westness.redstart

internal data class GitChangeSection(
    val key: String,
    val label: String,
    val files: List<GitFileChangeUi>,
)

internal sealed interface ChangedTreeRow {
    val key: String
    val depth: Int

    data class DirRow(
        override val key: String,
        override val depth: Int,
        val dirKey: String,
        val name: String,
        val path: String,
        val isExpanded: Boolean,
    ) : ChangedTreeRow

    data class FileRow(
        override val key: String,
        override val depth: Int,
        val leafName: String,
        val file: GitFileChangeUi,
        val displayStatus: String,
    ) : ChangedTreeRow
}

internal fun filterGitChanges(files: List<GitFileChangeUi>, query: String): List<GitFileChangeUi> {
    val q = query.trim().lowercase()
    if (q.isEmpty()) return files
    return files.filter { f ->
        f.path.lowercase().contains(q) || (f.oldPath?.lowercase()?.contains(q) == true)
    }
}

internal fun isSecondaryGitChange(file: GitFileChangeUi): Boolean = file.generated || file.vendored

private fun secondarySectionLabel(secondary: List<GitFileChangeUi>): String {
    val hasGen = secondary.any { it.generated }
    val hasVendor = secondary.any { it.vendored }
    return when {
        hasGen && hasVendor -> "Generated & Vendored"
        hasVendor -> "Vendored"
        else -> "Generated"
    }
}

private fun buildPrimaryChangeSections(primary: List<GitFileChangeUi>): List<GitChangeSection> {
    if (primary.isEmpty()) return emptyList()
    val staged = ArrayList<GitFileChangeUi>()
    val unstaged = ArrayList<GitFileChangeUi>()
    for (file in primary) {
        val hasIndex = !file.indexStatus.isNullOrBlank() || (file.staged && file.status != "??")
        val hasWorktree = !file.worktreeStatus.isNullOrBlank() || !hasIndex
        if (hasIndex) staged.add(file)
        if (hasWorktree) unstaged.add(file)
    }
    return if (staged.isNotEmpty() && unstaged.isNotEmpty()) {
        listOf(
            GitChangeSection(key = "staged", label = "Staged", files = staged),
            GitChangeSection(key = "unstaged", label = "Changes", files = unstaged),
        )
    } else {
        listOf(GitChangeSection(key = "all", label = "Changes", files = primary))
    }
}

/**
 * Splits changed files into Staged and Unstaged sections when both kinds exist; otherwise keeps
 * a single ungrouped section. Files marked `linguist-generated` or `linguist-vendored` in
 * `.gitattributes` are placed in a dedicated collapsed section so primary changes stay focused.
 */
internal fun groupGitChangeSections(files: List<GitFileChangeUi>): List<GitChangeSection> {
    val (secondary, primary) = files.partition(::isSecondaryGitChange)
    val sections = ArrayList<GitChangeSection>(3)
    sections.addAll(buildPrimaryChangeSections(primary))
    if (secondary.isNotEmpty()) {
        sections.add(GitChangeSection(key = "generated", label = secondarySectionLabel(secondary), files = secondary))
    }
    return sections
}

internal fun isGitFileStagedOnly(file: GitFileChangeUi): Boolean =
    (!file.indexStatus.isNullOrBlank() || file.staged) &&
        file.worktreeStatus.isNullOrBlank() &&
        file.status != "??"

internal fun isChangeSectionStaged(section: GitChangeSection): Boolean =
    section.key == "staged" ||
        ((section.key == "all" || section.key == "generated") &&
            section.files.isNotEmpty() &&
            section.files.all(::isGitFileStagedOnly))

internal fun isChangeRowStaged(file: GitFileChangeUi, sectionKey: String): Boolean =
    sectionKey == "staged" ||
        ((sectionKey == "all" || sectionKey == "generated") && isGitFileStagedOnly(file))

internal fun statusForChangeSection(file: GitFileChangeUi, sectionKey: String): String = when (sectionKey) {
    "staged" -> file.indexStatus ?: file.status
    "unstaged" -> file.worktreeStatus ?: file.status
    else -> file.status
}

/** Resolves Prev/Next file navigation context for a single working-tree diff. */
internal fun resolveDiffNav(currentPath: String, files: List<GitFileChangeUi>): DiffNavUi? {
    val ordered = files.map { it.path }.distinct()
    if (ordered.size < 2) return null
    val norm = currentPath.replace('\\', '/')
    val idx = ordered.indexOfFirst { it.replace('\\', '/') == norm }
    if (idx < 0) return null
    return DiffNavUi(
        index = idx,
        total = ordered.size,
        prevPath = ordered.getOrNull(idx - 1),
        nextPath = ordered.getOrNull(idx + 1),
    )
}

/** Builds a single-child-compacted folder tree for a Changes section. */
internal fun flattenChangedFilesTree(
    files: List<GitFileChangeUi>,
    collapsedDirs: Set<String>,
    expandAll: Boolean,
    sectionKey: String,
): List<ChangedTreeRow> {
    val byNormPath = LinkedHashMap<String, GitFileChangeUi>(files.size)
    val paths = ArrayList<String>(files.size)
    for (f in files) {
        val norm = f.path.replace('\\', '/').trimStart('/')
        if (norm.isNotEmpty() && !byNormPath.containsKey(norm)) {
            byNormPath[norm] = f
            paths.add(norm)
        }
    }
    val tree = WorkspaceFileTree.build(paths)
    val rows = ArrayList<ChangedTreeRow>()
    fun walk(dir: FileTreeNode.Directory, depth: Int) {
        for (child in dir.dirs) {
            val dirKey = "$sectionKey:${child.path}"
            val expanded = expandAll || dirKey !in collapsedDirs
            rows.add(
                ChangedTreeRow.DirRow(
                    key = "cd:$dirKey",
                    depth = depth,
                    dirKey = dirKey,
                    name = child.name,
                    path = child.path,
                    isExpanded = expanded,
                ),
            )
            if (expanded) walk(child, depth + 1)
        }
        for (fileNode in dir.files) {
            val item = byNormPath[fileNode.path] ?: continue
            rows.add(
                ChangedTreeRow.FileRow(
                    key = "cf:$sectionKey:${item.path}:${item.status}",
                    depth = depth,
                    leafName = fileNode.name,
                    file = item,
                    displayStatus = statusForChangeSection(item, sectionKey),
                ),
            )
        }
    }
    walk(tree, 0)
    return rows
}
