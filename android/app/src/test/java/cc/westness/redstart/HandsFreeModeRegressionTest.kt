package cc.westness.redstart

import android.Manifest
import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Button
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.RedstartTheme
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowSystemClock
import java.time.Duration

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeRegressionTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun exitRestoresVoicePrefsAtomicallyBeforeStoppingSpeechOrListening() {
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                voiceRepliesEnabled = false,
                handsFreeEnabled = false,
                pttAutoSendEnabled = false,
            ),
        )
        var voiceRepliesDuringCancel: Boolean? = null
        var voiceRepliesDuringStopSpeak: Boolean? = null
        var handsFreeModeDuringStopSpeak: Boolean? = null
        val coordinator = HandsFreeModeCoordinator(
            state = state,
            callbacks = HandsFreeModeCallbacks(
                onStartListening = { state.update { it.copy(isListening = true) } },
                onStopListening = {},
                onCancelListening = {
                    voiceRepliesDuringCancel = state.value.voiceRepliesEnabled
                    state.update { it.copy(isListening = false) }
                },
                onStopSpeaking = {
                    voiceRepliesDuringStopSpeak = state.value.voiceRepliesEnabled
                    handsFreeModeDuringStopSpeak = state.value.isHandsFreeMode
                    state.update { it.copy(isSpeaking = false) }
                },
                onCancelTurn = {},
            ),
        )

        assertTrue(coordinator.enter())
        assertTrue(state.value.voiceRepliesEnabled)
        assertTrue(state.value.isHandsFreeMode)

        coordinator.exit()
        assertEquals(false, voiceRepliesDuringCancel)
        assertEquals(false, voiceRepliesDuringStopSpeak)
        assertEquals(false, handsFreeModeDuringStopSpeak)
        assertFalse(state.value.isHandsFreeMode)
        assertFalse(state.value.voiceRepliesEnabled)
    }

    @Test
    fun enterCancelsPreExistingCaptureBeforeStartingHandsFreeListening() {
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                isListening = true,
            ),
        )
        val events = mutableListOf<String>()
        val coordinator = HandsFreeModeCoordinator(
            state = state,
            callbacks = HandsFreeModeCallbacks(
                onStartListening = {
                    events += "start"
                    state.update { it.copy(isListening = true) }
                },
                onStopListening = {},
                onCancelListening = {
                    events += "cancel"
                    state.update { it.copy(isListening = false) }
                },
                onStopSpeaking = {},
                onCancelTurn = {},
            ),
        )

        assertTrue(coordinator.enter())
        assertEquals(listOf("cancel", "start"), events)
    }

    @Test
    fun autoRelistenRejectsRecordingAudioClipAndUnresolvedInteractiveItems() {
        val base = RedstartUiState(
            isConnected = true,
            sessionId = "s1",
            handsFreeEnabled = true,
            isHandsFreeMode = true,
        )
        assertTrue(canAutoRelistenAfterSpeech(base, isAppInForeground = true))
        assertFalse(canAutoRelistenAfterSpeech(base.copy(isRecordingAudioClip = true), isAppInForeground = true))
        val withPermission = base.copy(
            items = listOf(
                TimelineItem.Permission(
                    id = "p1",
                    requestId = 1uL,
                    title = "Approve?",
                    options = emptyList(),
                    resolvedLabel = null,
                ),
            ),
        )
        assertFalse(canAutoRelistenAfterSpeech(withPermission, isAppInForeground = true))
    }

    @Test
    fun voiceCoordinatorSyncsStateOnCancelStopAndDrainedAndRelistensOnSilentTurnFinish() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                handsFreeEnabled = true,
                voiceRepliesEnabled = true,
                isHandsFreeMode = true,
                isListening = true,
                isPttLatched = true,
                partialTranscript = "hello",
                voiceRmsDb = 8f,
                isSpeaking = true,
                speakingItemId = "a-1",
            ),
        )
        val voice = VoiceController(app)
        val recorder = AudioClipRecorder(app)
        val coordinator = VoiceSessionCoordinator(
            application = app,
            scope = scope,
            state = state,
            voice = voice,
            audioRecorder = recorder,
            callbacks = VoiceSessionCallbacks(
                currentEpoch = { 1L },
                currentSelectGen = { 1L },
                onSendPrompt = { _, _ -> },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
            ),
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // 1. Synchronous clear on cancelPushToTalk & stopSpeaking prevents stale state races.
            coordinator.cancelPushToTalk()
            assertFalse(state.value.isListening)
            assertFalse(state.value.isPttLatched)
            assertEquals("", state.value.partialTranscript)
            assertEquals(0f, state.value.voiceRmsDb, 0.0001f)

            coordinator.stopSpeaking()
            assertFalse(state.value.isSpeaking)
            assertEquals(null, state.value.speakingItemId)

            fun listeningAttempted(): Boolean =
                state.value.isListening || state.value.bannerMessage?.contains("speech recognition", ignoreCase = true) == true

            // 2. onSpeechDrained syncs stale state.isSpeaking == true from voice.state.value.isSpeaking (false)
            // and schedules auto-relisten after 350ms.
            state.update { it.copy(isSpeaking = true, speakingItemId = "a-2", isListening = false, bannerMessage = null) }
            coordinator.onSpeechDrained()
            assertFalse(state.value.isSpeaking)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertTrue("Expected onSpeechDrained to trigger auto-relisten", listeningAttempted())

            // 3. Turn finish with no active speech (e.g. code-only reply or already-drained streaming TTS)
            // triggers auto-relisten, whereas allowAutoRelisten = false (cancelled turn) does not.
            coordinator.cancelPushToTalk()
            state.update { it.copy(bannerMessage = null) }
            assertFalse(listeningAttempted())
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = false)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertFalse(listeningAttempted())

            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertTrue("Expected silent turn finish to trigger auto-relisten", listeningAttempted())

            // 4. Pausing during the 350ms relisten delay cancels auto-relisten.
            coordinator.cancelPushToTalk()
            state.update { it.copy(bannerMessage = null) }
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            coordinator.toggleHandsFreeModePause()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertFalse(listeningAttempted())

            // 5. Disconnecting during the 350ms relisten delay prevents auto-relisten.
            coordinator.toggleHandsFreeModePause() // unpause
            coordinator.cancelPushToTalk()
            state.update { it.copy(bannerMessage = null) }
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            state.update { it.copy(isConnected = false) }
            coordinator.cancelPushToTalk()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertFalse(listeningAttempted())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun handsFreeModeOverlayClearsTextFieldFocusSuppressesBackdropSemanticsAndBlocksTouchBleedThrough() {
        var isHandsFree by mutableStateOf(false)
        var textFieldFocused by mutableStateOf(false)
        var underlyingClicks = 0
        var exits = 0

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.fillMaxSize()) {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .suppressBehindHandsFreeMode(isHandsFree),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Button(onClick = { underlyingClicks++ }) {
                            Text("Underlying Top Action")
                        }
                        TextField(
                            value = "",
                            onValueChange = {},
                            modifier = Modifier.onFocusChanged { textFieldFocused = it.isFocused },
                        )
                    }
                    if (isHandsFree) {
                        HandsFreeModeOverlay(
                            phase = HandsFreePhase.READY,
                            voiceRmsDb = 0f,
                            isPaused = false,
                            onCanvasTap = {},
                            onPrimaryTap = {},
                            onTogglePause = {},
                            onExit = { exits++ },
                        )
                    }
                }
            }
        }
        composeRule.mainClock.advanceTimeBy(64L)

        // Focus the underlying TextField before entering Hands-Free Mode.
        composeRule.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.EditableText)).performClick()
        composeRule.mainClock.advanceTimeBy(64L)
        assertTrue(textFieldFocused)

        // Enter Hands-Free Mode: focus must clear immediately, underlying text must vanish from semantics,
        // and no unlabeled clickable root node may exist.
        composeRule.runOnIdle { isHandsFree = true }
        composeRule.mainClock.advanceTimeBy(64L)
        assertFalse(textFieldFocused)

        // Only the glanceable 1-2 word state label is visible; underlying chat/chrome text must stay hidden.
        val visibleTexts = composeRule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsProperties.Text))
            .fetchSemanticsNodes()
            .flatMap { it.config[SemanticsProperties.Text] }
            .map { it.text }
        assertEquals(listOf("Ready"), visibleTexts)

        val clickableNodes = composeRule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsActions.OnClick))
            .fetchSemanticsNodes()
        assertTrue(clickableNodes.isNotEmpty())
        for (node in clickableNodes) {
            val desc = node.config.getOrElse(SemanticsProperties.ContentDescription) { emptyList() }
            assertTrue("Clickable node inside Hands-Free Mode must have a contentDescription", desc.any { it.isNotBlank() })
        }

        // Tapping top margin over the hidden underlying button must NOT bleed through.
        composeRule.onNodeWithContentDescription("Hands-free mode ready").performTouchInput {
            click(Offset(center.x, 4f))
        }
        composeRule.mainClock.advanceTimeBy(64L)
        assertEquals(0, underlyingClicks)

        // Brisk drag-down past 110dp must reliably invoke onExit.
        composeRule.onNodeWithContentDescription("Audio oscilloscope, tap to speak").performTouchInput {
            swipeDown(startY = top + 20f, endY = bottom - 20f, durationMillis = 60L)
        }
        composeRule.mainClock.advanceTimeBy(64L)
        assertEquals(1, exits)
        assertEquals(0, underlyingClicks)

        // Exiting Hands-Free Mode restores underlying text semantics.
        composeRule.runOnIdle { isHandsFree = false }
        composeRule.mainClock.autoAdvance = true
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Underlying Top Action").assertIsDisplayed()
    }

    @Test
    fun composerMicExposesMergedHandsFreeModeAccessibilityAction() {
        var handsFreeEntries = 0
        composeRule.setContent {
            RedstartTheme {
                ComposerActionRail(
                    hasDraftContent = false,
                    isGenerating = false,
                    isListening = false,
                    canSend = true,
                    busySendMode = BusySendMode.QUEUE,
                    pttScale = 1f,
                    sessionKey = "s1",
                    onSend = {},
                    onStopTurn = {},
                    onPttPress = { true },
                    onPttRelease = {},
                    onEnterHandsFreeMode = { handsFreeEntries++ },
                )
            }
        }

        val micNode = composeRule.onNodeWithContentDescription("Hold to talk").fetchSemanticsNode()
        val actions = micNode.config.getOrElse(SemanticsActions.CustomActions) { emptyList() }
        val enterAction = actions.firstOrNull { it.label == "Enter hands-free mode" }
        assertNotNull("Hold to talk node must directly expose 'Enter hands-free mode' custom action", enterAction)
        composeRule.runOnIdle { enterAction!!.action() }
        assertEquals(1, handsFreeEntries)
    }

    @Test
    fun composerMicCancelDoesNotLatchOrSendTruncatedAudioAndMinorJitterStillStartsHoldToTalk() {
        var presses = 0
        var latches = 0
        val releases = mutableListOf<Boolean>()
        var isListening by mutableStateOf(false)

        composeRule.setContent {
            RedstartTheme {
                ComposerActionRail(
                    hasDraftContent = false,
                    isGenerating = false,
                    isListening = isListening,
                    canSend = true,
                    busySendMode = BusySendMode.QUEUE,
                    pttScale = 1f,
                    sessionKey = "s1",
                    onSend = {},
                    onStopTurn = {},
                    onPttPress = {
                        presses++
                        isListening = true
                        true
                    },
                    onPttRelease = { completed ->
                        releases += completed
                        isListening = false
                    },
                    onPttLatch = { latches++ },
                )
            }
        }

        // 1. ACTION_CANCEL during initial disambiguation must neither press nor latch.
        composeRule.onNodeWithContentDescription("Hold to talk").performTouchInput {
            down(center)
            advanceEventTime(40L)
            cancel()
        }
        composeRule.waitForIdle()
        assertEquals(0, presses)
        assertEquals(0, latches)
        assertTrue(releases.isEmpty())

        // 2. Minor upward jitter (>14dp slop) returning below slop must NOT permanently block Hold-to-Talk,
        // and ACTION_CANCEL while holding must cancel (completed = false) instead of sending or latching.
        composeRule.onNodeWithContentDescription("Hold to talk").performTouchInput {
            down(center)
            advanceEventTime(30L)
            moveTo(Offset(center.x, center.y - 25f))
            advanceEventTime(30L)
            moveTo(Offset(center.x, center.y - 4f))
            advanceEventTime(200L)
        }
        composeRule.mainClock.advanceTimeBy(250L)
        composeRule.waitForIdle()
        assertEquals(1, presses)
        assertTrue(isListening)

        composeRule.onNodeWithContentDescription("Release to send").performTouchInput {
            cancel()
        }
        composeRule.waitForIdle()
        assertEquals(listOf(false), releases)
        assertEquals(0, latches)
    }

    @Test
    fun cancelledAndErrorStopReasonsAreParsedAndDiscardPendingSpeechWithoutAutoRelisten() {
        assertEquals("cancelled", parsePromptStopReason("""{"jsonrpc":"2.0","id":1,"result":{"stopReason":"cancelled"}}"""))
        assertEquals("steered", parsePromptStopReason("""{"result": { "stopReason" : "steered" }}"""))
        assertEquals("queued", parsePromptStopReason("""{"result":{"stopReason":"queued"}}"""))
        assertEquals("error", parsePromptStopReason("""{"stopReason":"error"}"""))
        assertNull(parsePromptStopReason(""))
        assertNull(parsePromptStopReason("not-json"))
        assertNull(parsePromptStopReason("""{"result":{}}"""))

        assertTrue(isNonRelistenStopReason("cancelled"))
        assertTrue(isNonRelistenStopReason("canceled"))
        assertTrue(isNonRelistenStopReason("CANCELLED"))
        assertTrue(isNonRelistenStopReason("error"))
        assertTrue(isNonRelistenStopReason(" Error "))
        assertFalse(isNonRelistenStopReason("end_turn"))
        assertFalse(isNonRelistenStopReason(null))
        assertFalse(isNonRelistenStopReason(""))

        val app = ApplicationProvider.getApplicationContext<Application>()
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        var turnGen = 1L
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                isGenerating = true,
                handsFreeEnabled = true,
                voiceRepliesEnabled = true,
                isHandsFreeMode = true,
            ),
        )
        val voice = VoiceController(app)
        val recorder = AudioClipRecorder(app)
        val coordinator = VoiceSessionCoordinator(
            application = app,
            scope = scope,
            state = state,
            voice = voice,
            audioRecorder = recorder,
            callbacks = VoiceSessionCallbacks(
                currentEpoch = { 1L },
                currentSelectGen = { 1L },
                currentTurnGen = { turnGen },
                onSendPrompt = { _, _ -> },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
            ),
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Partial un-flushed fragment arrives before user cancels the turn.
            coordinator.appendResponseChunk("Half of a sentence without punctuation")
            assertFalse(voice.hasActiveSpeech())

            // Turn finishes with cancelled stopReason (both TurnFinished and finalizePromptTurn paths):
            // buffered fragment must be discarded (never enqueued to TTS) and auto-relisten must NOT fire.
            state.update { it.copy(isGenerating = false) }
            val allow = !isNonRelistenStopReason(parsePromptStopReason("""{"result":{"stopReason":"cancelled"}}"""))
            assertFalse(allow)
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = allow)
            assertFalse("Cancelled turn must discard buffered speech instead of flushing it", voice.hasActiveSpeech())
            scope.advanceTimeBy(500L)
            scope.runCurrent()
            val listened = state.value.isListening ||
                state.value.bannerMessage?.contains("speech recognition", ignoreCase = true) == true
            assertFalse("Cancelled turn must never trigger hands-free auto-relisten", listened)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun bargeInSuppressesSubsequentStreamingTextAndFlushUntilNextTurnStarts() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        var turnGen = 1L
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                isGenerating = true,
                isSpeaking = true,
                handsFreeEnabled = true,
                voiceRepliesEnabled = true,
                isHandsFreeMode = true,
            ),
        )
        val voice = VoiceController(app)
        val recorder = AudioClipRecorder(app)
        val coordinator = VoiceSessionCoordinator(
            application = app,
            scope = scope,
            state = state,
            voice = voice,
            audioRecorder = recorder,
            callbacks = VoiceSessionCallbacks(
                currentEpoch = { 1L },
                currentSelectGen = { 1L },
                currentTurnGen = { turnGen },
                onSendPrompt = { _, _ -> },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
            ),
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Driver barges in while agent is streaming + speaking (INTERRUPT_SPEAKING_AND_LISTEN).
            coordinator.onHandsFreeModeTap(allowCancelTurn = true)
            assertFalse(state.value.isSpeaking)
            assertFalse(voice.hasActiveSpeech())

            // Simulate active microphone while remaining TextDeltas from the interrupted turn keep streaming.
            state.update { it.copy(isListening = true, bannerMessage = null) }
            coordinator.appendResponseChunk("First late sentence. Second late sentence. ")
            assertFalse("Barge-in must suppress streaming TTS over live mic", voice.hasActiveSpeech())

            // Even if mic stops before the interrupted turn finishes, same turnGen remains muted.
            state.update { it.copy(isListening = false) }
            coordinator.appendResponseChunk("Third late sentence. Unflushed tail")
            assertFalse("Interrupted turn must remain muted until a new turn starts", voice.hasActiveSpeech())

            // TurnFinished + finalizePromptTurn for the interrupted turn must not flush or speak.
            state.update { it.copy(isGenerating = false) }
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            assertFalse("Flushing interrupted turn must not enqueue TTS", voice.hasActiveSpeech())
            scope.advanceTimeBy(500L)
            scope.runCurrent()
            assertFalse(
                "Interrupted turn finish must not auto-relisten unexpectedly",
                state.value.isListening || state.value.bannerMessage?.contains("speech recognition", ignoreCase = true) == true,
            )

            // New turn starts: speech suppression clears and TTS resumes normally.
            turnGen = 2L
            coordinator.onTurnStarted()
            state.update { it.copy(isGenerating = true, isListening = false) }
            coordinator.appendResponseChunk("Fresh reply for the new turn. ")
            assertTrue("New turn must speak normally once suppression clears", voice.hasActiveSpeech())

            // Even on a fresh unsuppressed turn, active listening/recording must still block TTS.
            voice.stopSpeaking()
            state.update { it.copy(isListening = true) }
            coordinator.appendResponseChunk("Must not play over active mic. ")
            assertFalse("Active mic must always block streaming TTS", voice.hasActiveSpeech())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun modalNavigationDrawerDoesNotStealHoldToTalkDiagonalSwipeUpOrLatchedStopTap() {
        var presses = 0
        var handsFreeEntries = 0
        val releases = mutableListOf<Boolean>()
        var isListening by mutableStateOf(false)
        var isPttLatched by mutableStateOf(false)
        lateinit var drawerState: androidx.compose.material3.DrawerState

        composeRule.setContent {
            RedstartTheme {
                drawerState = rememberDrawerState(initialValue = DrawerValue.Closed)
                ModalNavigationDrawer(
                    drawerState = drawerState,
                    gesturesEnabled = true,
                    drawerContent = {
                        ModalDrawerSheet {
                            Text("Drawer content")
                        }
                    },
                ) {
                    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.BottomEnd) {
                        ComposerActionRail(
                            hasDraftContent = false,
                            isGenerating = false,
                            isListening = isListening,
                            isPttLatched = isPttLatched,
                            canSend = true,
                            busySendMode = BusySendMode.QUEUE,
                            pttScale = 1f,
                            sessionKey = "s1",
                            onSend = {},
                            onStopTurn = {},
                            onPttPress = {
                                presses++
                                isListening = true
                                true
                            },
                            onPttRelease = { completed ->
                                releases += completed
                                isListening = false
                                isPttLatched = false
                            },
                            onPttLatch = { isPttLatched = true },
                            onEnterHandsFreeMode = { handsFreeEntries++ },
                        )
                    }
                }
            }
        }

        // 1. Hold-to-Talk with rightward thumb drift (> touchSlop) must NOT be stolen by ModalNavigationDrawer.
        composeRule.onNodeWithContentDescription("Hold to talk").performTouchInput {
            down(center)
            advanceEventTime(200L)
        }
        composeRule.mainClock.advanceTimeBy(220L)
        composeRule.waitForIdle()
        assertEquals(1, presses)
        assertTrue(isListening)

        composeRule.onNodeWithContentDescription("Release to send").performTouchInput {
            moveTo(Offset(center.x + 120f, center.y))
            advanceEventTime(200L)
        }
        ShadowSystemClock.advanceBy(Duration.ofMillis(400L))
        composeRule.onNodeWithContentDescription("Release to send").performTouchInput {
            up()
        }
        composeRule.waitForIdle()
        assertEquals(listOf(true), releases)
        assertTrue("Drawer must remain closed during Hold-to-Talk drift", drawerState.isClosed)

        // 2. Diagonal swipe-up inside the vertical cone must enter Hands-Free Mode instead of opening the drawer.
        composeRule.onNodeWithContentDescription("Hold to talk").performTouchInput {
            down(center)
            advanceEventTime(20L)
            moveTo(Offset(center.x + 12f, center.y - 20f))
            advanceEventTime(20L)
            moveTo(Offset(center.x + 28f, center.y - 70f))
            advanceEventTime(20L)
            moveTo(Offset(center.x + 40f, center.y - 140f))
            up()
        }
        composeRule.waitForIdle()
        assertEquals(1, handsFreeEntries)
        assertEquals(1, presses)
        assertTrue("Drawer must remain closed during diagonal Hands-Free Mode swipe-up", drawerState.isClosed)

        // 3. Tapping latched Stop button with slight rightward drift must stop and send, not open drawer.
        composeRule.runOnIdle {
            isListening = true
            isPttLatched = true
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithContentDescription("Stop recording and send").performTouchInput {
            down(center)
            advanceEventTime(30L)
            moveTo(Offset(center.x + 45f, center.y))
            advanceEventTime(30L)
            up()
        }
        composeRule.waitForIdle()
        assertEquals(listOf(true, true), releases)
        assertTrue("Drawer must remain closed when tapping latched Stop with horizontal drift", drawerState.isClosed)
    }
}
