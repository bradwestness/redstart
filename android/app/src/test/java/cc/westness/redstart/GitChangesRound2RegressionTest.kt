package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class GitChangesRound2RegressionTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun workspaceInspectorSheetClosesPreviewOnNonDismissalTeardownAndCwdSwitch() {
        var showSheet by mutableStateOf(true)
        var cwd by mutableStateOf("/repo-a")
        var closeCount = 0

        composeRule.setContent {
            MaterialTheme {
                if (showSheet) {
                    WorkspaceInspectorBottomSheet(
                        cwd = cwd,
                        gitStatus = null,
                        gitHistory = null,
                        gitHistoryPath = null,
                        files = emptyList(),
                        fileQuery = "",
                        hostStats = null,
                        activePreview = null,
                        loadingPreviewTitle = "All changes",
                        previewError = null,
                        isLoading = false,
                        onRefresh = {},
                        onSearchFiles = {},
                        onOpenDiff = {},
                        onOpenAllChanges = {},
                        onOpenFile = {},
                        onOpenHistory = {},
                        onOpenCommit = {},
                        onClosePreview = { closeCount += 1 },
                        onAttachFile = {},
                        onDismiss = { showSheet = false },
                    )
                }
            }
        }

        // Initial composition must NOT spuriously cancel an already-started preview.
        composeRule.waitForIdle()
        assertEquals(0, closeCount)

        // Switching cwd while the sheet stays open must close/cancel the old repo's preview.
        cwd = "/repo-b"
        composeRule.waitForIdle()
        assertEquals(1, closeCount)

        // Programmatic removal from composition (e.g. Hands-Free Mode / top-bar toggle) must also
        // invoke onClosePreview without waiting for ModalBottomSheet.onDismissRequest.
        showSheet = false
        composeRule.waitForIdle()
        assertEquals(2, closeCount)
    }

    @Test
    fun filePreviewPaneAllChangesScopesViewedStateByCwdAndCountsOnlyActiveSections() {
        val diffTwoFiles = """
            diff --git a/a.kt b/a.kt
            --- a/a.kt
            +++ b/a.kt
            @@ -1 +1 @@
            -oldA
            +newA
            diff --git a/b.kt b/b.kt
            --- a/b.kt
            +++ b/b.kt
            @@ -1 +1 @@
            -oldB
            +newB
        """.trimIndent()
        val diffOneFile = """
            diff --git a/a.kt b/a.kt
            --- a/a.kt
            +++ b/a.kt
            @@ -1 +1 @@
            -oldA
            +newA
        """.trimIndent()
        val twoStats = listOf(
            CommitFileStatUi(path = "a.kt", added = 1, removed = 1, binary = false, status = "M"),
            CommitFileStatUi(path = "b.kt", added = 1, removed = 1, binary = false, status = "M"),
        )
        val oneStat = listOf(
            CommitFileStatUi(path = "a.kt", added = 1, removed = 1, binary = false, status = "M"),
        )

        var cwd by mutableStateOf("/repo-a")
        var preview by mutableStateOf(
            FilePreviewUi(
                path = "All changes",
                content = diffTwoFiles,
                isDiff = true,
                truncated = false,
                allChanges = GitAllChangesUi(
                    mode = "working",
                    baseRef = "HEAD",
                    headRef = "main",
                    files = twoStats,
                ),
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                FilePreviewPane(
                    preview = preview,
                    cwd = cwd,
                    onBack = {},
                    onAttach = {},
                )
            }
        }

        composeRule.onNodeWithText("0/2 viewed").assertIsDisplayed()

        // Mark both files viewed in /repo-a.
        composeRule.onAllNodesWithContentDescription("Mark viewed")[0].performClick()
        composeRule.waitForIdle()
        composeRule.onAllNodesWithContentDescription("Mark viewed")[0].performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("2/2 viewed").assertIsDisplayed()

        // If diffContent shrinks under the same scopeKey (e.g. b.kt reverted), viewedCount must
        // reflect only sections present in fileSections (1/1 viewed, never 2/1 viewed).
        preview = preview.copy(
            content = diffOneFile,
            allChanges = preview.allChanges!!.copy(files = oneStat),
        )
        composeRule.waitForIdle()
        composeRule.onNodeWithText("1/1 viewed").assertIsDisplayed()

        // Switching cwd to /repo-b with identical mode/baseRef/headRef must reset viewed state.
        cwd = "/repo-b"
        preview = preview.copy(
            content = diffTwoFiles,
            allChanges = GitAllChangesUi(
                mode = "working",
                baseRef = "HEAD",
                headRef = "main",
                files = twoStats,
            ),
        )
        composeRule.waitForIdle()
        composeRule.onNodeWithText("0/2 viewed").assertIsDisplayed()
    }
}
