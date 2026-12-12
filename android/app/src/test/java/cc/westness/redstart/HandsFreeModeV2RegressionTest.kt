package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.os.Bundle
import android.speech.RecognitionService
import android.speech.SpeechRecognizer
import android.view.KeyEvent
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
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.UserQuestionInfo
import uniffi.redstart_core.UserQuestionOptionInfo

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeV2RegressionTest {
    private class FakeEarconSink : HandsFreeEarconSink {
        val played = mutableListOf<HandsFreeEarcon>()
        override fun play(earcon: HandsFreeEarcon) {
            played += earcon
        }
        override fun release() = Unit
    }

    private class FakeBargeInController : HandsFreeBargeInController {
        override var isMonitoring: Boolean = false
        var startCount = 0
        var stopCount = 0
        var rearmCount = 0
        private var onDetected: (() -> Unit)? = null

        override fun start(onBargeInDetected: () -> Unit) {
            isMonitoring = true
            startCount += 1
            onDetected = onBargeInDetected
        }

        override fun rearmOnsetGrace(graceMs: Long?) {
            rearmCount += 1
        }

        override fun stop() {
            if (isMonitoring) stopCount += 1
            isMonitoring = false
            onDetected = null
        }

        override fun release() = stop()

        fun simulateSpeechBargeIn() {
            val cb = onDetected ?: return
            isMonitoring = false
            onDetected = null
            cb.invoke()
        }
    }

    private fun registerFakeRecognitionService(app: Application) {
        val component = ComponentName("com.example.speech", "com.example.speech.FakeRecognitionService")
        val pm = shadowOf(app.packageManager)
        pm.addServiceIfNotPresent(component)
        pm.addIntentFilterForService(component, IntentFilter(RecognitionService.SERVICE_INTERFACE))
    }

    @Test
    fun negatedAndIncidentalAlwaysUtterancesNeverEscalateToAllowAlways() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val allowAlways = PermissionOption("always", "Allow always", "allow_always")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val perm = TimelineItem.Permission(
            id = "p-1",
            requestId = 1uL,
            title = "Run git status",
            options = listOf(allowOnce, allowAlways, deny),
        )
        val plan = HandsFreeVoiceElicitation.classify(perm) as HandsFreeInteractivePlan.PermissionApproval

        // Explicit denials containing "always" or trailing cancellation must deny, never allow_always/allow_once.
        for (phrase in listOf("always deny", "always reject", "always block", "cancel always", "never allow", "yes, no cancel")) {
            val ans = HandsFreeVoiceElicitation.parseVoiceAnswer(plan, phrase) as HandsFreeVoiceAnswer.ResolvePermission
            assertEquals("Expected deny for '$phrase'", deny, ans.option)
        }

        // Bare "always", negated "not always", and incidental speech must fail safe as Unrecognized.
        for (phrase in listOf("always", "not always", "always ask", "they always close this lane", "yes, no wait")) {
            assertEquals(
                "Expected Unrecognized for '$phrase'",
                HandsFreeVoiceAnswer.Unrecognized,
                HandsFreeVoiceElicitation.parseVoiceAnswer(plan, phrase),
            )
        }

        // Explicit positive allow-always phrases still resolve allow_always.
        for (phrase in listOf("allow always", "always allow", "yes allow always", "approve always")) {
            val ans = HandsFreeVoiceElicitation.parseVoiceAnswer(plan, phrase) as HandsFreeVoiceAnswer.ResolvePermission
            assertEquals("Expected allowAlways for '$phrase'", allowAlways, ans.option)
        }
    }

    @Test
    fun sensitiveClassifierCatchesSnakeCaseCamelCasePluralsMetadataAndCompanions() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")

        val sensitivePermissionTitles = listOf(
            "Export GITHUB_TOKEN to shell",
            "Write db_password to config",
            "Rotate client_secret",
            "Read accessToken from env",
            "Set openai_api_key",
            "Verify OAuth2 callback",
            "Check 2FA status",
            "Sync passkeys and secrets",
            "Provide TOTP or bearer header",
        )
        for (title in sensitivePermissionTitles) {
            val item = TimelineItem.Permission("p-s", 10uL, title, listOf(allowOnce, deny))
            assertTrue("Expected ScreenOnly for '$title'", HandsFreeVoiceElicitation.classify(item) is HandsFreeInteractivePlan.ScreenOnly)
        }

        // Sensitive header and option description in permission question.
        val sensitiveQuestion = TimelineItem.Permission(
            id = "p-q",
            requestId = 11uL,
            title = "Confirm setup",
            options = listOf(allowOnce, deny),
            questions = listOf(
                UserQuestionInfo(
                    question = "Pick mode",
                    header = "apiKey configuration",
                    options = listOf(UserQuestionOptionInfo("Default", "Uses standard mode")),
                    multiSelect = false,
                ),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(sensitiveQuestion) is HandsFreeInteractivePlan.ScreenOnly)

        val sensitiveOptDesc = TimelineItem.Permission(
            id = "p-q2",
            requestId = 12uL,
            title = "Confirm setup",
            options = listOf(allowOnce, deny),
            questions = listOf(
                UserQuestionInfo(
                    question = "Pick mode",
                    header = "Mode",
                    options = listOf(UserQuestionOptionInfo("Standard", "Prints client_secret to stdout")),
                    multiSelect = false,
                ),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(sensitiveOptDesc) is HandsFreeInteractivePlan.ScreenOnly)

        // Sensitive companion *_other field, required companion *_other field, option description, and non-form mode.
        val sensitiveOther = TimelineItem.Elicitation(
            id = "el-other-sec",
            requestIdJson = "1",
            mode = "form",
            message = "Choose provider",
            fields = listOf(
                ElicitationFieldInfo("provider", "Provider", null, "enum", true, listOf(ElicitationOptionInfo("a", "A", null)), null),
                ElicitationFieldInfo("provider_other", "Custom api_key", null, "string", false, emptyList(), null),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(sensitiveOther) is HandsFreeInteractivePlan.ScreenOnly)

        val requiredOther = TimelineItem.Elicitation(
            id = "el-other-req",
            requestIdJson = "2",
            mode = "form",
            message = "Choose provider",
            fields = listOf(
                ElicitationFieldInfo("provider", "Provider", null, "enum", true, listOf(ElicitationOptionInfo("a", "A", null)), null),
                ElicitationFieldInfo("provider_other", "Custom name", null, "string", true, emptyList(), null),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(requiredOther) is HandsFreeInteractivePlan.ScreenOnly)

        val sensitiveFieldOptDesc = TimelineItem.Elicitation(
            id = "el-opt-desc",
            requestIdJson = "3",
            mode = "form",
            message = "Choose auth",
            fields = listOf(
                ElicitationFieldInfo(
                    "mode",
                    "Mode",
                    null,
                    "enum",
                    true,
                    listOf(ElicitationOptionInfo("m1", "Mode 1", "Reads db_password")),
                    null,
                ),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(sensitiveFieldOptDesc) is HandsFreeInteractivePlan.ScreenOnly)

        val unknownMode = TimelineItem.Elicitation(
            id = "el-custom",
            requestIdJson = "4",
            mode = "custom",
            message = "Proceed?",
            fields = listOf(ElicitationFieldInfo("ok", "Ok", null, "boolean", true, emptyList(), null)),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(unknownMode) is HandsFreeInteractivePlan.ScreenOnly)
    }

    @Test
    fun permissionOptionMatchersNeverMisclassifyRejectAlwaysOrDontAllowOrEscalateQuestions() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val rejectOnce = PermissionOption("deny", "Reject once", "reject_once")
        val rejectAlways = PermissionOption("deny-always", "Reject always", "reject_always")

        val permWithRejectAlways = TimelineItem.Permission(
            id = "p-ra",
            requestId = 20uL,
            title = "Run rm",
            options = listOf(allowOnce, rejectOnce, rejectAlways),
        )
        val plan = HandsFreeVoiceElicitation.classify(permWithRejectAlways) as HandsFreeInteractivePlan.PermissionApproval
        assertNull("reject_always must NEVER bind to allowAlwaysOption", plan.allowAlwaysOption)
        assertEquals(allowOnce, plan.allowOnceOption)
        assertEquals(rejectOnce, plan.denyOption)

        // "Don't allow" must never match allowOnceOption.
        val dontAllow = PermissionOption("no", "Don't allow", "reject_once")
        val plainAllow = PermissionOption("ok", "Allow", null)
        val permDontAllow = TimelineItem.Permission(
            id = "p-da",
            requestId = 21uL,
            title = "Edit file",
            options = listOf(dontAllow, plainAllow),
        )
        val planDa = HandsFreeVoiceElicitation.classify(permDontAllow) as HandsFreeInteractivePlan.PermissionApproval
        assertEquals(plainAllow, planDa.allowOnceOption)
        assertEquals(dontAllow, planDa.denyOption)

        // Permission question with only allow_always + reject_once must fall back to ScreenOnly, never escalate to allow_always.
        val allowAlways = PermissionOption("always", "Allow always", "allow_always")
        val questionNoOnce = TimelineItem.Permission(
            id = "p-q-always",
            requestId = 22uL,
            title = "Choose target",
            options = listOf(allowAlways, rejectOnce),
            questions = listOf(
                UserQuestionInfo("Target?", null, listOf(UserQuestionOptionInfo("Dev", null)), multiSelect = false),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(questionNoOnce) is HandsFreeInteractivePlan.ScreenOnly)
    }

    @Test
    fun screenOnlyItemBlocksTapStartPushToTalkMediaButtonAndTranscriptFallback() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val sentPrompts = mutableListOf<String>()
        val secretItem = TimelineItem.Elicitation(
            id = "el-secret",
            requestIdJson = "55",
            mode = "form",
            message = "Provide token",
            fields = listOf(ElicitationFieldInfo("api_key", "API Key", null, "string", true, emptyList(), null)),
        )
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-sec",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                mediaButtonEnabled = true,
                isHandsFreeMode = true,
                items = listOf(secretItem),
            ),
        )
        val voice = VoiceController(app)
        val recorder = AudioClipRecorder(app)
        val mediaButton = MediaButtonController(app) {}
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
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Even before syncHandsFreeModeState caches screenOnlyItemKey, all mic entry points must block!
            coordinator.onHandsFreeModeTap(allowCancelTurn = true)
            assertFalse("Tap must NOT open mic on ScreenOnly item", state.value.isListening)
            coordinator.startPushToTalk()
            assertFalse("startPushToTalk must NOT open mic on ScreenOnly item", state.value.isListening)
            coordinator.handleMediaButtonKey(KeyEvent.KEYCODE_HEADSETHOOK, mediaButton)
            assertFalse("Media button must NOT open mic on ScreenOnly item", state.value.isListening)
            assertTrue("SCREEN_ONLY earcon must play when blocked", HandsFreeEarcon.SCREEN_ONLY in earcons.played)
            assertTrue("No transcript may leak to onSendPrompt", sentPrompts.isEmpty())
        } finally {
            mediaButton.release()
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun stalePreExistingSpeechResultCannotAutoApproveNewlyArrivedPermission() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val resolvedPerms = mutableListOf<ULong>()
        val sentPrompts = mutableListOf<String>()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-race",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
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
                onSendPrompt = { text, _ -> sentPrompts += text },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
                onResolvePermission = { reqId, _, _ -> resolvedPerms += reqId },
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Driver is speaking a normal prompt.
            coordinator.startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = true)
            ShadowLooper.idleMainLooper()
            assertTrue(state.value.isListening)
            val staleRecognizer = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            assertNotNull(staleRecognizer)

            // New permission arrives before stale onResults finishes.
            val perm = TimelineItem.Permission(
                id = "p-77-1",
                requestId = 77uL,
                title = "Delete production database",
                options = listOf(PermissionOption("allow", "Allow", "allow_once"), PermissionOption("deny", "Deny", "reject_once")),
            )
            state.update { it.copy(isGenerating = true, items = listOf(perm)) }
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)

            // Even if stale onResults fires from the prior recognizer, it must be dropped!
            staleRecognizer.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("yes, go ahead"))
                },
            )
            assertTrue("Stale transcript must NOT auto-approve unheard permission", resolvedPerms.isEmpty())
            assertTrue("Stale transcript must NOT be sent as a prompt", sentPrompts.isEmpty())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun bargeInRearmsOnsetGraceOnThinkingToSpeakingAndDoesNotThrashOnHandoff() {
        val detector = HandsFreeBargeInDetector(BargeInConfig.HARDWARE_AEC)
        detector.reset(nowMs = 0L)
        // Expire initial 800ms grace during quiet Thinking.
        for (t in 0L..900L step 20L) {
            assertFalse(detector.onRmsFrame(0.02f, t))
        }
        // Re-arm grace when TTS starts speaking -> loud onset frames during 800ms grace must be suppressed!
        detector.rearmOnsetGrace(nowMs = 920L)
        for (t in 920L..1_700L step 20L) {
            assertFalse("Re-armed grace must suppress TTS onset at $t", detector.onRmsFrame(0.65f, t))
        }
        // Once hardware AEC converges after onset, sustained human speech (>= 520ms) triggers barge-in cleanly.
        for (t in 1_740L..2_400L step 20L) {
            assertFalse(detector.onRmsFrame(0.04f, t))
        }
        var fired = false
        for (t in 2_440L..3_100L step 20L) {
            if (detector.onRmsFrame(0.65f, t)) {
                fired = true
                break
            }
        }
        assertTrue("Sustained speech after re-armed grace must trigger barge-in", fired)

        // End-to-end check on VoiceSessionCoordinator: Thinking -> Speaking rearms grace, and barge-in handoff does not re-start AudioRecord.
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-rearm",
                isGenerating = true,
                isSpeaking = false,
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
                onCancelActiveTurn = { coordinatorStopSpeakingNoOp() },
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            coordinator.syncHandsFreeModeState()
            assertTrue(bargeIn.isMonitoring)
            assertEquals(1, bargeIn.startCount)
            assertEquals(0, bargeIn.rearmCount)

            // Transition Thinking -> Speaking while already monitoring -> must rearm onset grace!
            state.update { it.copy(isSpeaking = true) }
            coordinator.syncHandsFreeModeState()
            assertEquals(1, bargeIn.startCount)
            assertEquals("Thinking->Speaking must rearm barge-in onset grace", 1, bargeIn.rearmCount)

            // Barge-in handoff calls stopSpeaking() -> must NOT spuriously restart AudioRecord before startListening!
            bargeIn.simulateSpeechBargeIn()
            ShadowLooper.idleMainLooper()
            assertFalse(bargeIn.isMonitoring)
            assertTrue(state.value.isListening)
            assertEquals("Barge-in handoff must not spawn a throwaway AudioRecord", 1, bargeIn.startCount)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun canonicalProtocolKeySurvivesSilentSnapshotAndStackedAndRevertedAndUnpauseFlowsWork() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val resolvedIds = mutableListOf<ULong>()
        val sentPrompts = mutableListOf<String>()
        val allowOnce = PermissionOption("allow-1", "Allow once", "allow_once")
        val deny = PermissionOption("deny-1", "Deny", "reject_once")
        val p1 = TimelineItem.Permission("p-1-10", 1uL, "Run build", listOf(allowOnce, deny))
        val p2 = TimelineItem.Permission("p-2-11", 2uL, "Run tests", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-snap",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isHandsFreeMode = true,
                items = listOf(p1, p2),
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
                onResolvePermission = { reqId, _, _ ->
                    resolvedIds += reqId
                    state.update { cur ->
                        cur.copy(
                            items = cur.items.map { item ->
                                if (item is TimelineItem.Permission && item.requestId == reqId) item.copy(resolvedLabel = "Allowed") else item
                            },
                        )
                    }
                },
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // 1. Announces latest permission p-2.
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertEquals(1, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })

            // 2. TTS finishes -> barge-in must NOT stay armed during the 350ms relisten gap!
            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            assertFalse("Barge-in must stay off while awaiting spoken elicitation answer", bargeIn.isMonitoring)

            // 3. Pause then Resume during voice elicitation (with isGenerating = true) must resume relisten instead of stalling!
            coordinator.toggleHandsFreeModePause()
            assertTrue(state.value.handsFreeModePaused)
            coordinator.toggleHandsFreeModePause()
            assertFalse(state.value.handsFreeModePaused)
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Unpausing during voice elicitation must reopen mic", state.value.isListening)

            // 4. Silent snapshot replaces ephemeral item IDs ("p-2-11" -> "p-2") without cancelling listening or re-announcing!
            state.update { cur ->
                cur.copy(items = listOf(p1.copy(id = "p-1"), p2.copy(id = "p-2")))
            }
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertTrue("Silent snapshot with same requestId must keep listening open", state.value.isListening)
            assertEquals("Silent snapshot must not re-announce same permission", 1, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })

            // 5. Driver says "allow" -> resolves p-2 AND immediately announces stacked permission p-1!
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("allow"))
                },
            )
            assertEquals(listOf(2uL), resolvedIds)
            assertTrue(sentPrompts.isEmpty())
            assertEquals("Resolving p-2 must immediately announce stacked p-1", 2, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })

            // 6. TTS error/drop on p-1 without onSpeechDrained() recovers cleanly on syncHandsFreeModeState().
            voice.stopSpeaking()
            coordinator.syncHandsFreeModeState()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("TTS interruption/error must recover and open mic for p-1", state.value.isListening)

            // 7. Remote resolution of p-1 cancels passive listening and clears speech suppression!
            state.update { cur ->
                cur.copy(
                    items = cur.items.map { item ->
                        if (item is TimelineItem.Permission) item.copy(resolvedLabel = "Answered") else item
                    },
                )
            }
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
            ShadowLooper.idleMainLooper()
            assertFalse("External resolution must cancel passive elicitation listening", state.value.isListening)

            // 8. RPC-failure revert resets announcement so reverted permission is re-announced!
            state.update { cur ->
                cur.copy(
                    items = cur.items.map { item ->
                        if (item is TimelineItem.Permission && item.requestId == 1uL) item.copy(resolvedLabel = null) else item
                    },
                )
            }
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true, resetInteractiveAnnouncement = true)
            assertEquals("Reverted permission must be re-announced", 3, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    private fun coordinatorStopSpeakingNoOp() = Unit
}
