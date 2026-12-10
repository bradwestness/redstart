package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class GitChangesRound3RegressionTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun fileJumpPillsBarCapsInitialCompositionDisablesTruncatedPillsAndResetsOnScopeChange() {
        val totalFiles = MAX_INITIAL_FILE_JUMP_PILLS + 65
        val files = (1..totalFiles).map { idx ->
            CommitFileStatUi(
                path = "src/file_%03d.kt".format(idx),
                added = 1,
                removed = 0,
                binary = false,
                status = "A",
            )
        }
        val truncatedDiff = """
            diff --git a/src/file_001.kt b/src/file_001.kt
            new file mode 100644
            --- /dev/null
            +++ b/src/file_001.kt
            @@ -0,0 +1 @@
            +val one = 1
            diff --git a/src/file_002.kt b/src/file_002.kt
            new file mode 100644
            --- /dev/null
            +++ b/src/file_002.kt
            @@ -0,0 +1 @@
            +val two = 2
        """.trimIndent()

        var scopeKey by mutableStateOf("commit:aaa")

        composeRule.setContent {
            MaterialTheme {
                StackedDiffReviewBody(
                    scopeKey = scopeKey,
                    files = files,
                    diffContent = truncatedDiff,
                    highlight = null,
                    truncated = true,
                    truncatedLabel = "Diff truncated at 128 KB.",
                    emptyLabel = "No changes.",
                    headerContent = { viewed, total -> Text("$viewed/$total viewed") },
                )
            }
        }

        // Initial composition caps at MAX_INITIAL_FILE_JUMP_PILLS (40).
        composeRule.onNodeWithText("file_001.kt").assertExists().assertIsEnabled()
        composeRule.onNodeWithText("file_002.kt").assertExists().assertIsEnabled()
        // Files truncated out of diffContent must be visibly present in the bar but disabled.
        composeRule.onNodeWithText("file_003.kt").assertExists().assertIsNotEnabled()
        composeRule.onNodeWithText("file_040.kt").assertExists().assertIsNotEnabled()
        composeRule.onNodeWithText("file_041.kt").assertDoesNotExist()
        composeRule.onNodeWithText("Show fewer").assertDoesNotExist()

        // Expand incrementally by 40 (65 remaining -> show next 40, leaving 25).
        composeRule.onNodeWithText("Show $MAX_INITIAL_FILE_JUMP_PILLS more (65 remaining)…")
            .performScrollTo()
            .assertIsDisplayed()
            .performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithText("file_041.kt").assertExists().assertIsNotEnabled()
        composeRule.onNodeWithText("file_080.kt").assertExists().assertIsNotEnabled()
        composeRule.onNodeWithText("file_081.kt").assertDoesNotExist()
        composeRule.onNodeWithText("Show 25 more files…").assertExists()

        // Collapse via "Show fewer".
        composeRule.onNodeWithText("Show fewer")
            .performScrollTo()
            .assertIsDisplayed()
            .performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithText("file_041.kt").assertDoesNotExist()
        composeRule.onNodeWithText("Show fewer").assertDoesNotExist()

        // Expand again, then switch scopeKey and verify pill limit resets back to initial cap.
        composeRule.onNode(hasText("Show $MAX_INITIAL_FILE_JUMP_PILLS more (65 remaining)…"))
            .performScrollTo()
            .performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("file_041.kt").assertExists()

        scopeKey = "commit:bbb"
        composeRule.waitForIdle()
        composeRule.onNodeWithText("file_041.kt").assertDoesNotExist()
        composeRule.onNodeWithText("Show fewer").assertDoesNotExist()
    }
}
