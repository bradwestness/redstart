package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.os.Bundle
import android.speech.RecognitionService
import android.speech.SpeechRecognizer
import androidx.test.core.app.ApplicationProvider
import kotlin.math.PI
import kotlin.math.sin
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowSpeechRecognizer
import java.util.concurrent.TimeUnit

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeVoiceTuningTest {
    private fun registerFakeRecognitionService(app: Application) {
        val component = ComponentName("com.example.speech", "com.example.speech.FakeRecognitionService")
        val pm = shadowOf(app.packageManager)
        pm.addServiceIfNotPresent(component)
        pm.addIntentFilterForService(component, IntentFilter(RecognitionService.SERVICE_INTERFACE))
    }

    private fun sineWaveFrame(freqHz: Double, amplitude: Double, sampleCount: Int = 320, phaseOffset: Int = 0): ShortArray {
        val sampleRate = 16_000.0
        return ShortArray(sampleCount) { i ->
            val v = amplitude * sin(2.0 * PI * freqHz * (phaseOffset + i) / sampleRate)
            (v * Short.MAX_VALUE).toInt().coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt()).toShort()
        }
    }

    @Test
    fun speechBandHighPassFilterAttenuatesLowFrequencyRoadRumbleAndDcWhilePassingSpeech() {
        val dcFilter = SpeechBandHighPassFilter()
        val dcBias = ShortArray(320) { (Short.MAX_VALUE * 0.4).toInt().toShort() }
        // Let 1st-order HPF settle over a couple frames; steady DC offset should vanish.
        dcFilter.computeNormalizedRms(dcBias, dcBias.size)
        dcFilter.computeNormalizedRms(dcBias, dcBias.size)
        val settledDcRms = dcFilter.computeNormalizedRms(dcBias, dcBias.size)
        assertTrue("DC mic bias must be strongly attenuated, got $settledDcRms", settledDcRms < 0.02f)

        val rumbleFilter = SpeechBandHighPassFilter()
        var rumbleRms = 0f
        for (frame in 0 until 5) {
            val samples = sineWaveFrame(freqHz = 60.0, amplitude = 0.5, phaseOffset = frame * 320)
            rumbleRms = rumbleFilter.computeNormalizedRms(samples, samples.size)
        }
        val rawRumbleRms = HandsFreeBargeInDetector.computeNormalizedRms(
            sineWaveFrame(freqHz = 60.0, amplitude = 0.5),
            320,
        )
        assertTrue(
            "60 Hz road/engine rumble must be attenuated > 70% (filtered=$rumbleRms, raw=$rawRumbleRms)",
            rumbleRms < rawRumbleRms * 0.30f,
        )

        val voiceFilter = SpeechBandHighPassFilter()
        var voiceRms = 0f
        for (frame in 0 until 5) {
            val samples = sineWaveFrame(freqHz = 1_000.0, amplitude = 0.5, phaseOffset = frame * 320)
            voiceRms = voiceFilter.computeNormalizedRms(samples, samples.size)
        }
        val rawVoiceRms = HandsFreeBargeInDetector.computeNormalizedRms(
            sineWaveFrame(freqHz = 1_000.0, amplitude = 0.5),
            320,
        )
        assertTrue(
            "1 kHz speech-band energy must pass cleanly (filtered=$voiceRms, raw=$rawVoiceRms)",
            voiceRms > rawVoiceRms * 0.85f,
        )
    }

    @Test
    fun bargeInDetectorRejectsRhythmicClicksGcStallsAndInterSentenceFloorCollapse() {
        val detector = HandsFreeBargeInDetector(BargeInConfig.HARDWARE_AEC)
        detector.reset(nowMs = 0L)
        for (t in 0L..900L step 20L) {
            assertFalse(detector.onRmsFrame(0.05f, t))
        }

        // Rhythmic 20ms clicks separated by 40ms quiet gaps over 1 second must NOT falsely accumulate into 520ms speech.
        for (t in 920L..1_920L step 20L) {
            val rms = if ((t - 920L) % 60L == 0L) 0.45f else 0.03f
            assertFalse("Rhythmic cabin clicks must not trigger barge-in at $t", detector.onRmsFrame(rms, t))
        }

        // A single noisy frame followed by a 700ms GC stall and another noisy frame must NOT trigger barge-in.
        assertFalse(detector.onRmsFrame(0.50f, 2_000L))
        assertFalse(detector.onRmsFrame(0.50f, 2_700L))

        // Asymmetric noise floor: rises promptly on loud highway noise and holds elevated across a 240ms TTS pause.
        val beforeHighway = detector.currentNoiseFloor()
        for (t in 2_800L..3_200L step 20L) {
            assertFalse(detector.onRmsFrame(0.14f, t))
        }
        val peakFloor = detector.currentNoiseFloor()
        assertTrue("Noise floor should adapt upward on highway noise ($beforeHighway -> $peakFloor)", peakFloor > 0.10f)
        for (t in 3_220L..3_460L step 20L) {
            assertFalse(detector.onRmsFrame(0.02f, t))
        }
        val afterShortPause = detector.currentNoiseFloor()
        assertTrue(
            "Asymmetric floor must decay slowly across brief TTS pauses (peak=$peakFloor, after=$afterShortPause)",
            afterShortPause > peakFloor * 0.65f,
        )
    }

    @Test
    fun handsFreeModeUtterancePauseGraceStitchesMidSentencePausesAndSupportsImmediateTapSend() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voice = VoiceController(app)
        try {
            val finals = mutableListOf<String>()
            val errors = mutableListOf<String>()

            // 1. Mid-sentence pause: Segment 1 finishes -> 1.1s pause -> Segment 2 continues -> commits combined prompt.
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
                utterancePauseGraceMs = HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnReadyForSpeech(Bundle())
            shadowRec.triggerOnPartialResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("how can I learn oh my pi")) },
            )
            ShadowLooper.idleMainLooper(800, TimeUnit.MILLISECONDS)
            shadowRec.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("how can I learn oh my pi")) },
            )

            // Must NOT cut off immediately; partialTranscript retains Segment 1 while waiting in pause grace.
            assertTrue("Must not auto-send immediately on mid-sentence pause", finals.isEmpty())
            assertTrue(voice.state.value.isListening)
            assertEquals("how can I learn oh my pi", voice.state.value.partialTranscript)

            // Recognizer restarts quickly (80ms) and catches continuation after a 1.1s pause.
            ShadowLooper.idleMainLooper(1_100, TimeUnit.MILLISECONDS)
            assertTrue("Must still be listening during pause grace", voice.state.value.isListening)
            assertTrue(finals.isEmpty())

            shadowRec.triggerOnReadyForSpeech(Bundle())
            shadowRec.triggerOnPartialResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("coming from Claude and Codex")) },
            )
            assertEquals(
                "how can I learn oh my pi coming from Claude and Codex",
                voice.state.value.partialTranscript,
            )
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS)
            shadowRec.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("coming from Claude and Codex")) },
            )
            assertTrue("Must wait out pause grace after Segment 2 as well", finals.isEmpty())

            // Wait for remaining pause grace -> commits the full stitched sentence once!
            ShadowLooper.idleMainLooper(HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS + 100L, TimeUnit.MILLISECONDS)
            assertEquals(listOf("how can I learn oh my pi coming from Claude and Codex"), finals)
            assertFalse(voice.state.value.isListening)
            assertTrue(errors.isEmpty())

            // 2. Tap-to-send (`stopListening`) during pause grace commits immediately without waiting!
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
                utterancePauseGraceMs = HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec2 = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec2.triggerOnReadyForSpeech(Bundle())
            shadowRec2.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("check git status")) },
            )
            assertEquals(1, finals.size)
            assertTrue(voice.state.value.isListening)

            voice.stopListening()
            ShadowLooper.idleMainLooper()
            assertEquals(listOf("how can I learn oh my pi coming from Claude and Codex", "check git status"), finals)
            assertFalse(voice.state.value.isListening)

            // 3. Cancel during pause grace drops pending commit cleanly (never fires later!).
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
                utterancePauseGraceMs = HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec3 = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec3.triggerOnReadyForSpeech(Bundle())
            shadowRec3.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("never mind")) },
            )
            voice.cancelListening()
            ShadowLooper.idleMainLooper(HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS + 500L, TimeUnit.MILLISECONDS)
            assertEquals("Cancelled pause-grace utterance must never dispatch", 2, finals.size)
        } finally {
            voice.release()
        }
    }

    @Test
    fun speechBeginExtendsPauseGraceOnceAndAdaptiveDelayAvoidsDoubleWaiting() {
        val acc = ContinuousSpeechAccumulator()
        acc.reset(continuous = false, keepListeningOnSilence = true, utterancePauseGraceMs = HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS)

        // When recognizer already waited 2.5s after last partial, remaining grace clamps to 800ms instead of 2.8s.
        acc.updatePartial("run cargo test", nowMs = 1_000L)
        assertEquals(800L, acc.computeCommitDelayMs(nowMs = 3_500L))
        // Duplicate unchanged partial must not reset silence clock.
        acc.updatePartial("run cargo test", nowMs = 3_400L)
        assertEquals(800L, acc.computeCommitDelayMs(nowMs = 3_500L))
        // Aggressive 900ms cutoff gets full remaining 1.9s grace.
        assertEquals(1_900L, acc.computeCommitDelayMs(nowMs = 1_900L))

        // Mid-utterance restart uses fast 80ms delay (vs 350ms idle silence delay).
        assertEquals(null, acc.onSegmentResult("run cargo test"))
        assertEquals(HANDS_FREE_MID_UTTERANCE_RESTART_DELAY_MS, acc.silenceRestartDelayMs())
        // onBeginningOfSpeech can defer commit at most once per silence window so road noise can't stall forever.
        assertTrue(acc.shouldExtendCommitOnSpeechBegin())
        assertFalse(acc.shouldExtendCommitOnSpeechBegin())

        // HandsFree coordinator enables pause grace for normal chat dictation, disables it (0L) for short elicitation answers.
        val normalHandsFree = RedstartUiState(isConnected = true, sessionId = "s1", isHandsFreeMode = true)
        assertEquals(HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS, handsFreeUtterancePauseGraceMs(normalHandsFree))
        val elicitationHandsFree = normalHandsFree.copy(
            items = listOf(TimelineItem.Permission("p1", 1uL, "Approve?", emptyList())),
        )
        assertEquals(0L, handsFreeUtterancePauseGraceMs(elicitationHandsFree))
        assertEquals(0L, handsFreeUtterancePauseGraceMs(normalHandsFree.copy(isHandsFreeMode = false)))
    }

    @Test
    fun handsFreeModeCoordinatorStitchesTwoSegmentsEndToEndAndSendsOnce() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val sentPrompts = mutableListOf<String>()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-stitch",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isHandsFreeMode = false,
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
                onSendPrompt = { text, _ -> sentPrompts += text },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
            ),
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            assertTrue(coordinator.enterHandsFreeMode())
            ShadowLooper.idleMainLooper()
            assertTrue(state.value.isListening)

            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnReadyForSpeech(Bundle())
            shadowRec.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("tweak hands-free mode")) },
            )
            // Short pause, then user continues speaking.
            ShadowLooper.idleMainLooper(900, TimeUnit.MILLISECONDS)
            assertTrue(sentPrompts.isEmpty())

            shadowRec.triggerOnReadyForSpeech(Bundle())
            shadowRec.triggerOnResults(
                Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("so it stops cutting me off")) },
            )
            ShadowLooper.idleMainLooper(HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS + 100L, TimeUnit.MILLISECONDS)

            assertEquals(listOf("tweak hands-free mode so it stops cutting me off"), sentPrompts)
            assertFalse(state.value.isListening)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun phaseEarconTrackerPlaysDistinctStatusCuesAndDebouncesOptimisticTurnStart() {
        val tracker = HandsFreePhaseEarconTracker()
        val base = RedstartUiState(isConnected = true, sessionId = "s1", isHandsFreeMode = true)

        // Optimistic onTurnStarted plays THINKING once; immediate sync while isGenerating is still false does NOT reset/double-play.
        assertEquals(HandsFreeEarcon.THINKING, tracker.onTurnStarted(nowMs = 1_000L))
        assertEquals(HandsFreePhase.THINKING to null, tracker.onStateSynced(base.copy(isGenerating = false), true, nowMs = 1_050L))
        assertEquals(HandsFreePhase.THINKING to null, tracker.onStateSynced(base.copy(isGenerating = true), true, nowMs = 1_080L))

        // Transitioning to PAUSED plays PAUSED; staying PAUSED does not repeat.
        assertEquals(HandsFreePhase.PAUSED to HandsFreeEarcon.PAUSED, tracker.onStateSynced(base.copy(handsFreeModePaused = true), true, nowMs = 2_000L))
        assertEquals(HandsFreePhase.PAUSED to null, tracker.onStateSynced(base.copy(handsFreeModePaused = true), true, nowMs = 2_200L))

        // Dropping connection plays OFFLINE; backgrounding resets tracker cleanly.
        assertEquals(HandsFreePhase.DISCONNECTED to HandsFreeEarcon.OFFLINE, tracker.onStateSynced(base.copy(isConnected = false), true, nowMs = 3_000L))
        assertEquals(null to null, tracker.onStateSynced(base.copy(isConnected = false), false, nowMs = 3_100L))
        // Entering while already disconnected does not spuriously play OFFLINE.
        assertEquals(HandsFreePhase.DISCONNECTED to null, tracker.onStateSynced(base.copy(isConnected = false), true, nowMs = 3_200L))
    }

    @Test
    fun thinkingPulseArmsDuringActiveThinkingAndRearmsBargeInGraceBeforePlaying() {
        val played = mutableListOf<HandsFreeEarcon>()
        var pulseActive = false
        var pulseCallback: (() -> Unit)? = null
        val earcons = object : HandsFreeEarconSink {
            override fun play(earcon: HandsFreeEarcon) {
                played += earcon
            }
            override fun setThinkingPulseActive(active: Boolean, onBeforePulse: (() -> Unit)?) {
                pulseActive = active
                pulseCallback = if (active) onBeforePulse else null
            }
            override fun release() = Unit
        }
        var rearmCalls = 0
        val bargeIn = object : HandsFreeBargeInController {
            override var isMonitoring: Boolean = false
            override fun start(onBargeInDetected: () -> Unit) {
                isMonitoring = true
            }
            override fun rearmOnsetGrace(graceMs: Long?) {
                rearmCalls += 1
            }
            override fun stop() {
                isMonitoring = false
            }
            override fun release() = stop()
        }
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-pulse",
                isHandsFreeMode = true,
                isGenerating = false,
            ),
        )
        val engine = HandsFreeModeV2Engine(
            state = state,
            earcons = earcons,
            bargeIn = bargeIn,
            callbacks = HandsFreeModeV2Callbacks(
                isAppInForeground = { true },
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
        engine.onTurnStarted()
        state.update { it.copy(isGenerating = true) }
        engine.syncBargeInState()
        assertEquals(listOf(HandsFreeEarcon.THINKING), played)
        assertTrue("Thinking pulse must be active while generating silently", pulseActive)

        // Periodic pulse callback must rearm barge-in onset grace so the chime never self-triggers barge-in.
        val before = rearmCalls
        pulseCallback?.invoke()
        assertEquals(before + 1, rearmCalls)

        // Switching to SPEAKING or PAUSED stops the periodic thinking pulse immediately.
        state.update { it.copy(isSpeaking = true) }
        engine.syncBargeInState()
        assertFalse("Thinking pulse must stop once TTS starts speaking", pulseActive)

        state.update { it.copy(isSpeaking = false, isGenerating = false, handsFreeModePaused = true) }
        engine.onPauseChanged(paused = true)
        assertTrue("Pausing must emit PAUSED earcon", HandsFreeEarcon.PAUSED in played)
        assertFalse(pulseActive)
    }
}
