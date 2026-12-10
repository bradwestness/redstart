package cc.westness.redstart

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.width
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class GitChangesRound1RegressionTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun gitChangesTabHandlesDuplicatePathsFromGitRmCachedWithoutCrashing() {
        val status = GitStatusUi(
            isRepo = true,
            branch = "main",
            ahead = 0,
            behind = 0,
            files = listOf(
                GitFileChangeUi(
                    path = "config.env",
                    status = "D",
                    staged = true,
                    added = 0,
                    removed = 4,
                    indexStatus = "D",
                ),
                GitFileChangeUi(
                    path = "config.env",
                    status = "??",
                    staged = false,
                    added = 2,
                    removed = 0,
                    worktreeStatus = "?",
                ),
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                GitChangesTab(gitStatus = status, onOpenDiff = {})
            }
        }

        val matches = composeRule.onAllNodesWithText("config.env").fetchSemanticsNodes()
        assertEquals(2, matches.size)
    }

    @Test
    fun deletedStatusHelpersDistinguishGitRmCachedFromPureDeletion() {
        val mixed = GitStatusUi(
            isRepo = true,
            branch = "main",
            ahead = 0,
            behind = 0,
            files = listOf(
                GitFileChangeUi(path = "config.env", status = "D", staged = true, added = 0, removed = 4),
                GitFileChangeUi(path = "config.env", status = "??", staged = false, added = 2, removed = 0),
                GitFileChangeUi(path = "removed.txt", status = "D", staged = true, added = 0, removed = 10),
                GitFileChangeUi(path = "rev.env", status = "??", staged = false, added = 1, removed = 0),
                GitFileChangeUi(path = "rev.env", status = "D", staged = true, added = 0, removed = 3),
            ),
        )

        assertFalse(isPathDeletedInGitStatus(mixed, "config.env"))
        assertFalse(isPathDeletedInGitStatus(mixed, "rev.env"))
        assertTrue(isPathDeletedInGitStatus(mixed, "removed.txt"))
        assertFalse(isPathDeletedInGitStatus(mixed, "untouched.txt"))

        val resolved = resolveGitStatusByPath(mixed)
        assertEquals("??", resolved["config.env"])
        assertEquals("??", resolved["rev.env"])
        assertEquals("D", resolved["removed.txt"])
    }

    @Test
    fun activeFilePreviewHostAllowsFullFileAndDownloadForGitRmCachedAndHidesForPureDeletion() {
        val status = GitStatusUi(
            isRepo = true,
            branch = "main",
            ahead = 0,
            behind = 0,
            files = listOf(
                GitFileChangeUi(path = "config.env", status = "D", staged = true, added = 0, removed = 4),
                GitFileChangeUi(path = "config.env", status = "??", staged = false, added = 2, removed = 0),
                GitFileChangeUi(path = "gone.txt", status = "D", staged = true, added = 0, removed = 5),
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                ActiveFilePreviewHost(
                    preview = FilePreviewUi(
                        path = "config.env",
                        content = "@@ -1 +0,0 @@\n-A=1\n",
                        isDiff = true,
                        truncated = false,
                    ),
                    gitStatus = status,
                    onBack = {},
                    onOpenFile = {},
                    onOpenDiff = {},
                    onOpenHistory = {},
                    onOpenCommit = {},
                    onDownloadFile = {},
                    onAttachFile = {},
                )
            }
        }

        composeRule.onNodeWithContentDescription("View full file").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Download file from host").assertIsDisplayed()
    }

    @Test
    fun activeFilePreviewHostHidesFullFileAndDownloadForPureDeletion() {
        val status = GitStatusUi(
            isRepo = true,
            branch = "main",
            ahead = 0,
            behind = 0,
            files = listOf(
                GitFileChangeUi(path = "gone.txt", status = "D", staged = true, added = 0, removed = 5),
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                ActiveFilePreviewHost(
                    preview = FilePreviewUi(
                        path = "gone.txt",
                        content = "@@ -1 +0,0 @@\n-bye\n",
                        isDiff = true,
                        truncated = false,
                    ),
                    gitStatus = status,
                    onBack = {},
                    onOpenFile = {},
                    onOpenDiff = {},
                    onOpenHistory = {},
                    onOpenCommit = {},
                    onDownloadFile = {},
                    onAttachFile = {},
                )
            }
        }

        composeRule.onNodeWithContentDescription("View full file").assertDoesNotExist()
        composeRule.onNodeWithContentDescription("Download file from host").assertDoesNotExist()
        composeRule.onNodeWithContentDescription("File git history").assertIsDisplayed()
    }

    @Test
    fun filePreviewHeaderBarPreservesWideTitleBudgetOnCompactPhoneWithAllActionsActive() {
        composeRule.setContent {
            MaterialTheme {
                Box(modifier = Modifier.width(360.dp)) {
                    FilePreviewHeaderBar(
                        title = "android/app/src/main/java/cc/westness/redstart/README.md",
                        showAsk = true,
                        markdownRendered = true,
                        onToggleMarkdownMode = {},
                        onBack = {},
                        onOpenFullFile = null,
                        onOpenDiff = {},
                        onDownload = {},
                        onOpenHistory = {},
                        onAttach = {},
                    )
                }
            }
        }

        val titleBounds = composeRule.onNodeWithTag("preview_header_title").getUnclippedBoundsInRoot()
        assertTrue(
            "Expected LeadingTruncatedPathText to retain >= 200.dp on 360.dp phone, got ${titleBounds.width}",
            titleBounds.width >= 200.dp,
        )
        composeRule.onNodeWithContentDescription("Back").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Ask agent about this file").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("View working-tree diff").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("File git history").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Download file from host").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("View source").assertIsDisplayed()
    }
}
