package cc.westness.redstart

import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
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
class DrivingModeVoiceRegressionTest {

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

            // Driving Mode / Hands-Free single-utterance listening (`continuousUntilStopped = false`)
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

            // First ERROR_RECOGNIZER_BUSY (e.g. right after hold-to-talk cancel + Driving Mode start)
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
    fun speechSuppressionClearsOnDrivingModeEntryToggleSpeakAndRemoteTurnAfterFinalization() {
        val app = ApplicationProvider.getApplicationContext<Application>()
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
            // 1. Mid-turn stopSpeaking suppresses Turn 1, but entering Driving Mode clears suppression.
            coordinator.stopSpeaking()
            coordinator.appendResponseChunk("Muted before driving mode. ")
            assertFalse("Turn 1 must be muted after stopSpeaking", voice.hasActiveSpeech())

            assertTrue(coordinator.enterDrivingMode())
            coordinator.appendResponseChunk("Resumed after entering driving mode. ")
            assertTrue("Entering Driving Mode must clear turn speech suppression", voice.hasActiveSpeech())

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
            val handleEventMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "handleEvent",
                Long::class.javaPrimitiveType,
                RedstartEvent::class.java,
            ).apply { isAccessible = true }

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
            handleEventMethod.invoke(vm, epoch, RedstartEvent.TextDelta("sess-remote", "Late muted text. "))
            assertFalse("Muted turn must not enqueue speech", voice.hasActiveSpeech())

            handleEventMethod.invoke(vm, epoch, RedstartEvent.TurnFinished("sess-remote", "cancelled"))
            assertFalse(vm.state.value.isGenerating)

            // Remote/scheduled Turn 2 begins directly with a single TextDelta (no UserTextDelta / ThoughtDelta).
            handleEventMethod.invoke(vm, epoch, RedstartEvent.TextDelta("sess-remote", "Remote turn reply. "))
            assertTrue(vm.state.value.isGenerating)
            assertTrue("First TextDelta of subsequent remote turn must be spoken", voice.hasActiveSpeech())
        } finally {
            vm.onAppBackgrounded()
        }
    }
}
