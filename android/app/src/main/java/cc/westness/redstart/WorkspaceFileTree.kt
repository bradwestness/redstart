package cc.westness.redstart

/**
 * Pure, UI-agnostic tree builder and flattener for the Workspace -> Files explorer.
 *
 * Mirrors the Web UI's folder tree behavior:
 * - Folders sorted first (case-insensitive alphabetical), then files.
 * - Single-child directory-only chains are compacted into a single row (e.g. `cc/westness/redstart`).
 * - Git status badges propagate up to ancestor directories as a dirty indicator.
 */
sealed interface FileTreeNode {
    val name: String
    val path: String

    data class Directory(
        override val name: String,
        override val path: String,
        val dirs: List<Directory>,
        val files: List<File>,
        val fileCount: Int,
    ) : FileTreeNode

    data class File(
        override val name: String,
        override val path: String,
        val nested: List<File> = emptyList(),
    ) : FileTreeNode
}

sealed interface FlattenedTreeRow {
    val key: String
    val depth: Int
    val name: String
    val path: String

    data class DirectoryRow(
        override val key: String,
        override val depth: Int,
        override val name: String,
        override val path: String,
        val isExpanded: Boolean,
        val fileCount: Int,
        val hasGitChanges: Boolean,
    ) : FlattenedTreeRow

    data class FileRow(
        override val key: String,
        override val depth: Int,
        override val name: String,
        override val path: String,
        val gitStatus: String?,
        val hasNestedChildren: Boolean = false,
        val nestedCount: Int = 0,
        val isNestedExpanded: Boolean = false,
        val isNestedChild: Boolean = false,
    ) : FlattenedTreeRow
}

object WorkspaceFileTree {
    private class MutableDir(
        val name: String,
        val path: String,
        val dirs: LinkedHashMap<String, MutableDir> = LinkedHashMap(),
        val files: MutableList<FileTreeNode.File> = mutableListOf(),
    )

    fun build(
        paths: List<String>,
        nestedChildren: Map<String, List<String>> = emptyMap(),
        compactFolders: Boolean = true,
    ): FileTreeNode.Directory {
        val root = MutableDir(name = "", path = "")
        for (raw in paths) {
            val norm = raw.replace('\\', '/').trimStart('/')
            if (norm.isBlank()) continue
            val parts = norm.split('/').filter { it.isNotEmpty() }
            if (parts.isEmpty()) continue
            var cursor = root
            for (i in 0 until parts.lastIndex) {
                val seg = parts[i]
                val nextPath = if (cursor.path.isEmpty()) seg else "${cursor.path}/$seg"
                cursor = cursor.dirs.getOrPut(seg) { MutableDir(name = seg, path = nextPath) }
            }
            cursor.files.add(FileTreeNode.File(name = parts.last(), path = norm))
        }
        return finalize(root, isRoot = true, nestedChildren = nestedChildren, compactFolders = compactFolders)
    }

    private fun collectNestedChildren(
        parentPath: String,
        rawChildren: List<String>,
        byPath: Map<String, FileTreeNode.File>,
        claimed: MutableSet<String>,
        existingParents: Set<String>,
    ): List<FileTreeNode.File> {
        val matched = rawChildren.mapNotNull { childPath ->
            val eligible = childPath != parentPath &&
                childPath !in claimed &&
                childPath !in existingParents
            if (eligible) byPath[childPath] else null
        }
        matched.forEach { claimed.add(it.path) }
        return matched.sortedBy { it.name.lowercase() }
    }

    private fun nestDirectoryFiles(
        files: List<FileTreeNode.File>,
        nestedChildren: Map<String, List<String>>,
    ): List<FileTreeNode.File> {
        if (nestedChildren.isEmpty() || files.size < 2) return files
        val byPath = files.associateBy { it.path }
        val claimed = HashSet<String>()
        val childrenByParent = HashMap<String, List<FileTreeNode.File>>()
        for (parent in files) {
            if (parent.path in claimed) continue
            val rawChildren = nestedChildren[parent.path].orEmpty()
            if (rawChildren.isEmpty()) continue
            val matched = collectNestedChildren(parent.path, rawChildren, byPath, claimed, childrenByParent.keys)
            if (matched.isNotEmpty()) childrenByParent[parent.path] = matched
        }
        if (claimed.isEmpty()) return files
        return files
            .filterNot { it.path in claimed }
            .map { f -> childrenByParent[f.path]?.let { f.copy(nested = it) } ?: f }
    }

    private fun finalize(
        dir: MutableDir,
        isRoot: Boolean,
        nestedChildren: Map<String, List<String>>,
        compactFolders: Boolean,
    ): FileTreeNode.Directory {
        val sortedDirs = dir.dirs.values
            .sortedBy { it.name.lowercase() }
            .map { finalize(it, isRoot = false, nestedChildren = nestedChildren, compactFolders = compactFolders) }
        val sortedFiles = dir.files.sortedBy { it.name.lowercase() }
        val count = sortedFiles.size + sortedDirs.sumOf { it.fileCount }
        val nestedFiles = nestDirectoryFiles(sortedFiles, nestedChildren)
        val node = FileTreeNode.Directory(
            name = dir.name,
            path = dir.path,
            dirs = sortedDirs,
            files = nestedFiles,
            fileCount = count,
        )
        return if (compactFolders && !isRoot && node.files.isEmpty() && node.dirs.size == 1) {
            val only = node.dirs.first()
            FileTreeNode.Directory(
                name = "${node.name}/${only.name}",
                path = only.path,
                dirs = only.dirs,
                files = only.files,
                fileCount = only.fileCount,
            )
        } else {
            node
        }
    }

    fun collectAllDirPaths(root: FileTreeNode.Directory): Set<String> {
        val out = LinkedHashSet<String>()
        fun walk(node: FileTreeNode.Directory) {
            for (d in node.dirs) {
                out.add(d.path)
                walk(d)
            }
        }
        walk(root)
        return out
    }

    @Suppress("LongParameterList")
    fun flatten(
        root: FileTreeNode.Directory,
        expandedDirs: Set<String>,
        expandAll: Boolean,
        gitStatusByPath: Map<String, String> = emptyMap(),
        expandedNestedFiles: Set<String> = emptySet(),
        nestedExpandDefault: Boolean = false,
        collapsedNestedFiles: Set<String> = emptySet(),
    ): List<FlattenedTreeRow> {
        val dirtyDirs = HashSet<String>()
        for (rawPath in gitStatusByPath.keys) {
            val norm = rawPath.replace('\\', '/').trimStart('/')
            val parts = norm.split('/')
            var acc = ""
            for (i in 0 until parts.lastIndex) {
                acc = if (acc.isEmpty()) parts[i] else "$acc/${parts[i]}"
                dirtyDirs.add(acc)
            }
        }

        val rows = ArrayList<FlattenedTreeRow>()
        fun append(node: FileTreeNode.Directory, depth: Int) {
            for (dir in node.dirs) {
                val expanded = expandAll || dir.path in expandedDirs
                rows.add(
                    FlattenedTreeRow.DirectoryRow(
                        key = "d:${dir.path}",
                        depth = depth,
                        name = dir.name,
                        path = dir.path,
                        isExpanded = expanded,
                        fileCount = dir.fileCount,
                        hasGitChanges = dir.path in dirtyDirs,
                    ),
                )
                if (expanded) {
                    append(dir, depth + 1)
                }
            }
            for (file in node.files) {
                val hasNested = file.nested.isNotEmpty()
                val nestedExpanded = hasNested && (
                    expandAll ||
                        if (nestedExpandDefault) file.path !in collapsedNestedFiles else file.path in expandedNestedFiles
                    )
                rows.add(
                    FlattenedTreeRow.FileRow(
                        key = "f:${file.path}",
                        depth = depth,
                        name = file.name,
                        path = file.path,
                        gitStatus = gitStatusByPath[file.path],
                        hasNestedChildren = hasNested,
                        nestedCount = file.nested.size,
                        isNestedExpanded = nestedExpanded,
                        isNestedChild = false,
                    ),
                )
                if (nestedExpanded) {
                    for (child in file.nested) {
                        rows.add(
                            FlattenedTreeRow.FileRow(
                                key = "fn:${file.path}:${child.path}",
                                depth = depth + 1,
                                name = child.name,
                                path = child.path,
                                gitStatus = gitStatusByPath[child.path],
                                isNestedChild = true,
                            ),
                        )
                    }
                }
            }
        }
        append(root, 0)
        return rows
    }
}
