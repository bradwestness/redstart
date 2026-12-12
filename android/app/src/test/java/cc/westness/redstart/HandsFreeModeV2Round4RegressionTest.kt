package cc.westness.redstart

import android.Manifest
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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowSpeechRecognizer
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.UserQuestionInfo
import uniffi.redstart_core.UserQuestionOptionInfo
import java.util.Collections
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeV2Round4RegressionTest {
    private class FakeEarconSink : HandsFreeEarconSink {
        val played: MutableList<HandsFreeEarcon> = Collections.synchronizedList(mutableListOf())
        override fun play(earcon: HandsFreeEarcon) {
            played += earcon
        }
        override fun release() = Unit
    }

    private open class FakeBargeInController : HandsFreeBargeInController {
        @Volatile override var isMonitoring: Boolean = false
        override fun start(onBargeInDetected: () -> Unit) {
            isMonitoring = true
        }
        override fun rearmOnsetGrace(graceMs: Long?) = Unit
        override fun stop() {
            isMonitoring = false
        }
        override fun release() = stop()
    }

    private fun registerFakeRecognitionService(app: Application) {
        val component = ComponentName("com.example.speech", "com.example.speech.FakeRecognitionService")
        val pm = shadowOf(app.packageManager)
        pm.addServiceIfNotPresent(component)
        pm.addIntentFilterForService(component, IntentFilter(RecognitionService.SERVICE_INTERFACE))
    }

    @Test
    fun findDenyOptionRejectsUnsandboxedAndDontOrNeverAskOptionsWithoutStandardKind() {
        val allowOnce = PermissionOption("allow_once", "Allow once", "allow_once")
        val unsandboxedNullKind = PermissionOption("allow_no_sandbox", "Run (no sandbox)", null)
        val unsandboxedCustomKind = PermissionOption("allow_no_sandbox", "Run (no sandbox)", "custom_exec")
        val allowDontAsk = PermissionOption("allow_dont_ask", "Don't ask me again", null)
        val neverAsk = PermissionOption("never_ask", "Never ask again", null)
        val dontAskCmd = PermissionOption("dont_ask", "Don't ask for this command", null)
        val bareNoSandbox = PermissionOption("no_sandbox", "No sandbox", null)
        val noConfirm = PermissionOption("no_confirm", "No confirmation", null)
        val noPrompt = PermissionOption("no_prompt", "No prompt", null)

        assertTrue(HandsFreeVoiceSafety.isPositiveAllowOption(unsandboxedNullKind))
        assertTrue(HandsFreeVoiceSafety.isPositiveAllowOption(allowDontAsk))

        val dangerousNonDenyOptions = listOf(
            unsandboxedNullKind,
            unsandboxedCustomKind,
            allowDontAsk,
            neverAsk,
            dontAskCmd,
            bareNoSandbox,
            noConfirm,
            noPrompt,
        )
        for (opt in dangerousNonDenyOptions) {
            assertFalse("Must not classify ${opt.optionId}/${opt.name} as explicit deny", HandsFreeVoiceSafety.isExplicitDenyOption(opt))
            assertNull("findDenyOption must return null for ${opt.optionId}/${opt.name}", HandsFreeVoiceSafety.findDenyOption(listOf(allowOnce, opt)))

            val plan = HandsFreeVoiceElicitation.classify(
                TimelineItem.Permission("p-${opt.optionId}", 99uL, "Run build", listOf(allowOnce, opt)),
            ) as HandsFreeInteractivePlan.PermissionApproval
            assertNull("plan.denyOption must be null for ${opt.optionId}", plan.denyOption)
            val denyAns = HandsFreeVoiceElicitation.parseVoiceAnswer(plan, "deny") as HandsFreeVoiceAnswer.ResolvePermission
            assertNull("Spoken 'deny' must safely cancel (option=null), never send ${opt.optionId}", denyAns.option)
            val noAns = HandsFreeVoiceElicitation.parseVoiceAnswer(plan, "no") as HandsFreeVoiceAnswer.ResolvePermission
            assertNull("Spoken 'no' must safely cancel (option=null), never send ${opt.optionId}", noAns.option)
        }

        // PermissionQuestion with unsandboxed/dont-ask fallback must also cancel with option=null.
        val questionPerm = TimelineItem.Permission(
            id = "p-q-unsafe",
            requestId = 100uL,
            title = "Choose target",
            options = listOf(allowOnce, unsandboxedNullKind, allowDontAsk, neverAsk),
            questions = listOf(
                UserQuestionInfo("Target?", null, listOf(UserQuestionOptionInfo("Dev", null)), multiSelect = false),
            ),
        )
        val qPlan = HandsFreeVoiceElicitation.classify(questionPerm) as HandsFreeInteractivePlan.SingleChoiceQuestion
        val cancelAns = HandsFreeVoiceElicitation.parseVoiceAnswer(qPlan, "cancel") as HandsFreeVoiceAnswer.ResolvePermission
        assertNull("Question cancel must use option=null instead of unsandboxed/dont-ask option", cancelAns.option)

        // Explicit deny options with omitted kind must still be recognized cleanly.
        val explicitDenies = listOf(
            PermissionOption("dont_allow", "Don't allow", null),
            PermissionOption("do_not_allow", "Do not allow", null),
            PermissionOption("opt_no", "No", null),
            PermissionOption("opt_cancel", "Cancel", null),
            PermissionOption("opt_deny", "No thanks", null),
            PermissionOption("no", "Decline this", null),
            PermissionOption("reject_always", "Reject always", "reject_always"),
        )
        for (denyOpt in explicitDenies) {
            assertTrue("Expected explicit deny for ${denyOpt.optionId}/${denyOpt.name}", HandsFreeVoiceSafety.isExplicitDenyOption(denyOpt))
            assertEquals(denyOpt, HandsFreeVoiceSafety.findDenyOption(listOf(allowOnce, denyOpt)))
        }
    }

    @Test
    fun staleSpokenAnswerTransitionsCannotHijackOrWedgeNewerPermission() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val perm1 = TimelineItem.Permission("p-42", 42uL, "Read harmless status", listOf(allowOnce, deny))
        val perm2 = TimelineItem.Permission("p-43", 43uL, "Delete production table", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-r4-conc",
                isGenerating = true,
                isHandsFreeMode = true,
                items = listOf(perm1),
            ),
        )

        val tracker = HandsFreeInteractiveStateTracker()
        val announce1 = tracker.computeInteractiveChange(state.value, state.value.items, "sess-r4-conc", isAppInForeground = true) as InteractiveChangeAction.Announce
        tracker.setSpeakingPrompt(announce1.planGen, state.value, isAppInForeground = true, speaking = false)
        tracker.onPrepareForListening(state.value, isAppInForeground = true)
        val lookup1 = tracker.lookupPlanForSpokenAnswer(state.value, state.value.items) as SpokenAnswerLookup.Ready
        assertEquals("p:42", lookup1.plan.itemKey)
        assertEquals(announce1.planGen, lookup1.planGen)

        // Concurrently, perm2 arrives and replaces activePlan before perm1's parsed answer mutates tracker.
        state.update { it.copy(items = listOf(perm1, perm2)) }
        val announce2 = tracker.computeInteractiveChange(state.value, state.value.items, "sess-r4-conc", isAppInForeground = true) as InteractiveChangeAction.Announce
        assertEquals("p:43", announce2.plan.itemKey)

        // All stale perm1 transitions must be rejected without touching perm2's state or planGen.
        assertFalse(tracker.markPlanResolved(lookup1.plan.itemKey, lookup1.planGen, state.value))
        assertNull(tracker.markRepeatPrompt(lookup1.plan.itemKey, lookup1.planGen, state.value))
        assertNull(tracker.recordUnrecognizedAnswer(lookup1.plan.itemKey, lookup1.planGen, state.value))

        // perm2 must remain current and announceable with its original planGen.
        assertTrue(tracker.isPlanCurrentForAnnouncement(state.value, announce2.planGen, isAppInForeground = true))
        assertTrue(tracker.hasAnnouncedActivePlanForLatest(state.value.items, "sess-r4-conc"))

        // Also verify engine-level applyParsedVoiceAnswer skips stale RPC, CONFIRMED earcon, and repeat TTS.
        val resolvedIds = mutableListOf<ULong>()
        val spoken = mutableListOf<String>()
        val earcons = FakeEarconSink()
        val engine = HandsFreeModeV2Engine(
            state = state,
            earcons = earcons,
            bargeIn = FakeBargeInController(),
            callbacks = HandsFreeModeV2Callbacks(
                isAppInForeground = { true },
                hasRecordAudioPermission = { true },
                hasActiveSpeech = { true },
                onStartListening = {},
                onCancelListening = {},
                onStopSpeaking = {},
                onSpeakElicitation = { spoken += it },
                onCancelTurn = {},
                onResolvePermission = { id, _, _ -> resolvedIds += id },
                onResolveElicitation = { _, _, _ -> },
                onScheduleRelistenForElicitation = {},
            ),
        )
        state.update { it.copy(items = listOf(perm1)) }
        engine.onInteractiveItemsChanged(state.value.items, "sess-r4-conc")
        engine.onSpeechDrained()
        engine.prepareForListening()
        val trackerField = HandsFreeModeV2Engine::class.java.getDeclaredField("tracker").apply { isAccessible = true }
        val engineTracker = trackerField.get(engine) as HandsFreeInteractiveStateTracker
        val staleReady = engineTracker.lookupPlanForSpokenAnswer(state.value, state.value.items) as SpokenAnswerLookup.Ready

        // perm2 arrives and is announced.
        state.update { it.copy(items = listOf(perm1, perm2)) }
        engine.onInteractiveItemsChanged(state.value.items, "sess-r4-conc")
        val spokenCountAfterPerm2 = spoken.size
        earcons.played.clear()

        // Invoke private applyParsedVoiceAnswer with the stale perm1 plan/planGen.
        val applyMethod = HandsFreeModeV2Engine::class.java.getDeclaredMethod(
            "applyParsedVoiceAnswer",
            HandsFreeInteractivePlan::class.java,
            Long::class.javaPrimitiveType,
            HandsFreeVoiceAnswer::class.java,
        ).apply { isAccessible = true }
        applyMethod.invoke(
            engine,
            staleReady.plan,
            staleReady.planGen,
            HandsFreeVoiceAnswer.ResolvePermission(42uL, allowOnce, emptyMap(), "Allowed."),
        )
        applyMethod.invoke(engine, staleReady.plan, staleReady.planGen, HandsFreeVoiceAnswer.RepeatPrompt)
        applyMethod.invoke(engine, staleReady.plan, staleReady.planGen, HandsFreeVoiceAnswer.Unrecognized)

        assertTrue("Stale ResolvePermission must never dispatch RPC", resolvedIds.isEmpty())
        assertFalse("Stale answer must never play CONFIRMED", earcons.played.contains(HandsFreeEarcon.CONFIRMED))
        assertEquals("Stale RepeatPrompt/Unrecognized must never speak perm1 over perm2", spokenCountAfterPerm2, spoken.size)
        assertTrue("perm2 must stay announced and active", engineTracker.hasAnnouncedActivePlanForLatest(state.value.items, "sess-r4-conc"))
    }

    @Test
    fun pausedOrAbortedAnnouncementNeverPreservesUnheardPermissionForMicOnResume() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val perm = TimelineItem.Permission("p-unheard", 77uL, "Run destructive migration", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-r4-pause",
                isGenerating = true,
                isHandsFreeMode = true,
                items = listOf(perm),
            ),
        )

        // Unit check: recoverDroppedSpeechIfNeeded must NOT clear speakingElicitationPrompt when paused/listening/handoff.
        val tracker = HandsFreeInteractiveStateTracker()
        tracker.computeInteractiveChange(state.value, state.value.items, "sess-r4-pause", isAppInForeground = true)
        assertFalse(
            tracker.recoverDroppedSpeechIfNeeded(
                cur = state.value.copy(handsFreeModePaused = true),
                hasActiveSpeech = false,
                handoffInProgress = false,
            ),
        )
        assertFalse(
            tracker.recoverDroppedSpeechIfNeeded(
                cur = state.value.copy(isListening = true),
                hasActiveSpeech = false,
                handoffInProgress = false,
            ),
        )
        assertFalse(
            tracker.recoverDroppedSpeechIfNeeded(
                cur = state.value,
                hasActiveSpeech = false,
                handoffInProgress = true,
            ),
        )
        // Because speakingElicitationPrompt stayed true while paused, markPaused() must clear the unheard plan.
        tracker.markPaused()
        assertFalse(
            "Unheard plan must be cleared on markPaused() so resume re-announces instead of arming mic",
            tracker.tryResumeAwaitingAnswerOnUnpause(state.value),
        )

        // When unpaused and mic/handoff clear, dropped speech recovery must still fire.
        val tracker2 = HandsFreeInteractiveStateTracker()
        tracker2.computeInteractiveChange(state.value, state.value.items, "sess-r4-pause", isAppInForeground = true)
        assertFalse(tracker2.recoverDroppedSpeechIfNeeded(state.value.copy(isListening = true), hasActiveSpeech = false, handoffInProgress = false))
        assertTrue(tracker2.recoverDroppedSpeechIfNeeded(state.value, hasActiveSpeech = false, handoffInProgress = false))

        // Engine-level race: handsFreeModePaused flips true AFTER computeInteractiveChange installed the plan
        // (simulating toggleHandsFreeModePause() setting handsFreeModePaused before calling onPauseChanged(true)).
        val spoken = mutableListOf<String>()
        val relistenCalls = AtomicInteger(0)
        val engine = HandsFreeModeV2Engine(
            state = state,
            earcons = FakeEarconSink(),
            bargeIn = FakeBargeInController(),
            callbacks = HandsFreeModeV2Callbacks(
                isAppInForeground = { true },
                hasRecordAudioPermission = { true },
                hasActiveSpeech = { spoken.isNotEmpty() },
                onStartListening = {},
                onCancelListening = {},
                onStopSpeaking = {},
                onSpeakElicitation = { spoken += it },
                onCancelTurn = {},
                onResolvePermission = { _, _, _ -> },
                onResolveElicitation = { _, _, _ -> },
                onScheduleRelistenForElicitation = { relistenCalls.incrementAndGet() },
            ),
        )
        val engineTrackerField = HandsFreeModeV2Engine::class.java.getDeclaredField("tracker").apply { isAccessible = true }
        val engineTracker = engineTrackerField.get(engine) as HandsFreeInteractiveStateTracker
        val installed = engineTracker.computeInteractiveChange(state.value, state.value.items, "sess-r4-pause", isAppInForeground = true) as InteractiveChangeAction.Announce

        // Pause flips in state before announceInteractivePlan runs.
        state.update { it.copy(handsFreeModePaused = true) }
        val announceMethod = HandsFreeModeV2Engine::class.java.getDeclaredMethod(
            "announceInteractivePlan",
            HandsFreeInteractivePlan::class.java,
            Long::class.javaPrimitiveType,
        ).apply { isAccessible = true }
        announceMethod.invoke(engine, installed.plan, installed.planGen)
        assertTrue("Aborted announcement must not speak while paused", spoken.isEmpty())

        // Complete pause, then resume: must re-announce aloud instead of opening mic silently.
        engine.onPauseChanged(paused = true)
        state.update { it.copy(handsFreeModePaused = false) }
        engine.onPauseChanged(paused = false)

        assertEquals("Resume must announce the previously unheard permission aloud", 1, spoken.size)
        assertTrue(spoken[0].contains("Run destructive migration"))
        assertEquals("Resume must not arm mic silently before speaking the permission", 0, relistenCalls.get())
    }

    @Test
    fun finalSpeechResultClearsIsListeningSynchronouslyForFailedTtsRelistenAndNormalTurnStart() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val perm = TimelineItem.Permission("p-r4-relisten", 88uL, "Run unit tests", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-r4-voice",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isHandsFreeMode = true,
                items = listOf(perm),
            ),
        )
        val voice = VoiceController(app)
        val recorder = AudioClipRecorder(app)
        val sentPrompts = mutableListOf<String>()
        val bargeIn = FakeBargeInController()
        lateinit var coordinator: VoiceSessionCoordinator
        coordinator = VoiceSessionCoordinator(
            application = app,
            scope = scope,
            state = state,
            voice = voice,
            audioRecorder = recorder,
            callbacks = VoiceSessionCallbacks(
                currentEpoch = { 1L },
                currentSelectGen = { 1L },
                onSendPrompt = { prompt, _ ->
                    sentPrompts += prompt
                    state.update { it.copy(isGenerating = true) }
                    // Mirrors RedstartViewModel.prepareOptimisticPromptTurn() -> voiceCoordinator.onTurnStarted().
                    coordinator.onTurnStarted()
                },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
            ),
            earcons = FakeEarconSink(),
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // 1. Announce permission, drain TTS, and open mic (note: no async voice.state collector mirroring isListening).
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            scope.advanceTimeBy(500L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Mic should be listening for spoken permission answer", state.value.isListening)

            // 2. Simulate unavailable TTS engine so speakFullText leaves hasActiveSpeech() == false.
            VoiceController::class.java.getDeclaredField("ttsReady").apply { isAccessible = true }.setBoolean(voice, true)
            VoiceController::class.java.getDeclaredField("tts").apply { isAccessible = true }.set(voice, null)

            // 3. Deliver finalized "repeat" transcript synchronously via VoiceController.finishListening().
            val rec1 = ShadowSpeechRecognizer.getLatestSpeechRecognizer()
            assertNotNull(rec1)
            shadowOf(rec1).triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("repeat"))
                },
            )
            assertFalse("handleSpeechFinalResult must synchronously clear isListening", state.value.isListening)

            // Auto-relisten MUST have been scheduled and reopen listening after AUTO_RELISTEN_DELAY_MS.
            scope.advanceTimeBy(500L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Failed-TTS elicitation repeat must auto-relisten instead of stalling", state.value.isListening)

            // 3b. Deliver an unrecognized utterance while TTS is still unavailable -> retry 1 must also auto-relisten.
            val recRetry = ShadowSpeechRecognizer.getLatestSpeechRecognizer()
            shadowOf(recRetry).triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("banana"))
                },
            )
            assertFalse("Unrecognized final result must synchronously clear isListening", state.value.isListening)
            scope.advanceTimeBy(500L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Failed-TTS elicitation retry must auto-relisten instead of stalling", state.value.isListening)

            // 4. Now test normal auto-send prompt when no interactive item is pending:
            // onTurnStarted() inside onSendPrompt must see isListening == false and NOT trigger cancelPushToTalk().
            state.update { it.copy(items = emptyList(), isGenerating = false) }
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            ShadowLooper.idleMainLooper()
            coordinator.startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = true)
            ShadowLooper.idleMainLooper()
            assertTrue(state.value.isListening)
            val speechCancelPendingField = VoiceSessionCoordinator::class.java
                .getDeclaredField("speechCancelPending")
                .apply { isAccessible = true }
            val cancelPending = speechCancelPendingField.get(coordinator) as AtomicInteger

            val rec2 = ShadowSpeechRecognizer.getLatestSpeechRecognizer()
            shadowOf(rec2).triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("summarize the diff"))
                },
            )
            assertEquals(listOf("summarize the diff"), sentPrompts)
            assertFalse(state.value.isListening)
            assertEquals("Normal final result must not trigger spurious cancelPushToTalk() in onTurnStarted()", 0, cancelPending.get())
            assertTrue("Barge-in should arm immediately on turn start without waiting on a spurious cancel", bargeIn.isMonitoring)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }
}
