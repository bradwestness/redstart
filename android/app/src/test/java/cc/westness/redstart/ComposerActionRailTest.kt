package cc.westness.redstart

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import cc.westness.redstart.ui.theme.RedstartTheme
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class ComposerActionRailTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun generatingWithEmptyDraftShowsBothStopAndPushToTalk() {
        var stopped = 0
        composeRule.setContent {
            RedstartTheme {
                ComposerActionRail(
                    hasDraftContent = false,
                    isGenerating = true,
                    isListening = false,
                    canSend = true,
                    busySendMode = BusySendMode.QUEUE,
                    pttScale = 1f,
                    sessionKey = "s1",
                    onSend = {},
                    onStopTurn = { stopped++ },
                    onPttPress = { true },
                    onPttRelease = {},
                )
            }
        }

        composeRule.onNodeWithContentDescription("Stop turn").assertIsDisplayed().performClick()
        composeRule.onNodeWithContentDescription("Hold to queue voice follow-up").assertIsDisplayed()
        assertEquals(1, stopped)
    }

    @Test
    fun idleHidesStopAndShowsMicOrSendBasedOnDraft() {
        var hasDraft by mutableStateOf(false)
        var sent = 0
        composeRule.setContent {
            RedstartTheme {
                ComposerActionRail(
                    hasDraftContent = hasDraft,
                    isGenerating = false,
                    isListening = false,
                    canSend = true,
                    busySendMode = BusySendMode.QUEUE,
                    pttScale = 1f,
                    sessionKey = "s1",
                    onSend = { sent++ },
                    onStopTurn = {},
                    onPttPress = { true },
                    onPttRelease = {},
                )
            }
        }

        composeRule.onNodeWithContentDescription("Stop turn").assertDoesNotExist()
        composeRule.onNodeWithContentDescription("Hold to talk").assertIsDisplayed()

        composeRule.runOnIdle { hasDraft = true }
        composeRule.waitForIdle()
        composeRule.onNodeWithContentDescription("Send").assertIsDisplayed().performClick()
        assertEquals(1, sent)
    }

    @Test
    fun latchedListeningShowsStopAndSendIconAndHelpersMatchGestureSpec() {
        composeRule.setContent {
            RedstartTheme {
                ComposerActionRail(
                    hasDraftContent = false,
                    isGenerating = false,
                    isListening = true,
                    isPttLatched = true,
                    canSend = true,
                    busySendMode = BusySendMode.QUEUE,
                    pttScale = 1f,
                    sessionKey = "s1",
                    onSend = {},
                    onStopTurn = {},
                    onPttPress = { true },
                    onPttRelease = {},
                    onPttLatch = {},
                )
            }
        }
        composeRule.onNodeWithContentDescription("Stop recording and send").assertIsDisplayed()

        assertEquals(PttReleaseAction.LATCH_LISTENING, resolvePttRelease(false, true, 120L))
        assertEquals(PttReleaseAction.STOP_AND_SEND, resolvePttRelease(false, true, 450L))
        assertEquals(PttReleaseAction.CANCEL, resolvePttRelease(false, false, 120L))
        assertEquals(PttReleaseAction.STOP_AND_SEND, resolvePttRelease(true, true, 80L))

        val acc = ContinuousSpeechAccumulator()
        acc.reset(continuous = true)
        assertEquals(null, acc.onSegmentResult("first sentence"))
        assertEquals("first sentence second", acc.updatePartial("second"))
        acc.requestStop()
        assertEquals("first sentence second part", acc.onSegmentResult("second part"))
    }

    @Test
    fun continuousSpeechAccumulatorCapsEmptySilenceRestartsAtTwelve() {
        val acc = ContinuousSpeechAccumulator()
        acc.reset(continuous = true)
        repeat(MAX_CONSECUTIVE_EMPTY_RESTARTS) {
            org.junit.Assert.assertTrue(acc.recordSilenceAndShouldRestart())
        }
        org.junit.Assert.assertFalse(acc.recordSilenceAndShouldRestart())

        // Receiving real speech resets the empty-restart budget.
        assertEquals("hello", acc.updatePartial("hello"))
        org.junit.Assert.assertTrue(acc.recordSilenceAndShouldRestart())
    }

    @Test
    fun pttSessionContextRejectsCrossSessionAgentAndGenerationSwitches() {
        val ctx = PttSessionContext(
            sessionId = "sess-a",
            connectionEpoch = 4L,
            sessionGeneration = 7L,
            draftPrefix = "  prefix  ",
        )
        org.junit.Assert.assertTrue(ctx.matches("sess-a", 4L, 7L))
        org.junit.Assert.assertFalse(ctx.matches("sess-b", 4L, 7L))
        org.junit.Assert.assertFalse(ctx.matches(null, 4L, 7L))
        org.junit.Assert.assertFalse(ctx.matches("sess-a", 5L, 7L))
        org.junit.Assert.assertFalse(ctx.matches("sess-a", 4L, 8L))
        org.junit.Assert.assertFalse(PttSessionContext(null, 4L, 7L).matches(null, 4L, 7L))
        assertEquals("prefix spoken words", ctx.combineTranscript("spoken words"))
        assertEquals("spoken words", ctx.copy(draftPrefix = "   ").combineTranscript("spoken words"))
    }
}
