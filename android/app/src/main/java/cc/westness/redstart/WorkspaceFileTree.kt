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
    ) : FlattenedTreeRow
}

object WorkspaceFileTree {
    private class MutableDir(
        val name: String,
        val path: String,
        val dirs: LinkedHashMap<String, MutableDir> = LinkedHashMap(),
        val files: MutableList<FileTreeNode.File> = mutableListOf(),
    )

    fun build(paths: List<String>): FileTreeNode.Directory {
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
        return finalize(root, isRoot = true)
    }

    private fun finalize(dir: MutableDir, isRoot: Boolean): FileTreeNode.Directory {
        val sortedDirs = dir.dirs.values
            .sortedBy { it.name.lowercase() }
            .map { finalize(it, isRoot = false) }
        val sortedFiles = dir.files.sortedBy { it.name.lowercase() }
        val count = sortedFiles.size + sortedDirs.sumOf { it.fileCount }
        val node = FileTreeNode.Directory(
            name = dir.name,
            path = dir.path,
            dirs = sortedDirs,
            files = sortedFiles,
            fileCount = count,
        )
        return if (!isRoot && node.files.isEmpty() && node.dirs.size == 1) {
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

    fun flatten(
        root: FileTreeNode.Directory,
        expandedDirs: Set<String>,
        expandAll: Boolean,
        gitStatusByPath: Map<String, String> = emptyMap(),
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
                rows.add(
                    FlattenedTreeRow.FileRow(
                        key = "f:${file.path}",
                        depth = depth,
                        name = file.name,
                        path = file.path,
                        gitStatus = gitStatusByPath[file.path],
                    ),
                )
            }
        }
        append(root, 0)
        return rows
    }
}
