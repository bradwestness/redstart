package cc.westness.redstart

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class GitChangesPhase2Test {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()
    private fun file(
        path: String,
        status: String = "M",
        staged: Boolean = false,
        indexStatus: String? = null,
        worktreeStatus: String? = "M",
        oldPath: String? = null,
    ) = GitFileChangeUi(
        path = path,
        status = status,
        staged = staged,
        added = 3,
        removed = 1,
        oldPath = oldPath,
        indexStatus = indexStatus,
        worktreeStatus = worktreeStatus,
    )

    @Test
    fun groupsStagedAndUnstagedSectionsAndFiltersByOldPath() {
        val unstagedOnly = listOf(file("src/a.kt"), file("src/b.kt"))
        val single = groupGitChangeSections(unstagedOnly)
        assertEquals(1, single.size)
        assertEquals("all", single[0].key)

        val mixed = listOf(
            file("src/staged.kt", status = "A", staged = true, indexStatus = "A", worktreeStatus = null),
            file("src/both.kt", status = "MM", staged = true, indexStatus = "M", worktreeStatus = "M"),
            file("src/renamed.kt", status = "R", staged = true, indexStatus = "R", worktreeStatus = null, oldPath = "src/legacy.kt"),
            file("src/work.kt", status = "M", staged = false, indexStatus = null, worktreeStatus = "M"),
        )
        val sections = groupGitChangeSections(mixed)
        assertEquals(2, sections.size)
        assertEquals("staged", sections[0].key)
        assertEquals(3, sections[0].files.size)
        assertEquals("unstaged", sections[1].key)
        assertEquals(2, sections[1].files.size)

        val filtered = filterGitChanges(mixed, "legacy")
        assertEquals(listOf("src/renamed.kt"), filtered.map { it.path })
    }

    @Test
    fun resolvesPrevNextDiffNavAndCompactsTreeChains() {
        val list = listOf(
            file("android/app/src/MainActivity.kt"),
            file("android/app/src/GitVisuals.kt"),
            file("crates/server/lib.rs"),
        )
        assertNull(resolveDiffNav("only.kt", listOf(file("only.kt"))))

        val nav = resolveDiffNav("android/app/src/GitVisuals.kt", list)!!
        assertEquals(1, nav.index)
        assertEquals(3, nav.total)
        assertEquals("android/app/src/MainActivity.kt", nav.prevPath)
        assertEquals("crates/server/lib.rs", nav.nextPath)

        val rows = flattenChangedFilesTree(list, collapsedDirs = emptySet(), expandAll = false, sectionKey = "all")
        val dirRows = rows.filterIsInstance<ChangedTreeRow.DirRow>()
        assertTrue(dirRows.any { it.name == "android/app/src" })
        assertTrue(dirRows.any { it.name == "crates/server" })
    }

    @Test
    fun parsesStructuredDiffRowsWithDualLineNumbers() {
        val patch = """
            @@ -10,3 +10,4 @@ fun demo()
             val keep = 1
            -val old = 2
            +val next = 2
            +val extra = 3
            \ No newline at end of file
        """.trimIndent()
        val rows = parseStructuredDiffRows(patch, highlight = null)
        assertEquals(6, rows.size)
        assertEquals(StructuredDiffRowKind.HUNK, rows[0].kind)
        assertEquals("Lines 10 to 10 · fun demo()", rows[0].code)
        assertEquals(10, rows[1].oldLine)
        assertEquals(10, rows[1].newLine)
        assertEquals(StructuredDiffRowKind.DEL, rows[2].kind)
        assertEquals(11, rows[2].oldLine)
        assertNull(rows[2].newLine)
        assertEquals(StructuredDiffRowKind.ADD, rows[3].kind)
        assertNull(rows[3].oldLine)
        assertEquals(11, rows[3].newLine)
        assertEquals(12, rows[4].newLine)
        assertEquals(StructuredDiffRowKind.META, rows[5].kind)
    }

    @Test
    fun parsesAllChangesCommitFileStatsArray() {
        val arr = JSONArray(
            """[{"path":"src/new.rs","added":8,"removed":2,"binary":false,"status":"R","old_path":"src/old.rs"}]""",
        )
        val parsed = GitReviewClient.parseCommitFileStats(arr)
        assertEquals(1, parsed.size)
        assertEquals("src/new.rs", parsed[0].path)
        assertEquals("R", parsed[0].status)
        assertEquals("src/old.rs", parsed[0].oldPath)
    }

    @Test
    fun structuredDiffRowsClassifyTripleSignLinesInsideHunksWithoutShiftingLineNumbers() {
        val patch = listOf(
            "--- a/query.sql",
            "+++ b/query.sql",
            "@@ -10,3 +10,3 @@",
            " SELECT 1;",
            "--- legacy sql comment",
            "+++ added comment",
            " SELECT 2;",
        ).joinToString("\n")

        val rows = parseStructuredDiffRows(patch, highlight = null)
        assertEquals(7, rows.size)
        assertEquals(StructuredDiffRowKind.META, rows[0].kind)
        assertNull(rows[0].oldLine)
        assertNull(rows[0].newLine)
        assertEquals(StructuredDiffRowKind.META, rows[1].kind)
        assertEquals(StructuredDiffRowKind.HUNK, rows[2].kind)
        assertEquals(StructuredDiffRowKind.CONTEXT, rows[3].kind)
        assertEquals(10, rows[3].oldLine)
        assertEquals(10, rows[3].newLine)
        assertEquals(StructuredDiffRowKind.DEL, rows[4].kind)
        assertEquals(11, rows[4].oldLine)
        assertNull(rows[4].newLine)
        assertEquals("-- legacy sql comment", rows[4].code)
        assertEquals(StructuredDiffRowKind.ADD, rows[5].kind)
        assertNull(rows[5].oldLine)
        assertEquals(11, rows[5].newLine)
        assertEquals("++ added comment", rows[5].code)
        assertEquals(StructuredDiffRowKind.CONTEXT, rows[6].kind)
        assertEquals(12, rows[6].oldLine)
        assertEquals(12, rows[6].newLine)
    }

    @Test
    fun splitUnifiedDiffByFileStripsNewAndDeletedFileModeHeadersAndInfersStatus() {
        val raw = listOf(
            "diff --git a/empty.txt b/empty.txt",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/empty.txt",
            "diff --git a/added.kt b/added.kt",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/added.kt",
            "@@ -0,0 +1 @@",
            "+val x = 1",
            "diff --git a/old.kt b/old.kt",
            "deleted file mode 100644",
            "--- a/old.kt",
            "+++ /dev/null",
            "@@ -1 +0,0 @@",
            "-val y = 2",
        ).joinToString("\n")

        val sections = splitUnifiedDiffByFile(raw)
        assertEquals(3, sections.size)
        assertEquals("empty.txt", sections[0].path)
        assertEquals("A", sections[0].inferredStatus)
        assertEquals("", sections[0].patch)
        assertEquals("added.kt", sections[1].path)
        assertEquals("A", sections[1].inferredStatus)
        assertFalse(sections[1].patch.contains("new file mode"))
        assertEquals("old.kt", sections[2].path)
        assertEquals("D", sections[2].inferredStatus)
        assertFalse(sections[2].patch.contains("deleted file mode"))
    }

    @Test
    fun structuredDiffTableCapsInitialCompositionAndExpandsOnDemand() {
        val lines = buildList {
            add("@@ -1,1 +1,320 @@")
            repeat(320) { idx -> add("+val line_${idx + 1} = ${idx + 1}") }
        }
        val patch = lines.joinToString("\n")

        composeRule.setContent {
            MaterialTheme {
                Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                    StructuredDiffTable(patch = patch, highlight = null)
                }
            }
        }

        // First 250 rows rendered (row 0 = hunk, rows 1..249 = line_1..line_249).
        composeRule.onNodeWithText("val line_1 = 1").assertExists()
        composeRule.onNodeWithText("val line_320 = 320").assertDoesNotExist()
        composeRule.onNodeWithText("Show remaining 71 lines…")
            .performScrollTo()
            .assertIsDisplayed()
            .performClick()
        composeRule.onNodeWithText("val line_320 = 320").assertExists()
        composeRule.onNodeWithText("Show remaining 71 lines…").assertDoesNotExist()
    }

    @Test
    fun hoistedGitChangesTabStateSurvivesPreviewToggleAndResetsFilterOnWorkspaceSwitch() {
        var cwd by mutableStateOf("/repo-a")
        var showingPreview by mutableStateOf(false)
        val statusA = GitStatusUi(
            isRepo = true,
            branch = "main",
            ahead = 0,
            behind = 0,
            files = listOf(
                file("src/auth/Login.kt"),
                file("src/ui/Theme.kt"),
            ),
        )
        val statusB = GitStatusUi(
            isRepo = true,
            branch = "main",
            ahead = 0,
            behind = 0,
            files = listOf(file("crates/server/main.rs")),
        )

        composeRule.setContent {
            MaterialTheme {
                val tabState = rememberGitChangesTabState(cwd = cwd)
                if (showingPreview) {
                    androidx.compose.material3.Text("Previewing diff")
                } else {
                    GitChangesTab(
                        gitStatus = if (cwd == "/repo-a") statusA else statusB,
                        onOpenDiff = { showingPreview = true },
                        tabState = tabState,
                    )
                }
            }
        }

        // Toggle tree view ON and enter filter query "Login".
        composeRule.onNodeWithContentDescription("Switch to folder tree view").performClick()
        composeRule.onNodeWithText("Filter changed files…").performTextInput("Login")
        composeRule.onNodeWithText("Login.kt").assertIsDisplayed()
        composeRule.onNodeWithText("Theme.kt").assertDoesNotExist()

        // Simulate opening a diff preview (unmounting GitChangesTab) and returning back.
        showingPreview = true
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Previewing diff").assertIsDisplayed()

        showingPreview = false
        composeRule.waitForIdle()
        // Tree view and filter query must both survive preview open/close.
        composeRule.onNodeWithContentDescription("Switch to flat list view").assertIsDisplayed()
        composeRule.onNodeWithText("Login.kt").assertIsDisplayed()
        composeRule.onNodeWithText("Theme.kt").assertDoesNotExist()

        // Switching cwd resets filterQuery (showing /repo-b's files) while preserving tree view preference.
        cwd = "/repo-b"
        composeRule.waitForIdle()
        composeRule.onNodeWithContentDescription("Switch to flat list view").assertIsDisplayed()
        composeRule.onNodeWithText("main.rs").assertIsDisplayed()
    }
}
