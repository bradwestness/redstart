package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.media.AudioManager
import android.os.Bundle
import android.speech.RecognitionService
import android.speech.SpeechRecognizer
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowSpeechRecognizer
import uniffi.redstart_core.RedstartEvent
import java.util.concurrent.TimeUnit

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeVoiceRegressionTest {

    private fun registerFakeRecognitionService(app: Application) {
        val component = ComponentName("com.example.speech", "com.example.speech.FakeRecognitionService")
        val pm = shadowOf(app.packageManager)
        pm.addServiceIfNotPresent(component)
        pm.addIntentFilterForService(component, IntentFilter(RecognitionService.SERVICE_INTERFACE))
    }

    @Test
    fun voiceControllerRetriesRecognizerBusyOnceInSingleUtteranceMode() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voice = VoiceController(app)
        try {
            val finals = mutableListOf<String>()
            val errors = mutableListOf<String>()

            // Hands-Free Mode single-utterance listening (`continuousUntilStopped = false`)
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
            )
            ShadowLooper.idleMainLooper()

            val recognizer = ShadowSpeechRecognizer.getLatestSpeechRecognizer()
            assertNotNull("Expected SpeechRecognizer to be created", recognizer)
            val shadowRec = shadowOf(recognizer)
            assertTrue(voice.state.value.isListening)

            // First ERROR_RECOGNIZER_BUSY (e.g. right after hold-to-talk cancel + Hands-Free Mode start)
            // must NOT drop to READY; it must schedule a 250ms retry.
            shadowRec.triggerOnError(SpeechRecognizer.ERROR_RECOGNIZER_BUSY)
            assertTrue("First BUSY error must stay listening while retry is scheduled", voice.state.value.isListening)
            assertTrue("First BUSY error must not surface an error", errors.isEmpty())

            // Advance past the 250ms retry delay and verify recognizer restarts and delivers final text.
            ShadowLooper.idleMainLooper(260, TimeUnit.MILLISECONDS)
            shadowRec.triggerOnReadyForSpeech(Bundle())
            val resultsBundle = Bundle().apply {
                putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("check server logs"))
            }
            shadowRec.triggerOnResults(resultsBundle)
            assertEquals(listOf("check server logs"), finals)
            assertTrue(errors.isEmpty())
            assertFalse(voice.state.value.isListening)

            // Consecutive ERROR_RECOGNIZER_BUSY without onReadyForSpeech must only retry once (no infinite loop).
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
            )
            ShadowLooper.idleMainLooper()
            val retryShadow = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            retryShadow.triggerOnError(SpeechRecognizer.ERROR_RECOGNIZER_BUSY)
            assertTrue(voice.state.value.isListening)
            assertTrue(errors.isEmpty())

            ShadowLooper.idleMainLooper(260, TimeUnit.MILLISECONDS)
            retryShadow.triggerOnError(SpeechRecognizer.ERROR_RECOGNIZER_BUSY)
            assertEquals(listOf("Speech recognizer busy"), errors)
            assertFalse(voice.state.value.isListening)
        } finally {
            voice.release()
        }
    }

    @Test
    fun voiceControllerAlwaysListeningSurvivesRepeatedSilenceThenAutoSends() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voice = VoiceController(app)
        try {
            val finals = mutableListOf<String>()
            val errors = mutableListOf<String>()

            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            assertTrue(voice.state.value.isListening)

            // Repeated healthy silence timeouts (>=1.5s after onReadyForSpeech) and empty results keep the mic live.
            repeat(3) {
                shadowRec.triggerOnReadyForSpeech(Bundle())
                ShadowLooper.idleMainLooper(ALWAYS_LISTEN_HEALTHY_DURATION_MS + 100L, TimeUnit.MILLISECONDS)
                shadowRec.triggerOnError(SpeechRecognizer.ERROR_SPEECH_TIMEOUT)
                assertTrue("Must remain listening after healthy silence timeout", voice.state.value.isListening)
                ShadowLooper.idleMainLooper(360, TimeUnit.MILLISECONDS)
            }
            shadowRec.triggerOnReadyForSpeech(Bundle())
            ShadowLooper.idleMainLooper(ALWAYS_LISTEN_HEALTHY_DURATION_MS + 100L, TimeUnit.MILLISECONDS)
            shadowRec.triggerOnResults(Bundle().apply { putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("")) })
            assertTrue("Must remain listening after healthy empty silence result", voice.state.value.isListening)
            ShadowLooper.idleMainLooper(360, TimeUnit.MILLISECONDS)

            // Speaking a real utterance immediately delivers and stops until TTS/turn finishes.
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("deploy the debug build"))
                },
            )
            assertEquals(listOf("deploy the debug build"), finals)
            assertTrue(errors.isEmpty())
            assertFalse(voice.state.value.isListening)
        } finally {
            voice.release()
        }
    }

    @Test
    fun speechSuppressionClearsOnHandsFreeModeEntryToggleSpeakAndRemoteTurnAfterFinalization() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                isGenerating = true,
            ),
        )
        val voice = VoiceController(app)
        val recorder = AudioClipRecorder(app)
        val turnGen = 1L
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

        fun listeningAttempted(): Boolean =
            state.value.isListening || state.value.bannerMessage?.contains("speech recognition", ignoreCase = true) == true

        try {
            // 1. Mid-turn stopSpeaking suppresses Turn 1, but entering Hands-Free Mode clears suppression.
            coordinator.stopSpeaking()
            coordinator.appendResponseChunk("Muted before hands-free mode. ")
            assertFalse("Turn 1 must be muted after stopSpeaking", voice.hasActiveSpeech())

            assertTrue(coordinator.enterHandsFreeMode())
            coordinator.appendResponseChunk("Resumed after entering hands-free mode. ")
            assertTrue("Entering Hands-Free Mode must clear turn speech suppression", voice.hasActiveSpeech())

            // 2. Suppressed turn stays suppressed across late chunks AND duplicate TurnFinished/finalizePromptTurn,
            // then a subsequent remote/scheduled turn on the same turnGen clears suppression and auto-relistens.
            coordinator.stopSpeaking()
            assertFalse(voice.hasActiveSpeech())

            // Late in-flight chunk before TurnFinished (e.g. after cancelActiveTurn set isGenerating=false)
            // must NOT unmute Turn 1.
            state.update { it.copy(isGenerating = false) }
            coordinator.onIncomingTurnActivity(wasGenerating = false)
            state.update { it.copy(isGenerating = true) }
            coordinator.appendResponseChunk("Late chunk before TurnFinished. ")
            assertFalse("Late chunk before finalization must stay suppressed", voice.hasActiveSpeech())

            // First flush (TurnFinished) marks the suppressed turn finalized without relistening.
            state.update { it.copy(isGenerating = false, bannerMessage = null) }
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            // Second flush (finalizePromptTurn for the same turn) must ALSO stay suppressed.
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertFalse("Suppressed turn must not auto-relisten on duplicate finalize", listeningAttempted())

            // Now a new remote/scheduled turn starts on the SAME turnGen (no UserTextDelta).
            coordinator.onIncomingTurnActivity(wasGenerating = false)
            state.update { it.copy(isGenerating = true, bannerMessage = null) }
            coordinator.appendResponseChunk("Scheduled task completed cleanly. ")
            assertTrue("Subsequent remote turn after finalization must speak", voice.hasActiveSpeech())

            voice.stopSpeaking()
            state.update { it.copy(isGenerating = false) }
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = true)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertTrue("Subsequent remote turn must auto-relisten on completion", listeningAttempted())

            // 3. After a cancelled/suppressed turn, toggleSpeakTurn clears suppression so onSpeechDrained relistens.
            coordinator.cancelPushToTalk()
            state.update { it.copy(isGenerating = true, bannerMessage = null) }
            coordinator.stopSpeaking()
            state.update { it.copy(isGenerating = false) }
            coordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = false)

            coordinator.toggleSpeakTurn("a-1", "Replayed answer")
            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertTrue("toggleSpeakTurn playback drain must auto-relisten in hands-free mode", listeningAttempted())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun viewModelRemoteTurnSpeaksFirstTextDeltaAfterCancelledTurnFinalizes() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        app.getSharedPreferences("redstart_prefs", android.content.Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val voiceField = RedstartViewModel::class.java.getDeclaredField("voice").apply { isAccessible = true }
            val voice = voiceField.get(vm) as VoiceController
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val epoch = (epochField.get(vm) as java.util.concurrent.atomic.AtomicLong).get()

            stateFlow.update {
                it.copy(
                    isConnected = true,
                    sessionId = "sess-remote",
                    voiceRepliesEnabled = true,
                    handsFreeEnabled = true,
                    isGenerating = true,
                )
            }

            // Simulate user stopping/cancelling Turn 1 and Turn 1 finishing.
            vm.stopSpeaking()
            vm.eventCoordinator.handleEvent(epoch, RedstartEvent.TextDelta("sess-remote", "Late muted text. "))
            assertFalse("Muted turn must not enqueue speech", voice.hasActiveSpeech())

            vm.eventCoordinator.handleEvent(epoch, RedstartEvent.TurnFinished("sess-remote", "cancelled"))
            assertFalse(vm.state.value.isGenerating)

            // Remote/scheduled Turn 2 begins directly with a single TextDelta (no UserTextDelta / ThoughtDelta).
            vm.eventCoordinator.handleEvent(epoch, RedstartEvent.TextDelta("sess-remote", "Remote turn reply. "))
            assertTrue(vm.state.value.isGenerating)
            assertTrue("First TextDelta of subsequent remote turn must be spoken", voice.hasActiveSpeech())
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun voiceControllerRapidFailureTripsCircuitBreakerDeliversPartialsAndHonorsCanRestart() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voice = VoiceController(app)
        try {
            val finals = mutableListOf<String>()
            val errors = mutableListOf<String>()

            // 1. Immediate errors without onReadyForSpeech back off and trip after 5 rapid failures.
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            val backoffDelays = listOf(710L, 1_510L, 3_010L, 3_010L)
            for (delayMs in backoffDelays) {
                shadowRec.triggerOnError(SpeechRecognizer.ERROR_NO_MATCH)
                assertTrue("Should still be listening before circuit breaker trips", voice.state.value.isListening)
                ShadowLooper.idleMainLooper(delayMs, TimeUnit.MILLISECONDS)
            }
            // 5th consecutive rapid failure trips circuit breaker cleanly without spinning forever.
            shadowRec.triggerOnError(SpeechRecognizer.ERROR_NO_MATCH)
            assertFalse("5th rapid failure must stop listening", voice.state.value.isListening)
            assertTrue("Circuit breaker must not surface a spurious error", errors.isEmpty())

            // 2. Non-empty partial transcript followed by ERROR_NO_MATCH is delivered immediately.
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
            )
            ShadowLooper.idleMainLooper()
            val shadowRec2 = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec2.triggerOnReadyForSpeech(Bundle())
            shadowRec2.triggerOnPartialResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("run the test suite"))
                },
            )
            shadowRec2.triggerOnError(SpeechRecognizer.ERROR_NO_MATCH)
            assertEquals(listOf("run the test suite"), finals)
            assertFalse(voice.state.value.isListening)

            // 3. canRestart = { false } aborts scheduled continuous restart cleanly without restarting.
            var allowRestart = true
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = false,
                keepListeningOnSilence = true,
                canRestart = { allowRestart },
            )
            ShadowLooper.idleMainLooper()
            val shadowRec3 = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec3.triggerOnReadyForSpeech(Bundle())
            ShadowLooper.idleMainLooper(ALWAYS_LISTEN_HEALTHY_DURATION_MS + 100L, TimeUnit.MILLISECONDS)
            shadowRec3.triggerOnError(SpeechRecognizer.ERROR_SPEECH_TIMEOUT)
            assertTrue(voice.state.value.isListening)
            allowRestart = false
            ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS)
            assertFalse("Backgrounded/paused restart must abort listening cleanly", voice.state.value.isListening)
        } finally {
            voice.release()
        }
    }

    @Test
    fun voiceCoordinatorYieldsPassiveListeningOnTurnStartIncomingAndSyncedTurns() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                isHandsFreeMode = true,
                isListening = true,
                partialTranscript = "",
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
            // 1. Incoming remote turn while passively listening cancels mic so TTS speaks.
            coordinator.onIncomingTurnActivity(wasGenerating = false)
            assertFalse("Passive Hands-Free Mode mic must yield to incoming turn", state.value.isListening)
            state.update { it.copy(isGenerating = true) }
            coordinator.appendResponseChunk("Remote turn response. ")
            assertTrue("Incoming turn must speak after passive mic yields", voice.hasActiveSpeech())

            // 2. Active user utterance (non-blank partialTranscript) is NOT clobbered by incoming activity.
            voice.stopSpeaking()
            state.update { it.copy(isGenerating = false, isListening = true, partialTranscript = "check build") }
            coordinator.onIncomingTurnActivity(wasGenerating = false)
            assertTrue("Active spoken partial must not be cancelled", state.value.isListening)

            // 3. onTurnStarted cancels active listening unconditionally.
            coordinator.onTurnStarted()
            assertFalse("onTurnStarted must cancel active listening", state.value.isListening)

            // 4. Reconnect/sync active turns: false->true cancels passive mic; true->false resumes listening.
            state.update { it.copy(isGenerating = true, isListening = true, partialTranscript = "") }
            coordinator.onSyncedActiveTurnState(wasGenerating = false, isGenerating = true)
            assertFalse("Synced active turn must cancel passive listening", state.value.isListening)

            state.update { it.copy(isGenerating = false, isListening = false) }
            coordinator.onSyncedActiveTurnState(wasGenerating = true, isGenerating = false)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Synced turn completion must resume Hands-Free Mode listening", state.value.isListening)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun voiceCoordinatorExitsHandsFreeModeOnRevokedPermissionAndStopsMicOnPauseOrBackground() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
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
                onSendPrompt = { _, _ -> },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
            ),
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // 1. Without RECORD_AUDIO permission, resuming Hands-Free Mode exits cleanly and shows visible banner.
            coordinator.resumeHandsFreeModeListeningIfEligible()
            assertFalse("Missing RECORD_AUDIO must exit Hands-Free Mode", state.value.isHandsFreeMode)
            assertFalse(state.value.isListening)
            assertEquals("Microphone permission required", state.value.bannerMessage)

            // 2. Grant permission, re-enter Hands-Free Mode, then pause (split-screen/call): mic must stop and stay off.
            shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
            state.update { it.copy(bannerMessage = null) }
            assertTrue(coordinator.enterHandsFreeMode())
            ShadowLooper.idleMainLooper()
            assertTrue(state.value.isListening)

            coordinator.onAppLifecycleChanged(paused = true, backgrounded = false)
            assertFalse("onPause must cancel Hands-Free Mode mic immediately", state.value.isListening)
            coordinator.resumeHandsFreeModeListeningIfEligible()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            assertFalse("Paused app must not auto-relisten", state.value.isListening)

            // 3. Resuming clears paused state so Hands-Free Mode listening resumes cleanly.
            coordinator.onAppLifecycleChanged(paused = false)
            coordinator.resumeHandsFreeModeListeningIfEligible()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Resumed Hands-Free Mode must restart listening", state.value.isListening)

            // 4. Regular hands-free loop listening must also be cancelled on backgrounding.
            coordinator.exitHandsFreeMode()
            state.update { it.copy(isHandsFreeMode = false, handsFreeEnabled = true, isListening = true, isPttLatched = false) }
            coordinator.onAppLifecycleChanged(paused = true, backgrounded = true)
            assertFalse("Backgrounding must cancel regular hands-free loop mic", state.value.isListening)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun voiceControllerDeliversCapturedTranscriptWhenCanRestartIsFalse() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voice = VoiceController(app)
        try {
            val finals = mutableListOf<String>()
            val errors = mutableListOf<String>()

            // 1. Immediate canRestart = false (e.g. background Bluetooth PTT or paused latched PTT).
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = true,
                keepListeningOnSilence = false,
                canRestart = { false },
            )
            ShadowLooper.idleMainLooper()
            val shadowRec1 = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec1.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("check the build status"))
                },
            )
            assertEquals(listOf("check the build status"), finals)
            assertTrue(errors.isEmpty())
            assertFalse(voice.state.value.isListening)

            // 2. canRestart flips to false while the 120ms continuous restart runnable is pending.
            var allowRestart = true
            voice.startListening(
                onFinalResult = { finals += it },
                onError = { errors += it },
                continuousUntilStopped = true,
                keepListeningOnSilence = false,
                canRestart = { allowRestart },
            )
            ShadowLooper.idleMainLooper()
            val shadowRec2 = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec2.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("ship the release"))
                },
            )
            assertTrue("Restart should be scheduled while canRestart is true", voice.state.value.isListening)
            allowRestart = false
            ShadowLooper.idleMainLooper(150, TimeUnit.MILLISECONDS)
            assertEquals(listOf("check the build status", "ship the release"), finals)
            assertTrue(errors.isEmpty())
            assertFalse(voice.state.value.isListening)
        } finally {
            voice.release()
        }
    }

    @Test
    fun phoneSpeakCancelsPassiveHandsFreeModeMicAndResumesAfterDrain() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                isHandsFreeMode = true,
                isListening = true,
                partialTranscript = "",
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
            // 1. Passive Hands-Free Mode mic must yield before phone announcement speaks, then resume after drain.
            coordinator.speakPhoneAnnouncement("Build finished cleanly.")
            assertFalse("Passive Hands-Free Mode mic must be cancelled before TTS speaks", state.value.isListening)
            assertTrue("Phone announcement must enqueue TTS", voice.hasActiveSpeech())

            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Hands-Free Mode must resume listening after announcement drains", state.value.isListening)

            // 2. Active user utterance in Hands-Free Mode must not be clobbered or echoed over.
            state.update { it.copy(partialTranscript = "restart the server") }
            coordinator.speakPhoneAnnouncement("Background alert.")
            assertTrue("Active spoken partial must remain listening", state.value.isListening)
            assertFalse("Must not speak over active user microphone capture", voice.hasActiveSpeech())

            // 3. Pending auto-relisten timer must be cancelled so mic does not wake during announcement.
            coordinator.cancelPushToTalk()
            coordinator.resumeHandsFreeModeListeningIfEligible()
            coordinator.speakPhoneAnnouncement("Deploy complete.")
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertFalse("Pending auto-relisten must be cancelled during announcement", state.value.isListening)
            assertTrue(voice.hasActiveSpeech())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }

        // 4. End-to-end RedstartViewModel.applyPhoneBridgeEvent wiring cancels passive Hands-Free Mode mic.
        app.getSharedPreferences("redstart_prefs", android.content.Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val vmState = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val voiceField = RedstartViewModel::class.java.getDeclaredField("voice").apply { isAccessible = true }
            val vmVoice = voiceField.get(vm) as VoiceController

            vmState.update {
                it.copy(
                    isConnected = true,
                    sessionId = "sess-bridge",
                    isHandsFreeMode = true,
                    isListening = true,
                    partialTranscript = "",
                )
            }
            vm.eventCoordinator.rawDispatcher.applyPhoneBridgeEvent(vm.rt.connectionEpoch.get(), JSONObject("""{"action":"speak","text":"CI passed"}"""))
            assertFalse("ViewModel speak event must cancel passive Hands-Free Mode mic", vm.state.value.isListening)
            assertTrue("ViewModel speak event must enqueue TTS", vmVoice.hasActiveSpeech())
            assertEquals("CI passed", vm.state.value.bannerMessage)
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun audioFocusCoordinatesHandsFreeSessionDuckingBackgroundAndPhoneCallLoss() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)

        val requests = mutableListOf<AudioFocusMode>()
        var abandonCount = 0
        var latestListener: ((Int) -> Unit)? = null
        val fakeBackend = object : AudioFocusBackend {
            override fun requestFocus(mode: AudioFocusMode, onFocusChange: (Int) -> Unit): Boolean {
                requests += mode
                latestListener = onFocusChange
                return true
            }
            override fun abandonFocus() { abandonCount += 1 }
        }
        val audioFocus = VoiceAudioFocusManager(fakeBackend)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-focus",
                voiceRepliesEnabled = true,
            ),
        )
        val scope = TestScope(StandardTestDispatcher())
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
            audioFocus = audioFocus,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // 1. Regular TTS outside Hands-Free Mode acquires TRANSIENT_MAY_DUCK and abandons on stop.
            coordinator.toggleSpeakTurn("msg-1", "Hello from regular mode.")
            assertTrue(audioFocus.hasTransientDuckFocus)
            assertEquals(listOf(AudioFocusMode.TRANSIENT_MAY_DUCK), requests)

            coordinator.stopSpeaking()
            assertFalse(audioFocus.hasTransientDuckFocus)
            assertEquals(1, abandonCount)

            // 2. Entering Hands-Free Mode acquires SESSION_TRANSIENT without duck flicker.
            assertTrue(coordinator.enterHandsFreeMode())
            assertTrue(audioFocus.hasSessionFocus)
            assertEquals(
                listOf(AudioFocusMode.TRANSIENT_MAY_DUCK, AudioFocusMode.SESSION_TRANSIENT),
                requests,
            )

            // 3. Pause abandons session focus; unpause re-acquires it.
            coordinator.toggleHandsFreeModePause()
            assertTrue(state.value.handsFreeModePaused)
            assertFalse(audioFocus.hasSessionFocus)
            assertEquals(2, abandonCount)

            coordinator.toggleHandsFreeModePause()
            assertFalse(state.value.handsFreeModePaused)
            assertTrue(audioFocus.hasSessionFocus)

            // 4. App backgrounding abandons session focus; foregrounding re-acquires it.
            coordinator.onAppLifecycleChanged(paused = true, backgrounded = true)
            assertFalse(audioFocus.hasSessionFocus)
            coordinator.onAppLifecycleChanged(paused = false)
            assertTrue(audioFocus.hasSessionFocus)

            // 5. Incoming phone call (AUDIOFOCUS_LOSS_TRANSIENT) pauses Hands-Free Mode and stops audio.
            coordinator.speakPhoneAnnouncement("Active reply before call.")
            assertTrue(voice.hasActiveSpeech())
            latestListener?.invoke(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
            assertTrue("Phone call must pause Hands-Free Mode", state.value.handsFreeModePaused)
            assertFalse("Phone call must stop TTS speaking", voice.hasActiveSpeech())
            assertFalse("Phone call must cancel listening", state.value.isListening)
            assertFalse(audioFocus.hasSessionFocus)

            // 6. Unpause then exit cleanly abandons session focus.
            coordinator.toggleHandsFreeModePause()
            assertTrue(audioFocus.hasSessionFocus)
            coordinator.exitHandsFreeMode()
            assertFalse(state.value.isHandsFreeMode)
            assertFalse(audioFocus.hasSessionFocus)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }
}
