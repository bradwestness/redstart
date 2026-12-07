package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

class GitVisualsTest {
    @Test
    fun classifiesGitStatusesAndLabels() {
        assertEquals(GitChangeKind.ADDED, classifyGitStatus("??"))
        assertEquals("Untracked", gitStatusLabel("??"))
        assertEquals(GitChangeKind.ADDED, classifyGitStatus("A"))
        assertEquals(GitChangeKind.DELETED, classifyGitStatus("D"))
        assertEquals(GitChangeKind.RENAMED, classifyGitStatus("R"))
        assertEquals(GitChangeKind.RENAMED, classifyGitStatus("RM"))
        assertEquals(GitChangeKind.MODIFIED, classifyGitStatus("M"))
        assertEquals(GitChangeKind.MODIFIED, classifyGitStatus("MM"))
        assertEquals(GitChangeKind.CLEAN, classifyGitStatus(null))
        assertEquals(GitChangeKind.CLEAN, classifyGitStatus(""))
    }

    @Test
    fun splitsLeadingPathsPreservingFileName() {
        val (dir, name) = splitLeadingPath("android/app/src/main/java/cc/westness/redstart/MainActivity.kt")
        assertEquals("android/app/src/main/java/cc/westness/redstart", dir)
        assertEquals("MainActivity.kt", name)

        val (rootDir, rootName) = splitLeadingPath("README.md")
        assertNull(rootDir)
        assertEquals("README.md", rootName)

        val (winDir, winName) = splitLeadingPath("src\\nested\\lib.rs")
        assertEquals("src/nested", winDir)
        assertEquals("lib.rs", winName)
    }

    @Test
    fun computesFiveBlockDiffstatProportions() {
        assertEquals(Triple(0, 0, 5), diffstatFiveBlocks(0, 0))
        assertEquals(Triple(5, 0, 0), diffstatFiveBlocks(42, 0))
        assertEquals(Triple(0, 5, 0), diffstatFiveBlocks(0, 17))
        assertEquals(Triple(1, 4, 0), diffstatFiveBlocks(1, 99))
        assertEquals(Triple(4, 1, 0), diffstatFiveBlocks(99, 1))
        assertEquals(Triple(3, 2, 0), diffstatFiveBlocks(50, 50))
    }

    @Test
    fun infersToolDiffStatusFromDiffPayload() {
        assertEquals("A", inferToolDiffStatus(5, 0, "--- /dev/null\n+++ b/new.kt\n+fun a()"))
        assertEquals("D", inferToolDiffStatus(0, 5, "--- a/old.kt\n+++ /dev/null\n-fun a()"))
        assertEquals("M", inferToolDiffStatus(3, 2, "--- a/f.kt\n+++ b/f.kt\n-a\n+b"))
    }

    @Test
    fun parsesDiffBoundariesWithSpaceBAndRenameCopyHeaders() {
        assertEquals(
            "docs/part b/spec.md",
            parseDiffFileBoundaryPath("diff --git a/docs/part b/spec.md b/docs/part b/spec.md"),
        )
        assertEquals(
            "CHANGELOG.md",
            parseDiffFileBoundaryPath("diff --git CHANGELOG.md CHANGELOG.md"),
        )

        val raw = listOf(
            "diff --git a/docs/part b/spec.md b/docs/part b/spec.md",
            "dissimilarity index 80%",
            "index 111..222 100644",
            "--- a/docs/part b/spec.md",
            "+++ b/docs/part b/spec.md",
            "@@ -1 +1,2 @@",
            " hello",
            "+world",
            "diff --git a/docs/part b/old.md b/docs/part b/new.md",
            "similarity index 100%",
            "rename from docs/part b/old.md",
            "rename to docs/part b/new.md",
            "diff --git a/docs/part b/src.md b/docs/part b/copy.md",
            "similarity index 92%",
            "copy from docs/part b/src.md",
            "copy to docs/part b/copy.md",
            "index 333..444 100644",
            "--- a/docs/part b/src.md",
            "+++ b/docs/part b/copy.md",
            "@@ -1 +1,2 @@",
            " base",
            "+copied",
        ).joinToString("\n")

        val sections = splitUnifiedDiffByFile(raw)
        assertEquals(3, sections.size)
        assertEquals("docs/part b/spec.md", sections[0].path)
        assertFalse(sections[0].patch.contains("dissimilarity index"))
        assertEquals("docs/part b/new.md", sections[1].path)
        assertEquals("", sections[1].patch)
        assertEquals("docs/part b/copy.md", sections[2].path)
        assertFalse(sections[2].patch.contains("copy from "))
        assertFalse(sections[2].patch.contains("copy to "))
    }
}
