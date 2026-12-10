package cc.westness.redstart

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.text.AnnotatedString
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SchedulesBottomSheetRegressionTest {

    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun recomposingDefaultCwdAndAgentDoesNotWipeInProgressWizardEditsOrInFlightSave() {
        var liveCwd by mutableStateOf("/srv/initial")
        var liveAgent by mutableStateOf<String?>("qwen")
        var pendingSaveComplete: ((Boolean) -> Unit)? = null
        var capturedRequest: SaveScheduleRequest? = null

        composeRule.setContent {
            SchedulesBottomSheet(
                schedules = emptyList(),
                availableAgents = listOf(
                    ServerAgentInfo(id = "qwen", label = "Qwen", command = "qwen", wsPath = "/acp/qwen", running = true),
                    ServerAgentInfo(id = "claude", label = "Claude", command = "claude", wsPath = "/acp/claude", running = true),
                ),
                defaultAgentId = liveAgent,
                defaultCwd = liveCwd,
                knownCwds = listOf("/srv/initial", "/srv/updated"),
                errorMessage = null,
                onRefresh = {},
                onSave = { req, onDone ->
                    capturedRequest = req
                    pendingSaveComplete = onDone
                },
                onToggleEnabled = { _, _ -> },
                onRunNow = {},
                onDelete = {},
                onOpenSession = {},
                onDismiss = {},
            )
        }

        // Open the wizard from the list header and type Step 1 inputs.
        composeRule.waitForIdle()
        composeRule.onNodeWithText("New").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("New Scheduled Task").assertExists()
        composeRule.onAllNodes(hasSetTextAction())[0]
            .performSemanticsAction(SemanticsActions.SetText) { it(AnnotatedString("Nightly Check")) }
        composeRule.onAllNodes(hasSetTextAction())[1]
            .performSemanticsAction(SemanticsActions.SetText) { it(AnnotatedString("Run full test suite")) }
        composeRule.waitForIdle()

        // Simulate background auto-reconnect / agent catalog refresh mutating defaultCwd & defaultAgentId.
        composeRule.runOnIdle {
            liveCwd = "/srv/reconnected"
            liveAgent = "claude"
        }
        composeRule.waitForIdle()

        // Wizard must stay open with user inputs intact.
        composeRule.onNodeWithText("New Scheduled Task").assertExists()
        composeRule.onNodeWithText("Nightly Check").assertExists()
        composeRule.onNodeWithText("Run full test suite").assertExists()

        // Advance through Steps 2 -> 3 and start saving.
        composeRule.onNodeWithText("Next").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Next").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Save").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Saving…").assertExists()

        // Another background cwd update while save is in flight must not abandon activeSaveToken.
        composeRule.runOnIdle {
            liveCwd = "/srv/third"
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Saving…").assertExists()
        assertEquals("Nightly Check", capturedRequest?.name)

        // Completing the in-flight save cleanly returns to the list view.
        composeRule.runOnIdle {
            pendingSaveComplete?.invoke(true)
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Scheduled Tasks").assertExists()
    }
}
