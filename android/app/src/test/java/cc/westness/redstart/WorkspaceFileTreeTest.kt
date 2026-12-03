package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WorkspaceFileTreeTest {
    @Test
    fun sortsFoldersBeforeFilesCaseInsensitively() {
        val tree = WorkspaceFileTree.build(
            listOf(
                "README.md",
                "crates/redstart-server/src/web.rs",
                "Cargo.toml",
                "android/build.gradle.kts",
            ),
        )
        assertEquals(listOf("android", "crates/redstart-server/src"), tree.dirs.map { it.name })
        assertEquals(listOf("Cargo.toml", "README.md"), tree.files.map { it.name })
        assertEquals(4, tree.fileCount)
    }

    @Test
    fun compactsSingleChildDirectoryChains() {
        val tree = WorkspaceFileTree.build(
            listOf(
                "android/app/src/main/java/cc/westness/redstart/MainActivity.kt",
                "android/app/src/main/java/cc/westness/redstart/WorkspaceFileTree.kt",
            ),
        )
        assertEquals(1, tree.dirs.size)
        val compacted = tree.dirs.first()
        assertEquals("android/app/src/main/java/cc/westness/redstart", compacted.name)
        assertEquals("android/app/src/main/java/cc/westness/redstart", compacted.path)
        assertEquals(2, compacted.fileCount)
    }

    @Test
    fun flattenRespectsCollapsedAndExpandedAndPropagatesGitDirty() {
        val tree = WorkspaceFileTree.build(
            listOf(
                "README.md",
                "src/main.rs",
                "src/sub/util.rs",
            ),
        )
        val gitStatuses = mapOf("src/sub/util.rs" to "M")

        val collapsed = WorkspaceFileTree.flatten(
            root = tree,
            expandedDirs = emptySet(),
            expandAll = false,
            gitStatusByPath = gitStatuses,
        )
        assertEquals(2, collapsed.size)
        val srcRow = collapsed[0] as FlattenedTreeRow.DirectoryRow
        assertEquals("src", srcRow.name)
        assertFalse(srcRow.isExpanded)
        assertTrue(srcRow.hasGitChanges)
        assertEquals(2, srcRow.fileCount)
        assertEquals("README.md", (collapsed[1] as FlattenedTreeRow.FileRow).name)

        val expandedAll = WorkspaceFileTree.flatten(
            root = tree,
            expandedDirs = emptySet(),
            expandAll = true,
            gitStatusByPath = gitStatuses,
        )
        assertEquals(5, expandedAll.size)
        val utilRow = expandedAll[2] as FlattenedTreeRow.FileRow
        assertEquals("util.rs", utilRow.name)
        assertEquals(2, utilRow.depth)
        assertEquals("M", utilRow.gitStatus)
    }
}
