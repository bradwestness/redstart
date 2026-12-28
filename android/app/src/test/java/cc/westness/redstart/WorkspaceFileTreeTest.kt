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

    @Test
    fun nestsSiblingFilesUnderParentAndExpandsOnDemandOrSearch() {
        val tree = WorkspaceFileTree.build(
            paths = listOf(
                "src/App.cs.v.md",
                "src/App.g.cs",
                "src/App.Extra.g.cs",
                "README.md",
            ),
            nestedChildren = mapOf(
                "src/App.cs.v.md" to listOf("src/App.g.cs", "src/App.Extra.g.cs"),
            ),
        )
        assertEquals(4, tree.fileCount)
        val srcDir = tree.dirs.single()
        assertEquals(3, srcDir.fileCount)
        assertEquals(1, srcDir.files.size)
        assertEquals("src/App.cs.v.md", srcDir.files.single().path)
        assertEquals(
            listOf("src/App.Extra.g.cs", "src/App.g.cs"),
            srcDir.files.single().nested.map { it.path },
        )

        val collapsed = WorkspaceFileTree.flatten(
            root = tree,
            expandedDirs = setOf("src"),
            expandAll = false,
            expandedNestedFiles = emptySet(),
        )
        val collapsedFiles = collapsed.filterIsInstance<FlattenedTreeRow.FileRow>()
        assertEquals(listOf("src/App.cs.v.md", "README.md"), collapsedFiles.map { it.path })
        assertTrue(collapsedFiles.first().hasNestedChildren)
        assertEquals(2, collapsedFiles.first().nestedCount)
        assertFalse(collapsedFiles.first().isNestedExpanded)

        val expanded = WorkspaceFileTree.flatten(
            root = tree,
            expandedDirs = setOf("src"),
            expandAll = false,
            expandedNestedFiles = setOf("src/App.cs.v.md"),
        )
        val expandedFiles = expanded.filterIsInstance<FlattenedTreeRow.FileRow>()
        assertEquals(
            listOf("src/App.cs.v.md", "src/App.Extra.g.cs", "src/App.g.cs", "README.md"),
            expandedFiles.map { it.path },
        )
        assertTrue(expandedFiles[0].isNestedExpanded)
        assertTrue(expandedFiles[1].isNestedChild)
        assertEquals(2, expandedFiles[1].depth)
    }

    @Test
    fun groupsLinguistGeneratedFilesIntoDedicatedGeneratedSection() {
        val sections = groupGitChangeSections(
            listOf(
                GitFileChangeUi(
                    path = "plates/std/math.trn.v.md",
                    status = "M",
                    staged = false,
                    added = 5,
                    removed = 1,
                    generated = false,
                ),
                GitFileChangeUi(
                    path = "plates/std/.trn/math.trn",
                    status = "M",
                    staged = false,
                    added = 12,
                    removed = 4,
                    generated = true,
                ),
            ),
        )
        assertEquals(listOf("all", "generated"), sections.map { it.key })
        assertEquals(listOf("plates/std/math.trn.v.md"), sections[0].files.map { it.path })
        assertEquals(listOf("plates/std/.trn/math.trn"), sections[1].files.map { it.path })
        assertTrue("generated" in GitChangesTabState().collapsedSections)
    }

    @Test
    fun respectsCompactFoldersFalseNestedExpandDefaultAndVendoredGrouping() {
        val uncompacted = WorkspaceFileTree.build(
            paths = listOf("a/b/c/file.rs"),
            compactFolders = false,
        )
        assertEquals(listOf("a"), uncompacted.dirs.map { it.name })
        assertEquals(listOf("b"), uncompacted.dirs.single().dirs.map { it.name })

        val nestedTree = WorkspaceFileTree.build(
            paths = listOf("src/App.cs.v.md", "src/App.g.cs"),
            nestedChildren = mapOf("src/App.cs.v.md" to listOf("src/App.g.cs")),
        )
        val expandedByDefault = WorkspaceFileTree.flatten(
            root = nestedTree,
            expandedDirs = setOf("src"),
            expandAll = false,
            nestedExpandDefault = true,
        ).filterIsInstance<FlattenedTreeRow.FileRow>()
        assertEquals(listOf("src/App.cs.v.md", "src/App.g.cs"), expandedByDefault.map { it.path })

        val collapsedManually = WorkspaceFileTree.flatten(
            root = nestedTree,
            expandedDirs = setOf("src"),
            expandAll = false,
            nestedExpandDefault = true,
            collapsedNestedFiles = setOf("src/App.cs.v.md"),
        ).filterIsInstance<FlattenedTreeRow.FileRow>()
        assertEquals(listOf("src/App.cs.v.md"), collapsedManually.map { it.path })

        val vendoredSections = groupGitChangeSections(
            listOf(
                GitFileChangeUi(path = "src/app.kt", status = "M", staged = false, added = 1, removed = 0),
                GitFileChangeUi(path = "vendor/lib.js", status = "M", staged = false, added = 5, removed = 0, vendored = true),
            ),
        )
        assertEquals(listOf("Changes", "Vendored"), vendoredSections.map { it.label })
    }
}
