package cc.westness.redstart

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.RedstartTheme
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class TimelineScrollAndExpandRegressionTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun scrollToAbsoluteBottomReachesPastAfterContentPaddingWithoutBouncingToOffsetZero() {
        lateinit var capturedState: LazyListState
        var lastItemHeightDp by mutableIntStateOf(700)
        var triggerScroll by mutableIntStateOf(0)
        val observedOffsetsAfterPin = mutableListOf<Int>()
        var recordOffsets = false

        composeRule.setContent {
            val listState = rememberLazyListState()
            capturedState = listState
            LaunchedEffect(listState) {
                snapshotFlow { listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset }
                    .collect { (idx, offset) ->
                        if (recordOffsets && idx == 1) {
                            observedOffsetsAfterPin.add(offset)
                        }
                    }
            }
            TimelineLayoutPinEffect(
                listState = listState,
                isPinnedToBottom = true,
                isUserDragging = false,
                totalRowCount = 2,
                onProgrammaticDepthDelta = {},
            )
            LaunchedEffect(triggerScroll) {
                if (triggerScroll > 0) {
                    scrollTimelineToAbsoluteBottom(
                        listState = listState,
                        totalRowCount = 2,
                        animate = false,
                        onProgrammaticDepthDelta = {},
                    )
                }
            }
            Box(modifier = Modifier.size(width = 360.dp, height = 300.dp)) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(top = 6.dp, bottom = 12.dp),
                ) {
                    item(key = "first") { Box(modifier = Modifier.fillMaxWidth().height(120.dp)) }
                    item(key = "tall-last") { Box(modifier = Modifier.fillMaxWidth().height(lastItemHeightDp.dp)) }
                }
            }
        }

        triggerScroll = 1
        composeRule.waitForIdle()
        assertFalse(
            "scrollTimelineToAbsoluteBottom must scroll past afterContentPadding so canScrollForward is false",
            capturedState.canScrollForward,
        )
        val offsetAtFirstBottom = capturedState.firstVisibleItemScrollOffset
        assertTrue("Expected positive scroll offset inside tall item, got $offsetAtFirstBottom", offsetAtFirstBottom > 0)

        // Simulate streaming growth of the tall last item and trigger another pin pass.
        recordOffsets = true
        lastItemHeightDp = 900
        triggerScroll = 2
        composeRule.waitForIdle()

        assertFalse("List must settle at true bottom after streaming growth", capturedState.canScrollForward)
        assertTrue(
            "Tall item must advance past previous offset ($offsetAtFirstBottom), got ${capturedState.firstVisibleItemScrollOffset}",
            capturedState.firstVisibleItemScrollOffset > offsetAtFirstBottom,
        )
        assertFalse(
            "Streaming pin pass must NEVER reset tall item scroll offset to 0; observed=$observedOffsetsAfterPin",
            observedOffsetsAfterPin.contains(0),
        )
    }

    @Test
    fun expandingToolCardAfterSessionRenderRevisionBumpUnpinsAndShowsJumpToLatest() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val vm = RedstartViewModel(app)
        val toolItem = TimelineItem.Tool(
            id = "t-expand-1",
            toolCallId = "tc-expand-1",
            title = "Inspect build logs",
            kind = "execute",
            status = "completed",
            detail = (1..40).joinToString("\n") { "Log line $it: compiler output details" },
        )
        val baseItems = listOf(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "Check the build"),
            toolItem,
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Streaming response in progress..."),
        )
        var uiState by mutableStateOf(
            RedstartUiState(
                sessionId = "sess-rev-1",
                sessionRenderRevision = 1,
                isConnected = true,
                isGenerating = true,
                items = baseItems,
            ),
        )

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            val scope = rememberCoroutineScope()
            RedstartTheme {
                Box(modifier = Modifier.size(width = 360.dp, height = 320.dp)) {
                    ChatTimelinePane(
                        state = uiState,
                        vm = vm,
                        scope = scope,
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
        }
        composeRule.mainClock.advanceTimeBy(300)

        // Bump sessionRenderRevision for the SAME sessionId (simulating /open snapshot apply).
        uiState = uiState.copy(sessionRenderRevision = 2)
        composeRule.mainClock.advanceTimeBy(300)

        // Tap the collapsed ToolGroupCard ("Ran 1 command") to expand while generating. If
        // expansionState held a stale MutableState for isPinnedToBottom, isPinnedToBottom would
        // stay true and Jump to latest would not appear while TimelineLayoutPinEffect yanks the
        // viewport back to the bottom.
        composeRule.onNodeWithText("Ran 1 command").performClick()
        composeRule.mainClock.advanceTimeBy(500)

        composeRule.onNodeWithText("Jump to latest").assertIsDisplayed()
    }

    @Test
    fun smoothScrollStepDampsLineWrapGrowthAndSnapsAtBounds() {
        val wrapStep = computeSmoothScrollStepPx(28f, 1.0 / 60.0)
        assertTrue("expected damped step for 28px line wrap, got $wrapStep", wrapStep > 1f && wrapStep < 28f)
        assertTrue("sub-pixel remainder snaps immediately", computeSmoothScrollStepPx(0.8f, 1.0 / 60.0) == 0.8f)
        assertTrue("large teleport snaps immediately", computeSmoothScrollStepPx(1200f, 1.0 / 60.0) == 1200f)

        // Verify monotonic convergence to 0 in bounded frames.
        var remaining = 48f
        var frames = 0
        while (remaining > 0f && frames < 40) {
            val step = computeSmoothScrollStepPx(remaining, 1.0 / 60.0)
            assertTrue("each smooth step must advance positively", step > 0f)
            remaining -= step
            frames += 1
        }
        assertTrue("expected multi-frame glide (got $frames frames)", frames in 3..30)
        assertTrue("expected full convergence, remaining=$remaining", remaining <= 0.001f)
    }
}
