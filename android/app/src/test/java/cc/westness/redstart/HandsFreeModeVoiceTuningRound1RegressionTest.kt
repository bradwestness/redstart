package cc.westness.redstart

import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionService
import android.speech.SpeechRecognizer
import android.speech.tts.TextToSpeech
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowSpeechRecognizer
import org.robolectric.shadows.ShadowTextToSpeech
import uniffi.redstart_core.PermissionOption
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
class HandsFreeModeVoiceTuningRound1RegressionTest {
    private fun registerFakeRecognitionService(app: Application) {
        val component = ComponentName("com.example.speech", "com.example.speech.FakeRecognitionService")
        val pm = shadowOf(app.packageManager)
        pm.addServiceIfNotPresent(component)
        pm.addIntentFilterForService(component, IntentFilter(RecognitionService.SERVICE_INTERFACE))
    }

    private class RecordingBargeInController : HandsFreeBargeInController {
        override var isMonitoring: Boolean = false
        val startInitialGraces = mutableListOf<Long?>()
        val rearmGraces = mutableListOf<Long?>()

        override fun start(onBargeInDetected: () -> Unit) = startWithOnsetGrace(null, onBargeInDetected)

        override fun startWithOnsetGrace(initialGraceMs: Long?, onBargeInDetected: () -> Unit) {
            isMonitoring = true
            startInitialGraces += initialGraceMs
        }

        override fun rearmOnsetGrace(graceMs: Long?) {
            if (isMonitoring) rearmGraces += graceMs
        }

        override fun stop() {
            isMonitoring = false
        }

        override fun release() = stop()
    }

    private class RecordingEarconSink : HandsFreeEarconSink {
        val played = mutableListOf<HandsFreeEarcon>()
        @Volatile var pulseActive: Boolean = false
        @Volatile var onBeforePlayListener: ((HandsFreeEarcon) -> Unit)? = null

        override fun play(earcon: HandsFreeEarcon) {
            synchronized(played) { played += earcon }
        }

        override fun setThinkingPulseActive(active: Boolean, onBeforePulse: (() -> Unit)?) {
            pulseActive = active
        }

        override fun setOnBeforePlay(listener: ((HandsFreeEarcon) -> Unit)?) {
            onBeforePlayListener = listener
        }

        override fun release() {
            pulseActive = false
            onBeforePlayListener = null
        }
    }

    @Test
    fun syncBargeInStateAndExitSerializeThinkingPulseAndReleaseBlocksReactivation() {
        val earcons = RecordingEarconSink()
        val bargeIn = RecordingBargeInController()
        val foreground = AtomicBoolean(true)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-race",
                isHandsFreeMode = true,
                isGenerating = true,
            ),
        )
        val engine = HandsFreeModeV2Engine(
            state = state,
            earcons = earcons,
            bargeIn = bargeIn,
            callbacks = HandsFreeModeV2Callbacks(
                isAppInForeground = { foreground.get() },
                hasRecordAudioPermission = { true },
                hasActiveSpeech = { false },
                onStartListening = {},
                onCancelListening = {},
                onStopSpeaking = {},
                onSpeakElicitation = {},
                onCancelTurn = {},
                onResolvePermission = { _, _, _ -> },
                onResolveElicitation = { _, _, _ -> },
                onScheduleRelistenForElicitation = {},
            ),
        )

        // Concurrent syncBargeInState() + onAppLifecycleChanged(paused = true) / onExitHandsFreeMode() must never leave pulse active.
        val stopWorker = AtomicBoolean(false)
        val worker = Thread {
            while (!stopWorker.get()) {
                engine.syncBargeInState()
            }
        }
        worker.start()
        try {
            repeat(60) {
                foreground.set(true)
                state.update { it.copy(isHandsFreeMode = true, isGenerating = true) }
                engine.syncBargeInState()
                foreground.set(false)
                engine.onAppLifecycleChanged(paused = true)
                assertFalse("Pulse must stay off after lifecycle pause", earcons.pulseActive)
            }
            state.update { it.copy(isHandsFreeMode = false, isGenerating = false) }
            engine.onExitHandsFreeMode()
        } finally {
            stopWorker.set(true)
            worker.join(3_000L)
        }
        assertFalse("Pulse must never remain active after exit", earcons.pulseActive)

        // After release(), further syncBargeInState() calls cannot re-arm barge-in or thinking pulse.
        foreground.set(true)
        state.update { it.copy(isHandsFreeMode = true, isGenerating = true) }
        engine.release()
        engine.syncBargeInState()
        assertFalse(bargeIn.isMonitoring)
        assertFalse(earcons.pulseActive)
    }

    @Test
    fun cancelledThinkingPulseTickDoesNotPlayAfterDeactivationOrNewEarcon() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val player = HandsFreeEarconPlayer(app, thinkingPulseIntervalMs = 15L)
        try {
            // Case A: Deactivate + play(LISTENING) while pulse tick is paused inside onBeforePulse.
            val tickEnteredA = CountDownLatch(1)
            val allowFinishA = CountDownLatch(1)
            val onBeforeCallsA = AtomicInteger(0)
            player.setThinkingPulseActive(true) {
                if (onBeforeCallsA.incrementAndGet() == 1) {
                    tickEnteredA.countDown()
                    allowFinishA.await(3, TimeUnit.SECONDS)
                }
            }
            assertTrue("Expected thinking pulse tick to start", tickEnteredA.await(3, TimeUnit.SECONDS))
            player.setThinkingPulseActive(false)
            player.play(HandsFreeEarcon.LISTENING)
            allowFinishA.countDown()

            // Wait deterministically for queued executor tasks to drain via another short-lived task cycle.
            val drainDeadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (player.pendingEarconForTest() != HandsFreeEarcon.LISTENING && System.nanoTime() < drainDeadline) {
                Thread.yield()
            }
            assertFalse(player.isThinkingPulseActiveForTest())
            assertFalse(
                "Cancelled pulse tick must never overwrite pendingOnLoad with THINKING_PULSE",
                player.pendingEarconForTest() == HandsFreeEarcon.THINKING_PULSE,
            )

            // Case B: Deactivate WITHOUT playing another earcon (playGen unchanged) while pulse tick is in onBeforePulse.
            val playerB = HandsFreeEarconPlayer(app, thinkingPulseIntervalMs = 15L)
            try {
                val tickEnteredB = CountDownLatch(1)
                val allowFinishB = CountDownLatch(1)
                val onBeforeCallsB = AtomicInteger(0)
                playerB.setThinkingPulseActive(true) {
                    if (onBeforeCallsB.incrementAndGet() == 1) {
                        tickEnteredB.countDown()
                        allowFinishB.await(3, TimeUnit.SECONDS)
                    }
                }
                assertTrue("Expected second pulse tick to start", tickEnteredB.await(3, TimeUnit.SECONDS))
                playerB.setThinkingPulseActive(false)
                allowFinishB.countDown()

                // Verify the deactivated tick did not queue THINKING_PULSE even though playGen did not advance.
                // On the single-threaded executor, the next pulse's onBeforePulse runs strictly after tick 1's playNow.
                val settleTick = CountDownLatch(1)
                var pendingAfterCancelledTick: HandsFreeEarcon? = HandsFreeEarcon.THINKING_PULSE
                playerB.setThinkingPulseActive(true) {
                    if (settleTick.count > 0L) {
                        pendingAfterCancelledTick = playerB.pendingEarconForTest()
                        settleTick.countDown()
                    }
                }
                assertTrue("Expected barrier tick on single-threaded executor", settleTick.await(3, TimeUnit.SECONDS))
                assertNull(
                    "Deactivated pulse tick must not queue THINKING_PULSE even when playGen is unchanged",
                    pendingAfterCancelledTick,
                )
                playerB.setThinkingPulseActive(false)
                assertFalse(playerB.isThinkingPulseActiveForTest())
            } finally {
                playerB.release()
            }

            // Case C: release() prevents subsequent setThinkingPulseActive(true) from arming.
            player.release()
            player.setThinkingPulseActive(true)
            assertFalse(player.isThinkingPulseActiveForTest())
        } finally {
            player.release()
        }
    }

    @Test
    fun perEarconBargeInGraceAppliesAcrossStartFromIdleAndNeverShrinks() {
        // 1. Detector: initialGraceMs honored on reset(), and shorter rearm NEVER shrinks active grace deadline.
        val detector = HandsFreeBargeInDetector(BargeInConfig.HARDWARE_AEC)
        detector.reset(nowMs = 1_000L, initialGraceMs = 1_350L) // deadline = 2_350ms
        detector.rearmOnsetGrace(nowMs = 1_100L, graceMs = 700L) // 1_800ms < 2_350ms -> must keep 2_350ms!
        for (t in 1_120L..2_340L step 20L) {
            assertFalse("Longer 1350ms grace must not be shortened at $t", detector.onRmsFrame(0.65f, t))
        }
        // Longer subsequent rearm extends deadline cleanly (2_300 + 800 = 3_100ms).
        detector.rearmOnsetGrace(nowMs = 2_300L, graceMs = 800L)
        for (t in 2_360L..3_080L step 20L) {
            assertFalse("Extended 800ms grace must hold at $t", detector.onRmsFrame(0.65f, t))
        }

        // 2. Pure tracker: SENT -> THINKING chaining adds SENT_TO_THINKING_GAP_MS.
        val graceTracker = HandsFreeEarconGraceTracker()
        assertEquals(550L, graceTracker.recordScheduled(HandsFreeEarcon.SENT, nowMs = 1_000L))
        assertEquals(
            HandsFreeEarconCatalog.bargeInGraceMsFor(HandsFreeEarcon.THINKING) + SENT_TO_THINKING_GAP_MS,
            graceTracker.recordScheduled(HandsFreeEarcon.THINKING, nowMs = 1_020L),
        )
        assertEquals(1_260L, graceTracker.remainingGraceMs(nowMs = 1_030L))

        // 3. Engine integration: SENT -> THINKING, NEEDS_INPUT, and CONFIRMED all propagate full grace into startWithOnsetGrace.
        val earcons = RecordingEarconSink()
        val bargeIn = RecordingBargeInController()
        val allowOnce = PermissionOption("opt-once", "Allow once", "allow_once")
        val deny = PermissionOption("opt-deny", "Deny", "reject_once")
        val perm = TimelineItem.Permission("p-1", 42uL, "Run tests", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-grace",
                isHandsFreeMode = true,
                isGenerating = false,
            ),
        )
        var activeSpeech = false
        val engine = HandsFreeModeV2Engine(
            state = state,
            earcons = earcons,
            bargeIn = bargeIn,
            callbacks = HandsFreeModeV2Callbacks(
                isAppInForeground = { true },
                hasRecordAudioPermission = { true },
                hasActiveSpeech = { activeSpeech },
                onStartListening = {},
                onCancelListening = {},
                onStopSpeaking = {},
                onSpeakElicitation = {
                    activeSpeech = true
                    state.update { it.copy(isSpeaking = true) }
                },
                onCancelTurn = {},
                onResolvePermission = { _, _, _ ->
                    activeSpeech = false
                    state.update { it.copy(items = emptyList(), isSpeaking = false, isGenerating = true) }
                },
                onResolveElicitation = { _, _, _ -> },
                onScheduleRelistenForElicitation = {},
            ),
        )

        // SENT -> onTurnStarted() (bargeIn not yet monitoring) -> isGenerating = true -> syncBargeInState().
        engine.onPromptDispatched()
        engine.onTurnStarted()
        state.update { it.copy(isGenerating = true) }
        engine.syncBargeInState()
        val thinkingStartGrace = bargeIn.startInitialGraces.last()
        assertNotNull("Fresh bargeIn.start must receive THINKING + chaining grace", thinkingStartGrace)
        assertTrue(
            "Expected >= 1150ms grace after SENT->THINKING, got $thinkingStartGrace",
            (thinkingStartGrace ?: 0L) >= 1_150L,
        )

        // Real-time onBeforePlay callback while monitoring rearms with earcon's full grace.
        val rearmsBefore = bargeIn.rearmGraces.size
        earcons.onBeforePlayListener?.invoke(HandsFreeEarcon.THINKING)
        assertEquals(rearmsBefore + 1, bargeIn.rearmGraces.size)
        assertEquals(HandsFreeEarconCatalog.bargeInGraceMsFor(HandsFreeEarcon.THINKING), bargeIn.rearmGraces.last())

        // NEEDS_INPUT announcement -> bargeIn starts with >= 1050ms grace.
        bargeIn.stop()
        state.update { it.copy(isGenerating = true, isSpeaking = false, items = listOf(perm)) }
        engine.onInteractiveItemsChanged(state.value.items, state.value.sessionId)
        val needsInputGrace = bargeIn.startInitialGraces.last()
        assertTrue(
            "Expected >= 950ms grace after NEEDS_INPUT, got $needsInputGrace",
            (needsInputGrace ?: 0L) >= 950L,
        )

        // Spoken "allow" -> CONFIRMED (1350ms) -> resolves permission -> bargeIn starts with >= 1250ms grace.
        engine.prepareForListening()
        state.update { it.copy(isListening = false, isSpeaking = false) }
        assertTrue(engine.tryConsumeSpokenAnswer("allow", state.value.items))
        val confirmedGrace = bargeIn.startInitialGraces.last()
        assertTrue(
            "Expected >= 1250ms grace after CONFIRMED, got $confirmedGrace",
            (confirmedGrace ?: 0L) >= 1_250L,
        )
    }

    @Test
    fun voiceControllerHandlesTtsInitFailureBoundsPendingQueueAndRejectsPostReleaseChunks() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val voice = VoiceController(app)
        var drainedCount = 0
        voice.onSpeechDrained = { drainedCount += 1 }
        try {
            // While TTS is not yet initialized, pending queue is capped instead of growing unboundedly.
            repeat(100) { idx ->
                voice.appendResponseChunk("Sentence number $idx is ready. ")
            }
            assertEquals(64, voice.pendingUtteranceCountForTest())
            assertTrue(voice.hasActiveSpeech())

            // Simulate TextToSpeech.ERROR init failure -> clears queue, shuts down failed engine, unblocks Hands-Free Mode.
            val ttsInstance = ShadowTextToSpeech.getLastTextToSpeechInstance()
            assertNotNull("Expected TextToSpeech instance", ttsInstance)
            val shadowTts = shadowOf(ttsInstance)
            shadowTts.onInitListener.onInit(TextToSpeech.ERROR)
            ShadowLooper.idleMainLooper()

            assertTrue("Failed TextToSpeech engine must be shut down", shadowTts.isShutdown)
            assertEquals(0, voice.pendingUtteranceCountForTest())
            assertFalse("hasActiveSpeech must clear after TTS init failure", voice.hasActiveSpeech())
            assertEquals("onSpeechDrained must unblock waiting listeners when queued utterances drop on TTS failure", 1, drainedCount)

            // Subsequent speech calls after TTS init failure must NOT re-queue or stall hasActiveSpeech().
            voice.appendResponseChunk("Another streamed sentence. ")
            voice.flushResponseSpeech()
            voice.speakFullText("Approve running cargo test?")
            assertEquals(0, voice.pendingUtteranceCountForTest())
            assertFalse(voice.hasActiveSpeech())
        } finally {
            voice.release()
        }

        // Post-release chunks must be dropped cleanly without accumulating in pendingUtterances.
        val voiceAfterRelease = VoiceController(app)
        voiceAfterRelease.release()
        voiceAfterRelease.appendResponseChunk("Late chunk after release. ")
        voiceAfterRelease.flushResponseSpeech()
        voiceAfterRelease.speakFullText("Late elicitation after release.")
        assertEquals(0, voiceAfterRelease.pendingUtteranceCountForTest())
        assertFalse(voiceAfterRelease.hasActiveSpeech())
    }

    @Test
    fun onBeginningOfSpeechNeverShortensPauseGraceCommitDeadlineAndOnlyExtendsNearExpiry() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voiceState = MutableStateFlow(VoiceUiState())
        val speechInput = SpeechInputController(app, Handler(Looper.getMainLooper()), voiceState)
        try {
            val finals = mutableListOf<String>()
            speechInput.startListening(
                onFinalResult = { finals += it },
                onError = {},
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
                utterancePauseGraceMs = HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnReadyForSpeech(Bundle())
            shadowRec.triggerOnPartialResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("check the logs")) },
            )
            // Recognizer cuts off 300ms after last partial -> remaining pause grace = 2_500ms.
            ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS)
            shadowRec.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("check the logs")) },
            )
            assertTrue(finals.isEmpty())

            // Segment 2 restarts (80ms) and onBeginningOfSpeech fires 200ms after cutoff (2_300ms still remaining!).
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS)
            shadowRec.triggerOnReadyForSpeech(Bundle())
            speechInput.recognitionListenerForTest?.onBeginningOfSpeech()

            // Advance 1_600ms (total 1_800ms since cutoff): past buggy 200 + 1_400 = 1_600ms, still before 2_500ms!
            ShadowLooper.idleMainLooper(1_600, TimeUnit.MILLISECONDS)
            assertTrue("Early onBeginningOfSpeech must NOT shorten the 2.5s pause-grace timer", finals.isEmpty())
            assertTrue(voiceState.value.isListening)

            // Now only 700ms remain (< 1_400ms): onBeginningOfSpeech genuinely extends deadline to +1_400ms from now.
            speechInput.recognitionListenerForTest?.onBeginningOfSpeech()
            ShadowLooper.idleMainLooper(900, TimeUnit.MILLISECONDS)
            assertTrue("Late onBeginningOfSpeech near expiry must extend the pause-grace timer", finals.isEmpty())
            assertTrue(voiceState.value.isListening)

            // After the extended deadline expires, commits once cleanly.
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS)
            assertEquals(listOf("check the logs"), finals)
            assertFalse(voiceState.value.isListening)
        } finally {
            speechInput.release()
        }
    }
}
